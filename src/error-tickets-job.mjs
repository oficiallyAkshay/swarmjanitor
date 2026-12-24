/**
 * src/error-tickets-job.mjs — keeps the maintainer's error-ticket loop (ops/error-tickets.mjs) installed, loaded and
 * watched. It acts only on a Mac whose settings.json holds `errorTickets`:
 *
 *   "errorTickets": { "parent": "<issue>", "posthogKeyRef": "<op ref>", "linearKeyFile": "<absolute path>", "env": "NAME=value" }
 *
 * (`env` is optional). `swarmjanitor setup` installs the job, and the engine checks it at start and every hour:
 *   - a job that is missing or out of date is written and loaded again;
 *   - a job that was loaded once and is not loaded now is loaded again, and logged as `error-tickets:NotLoaded`;
 *   - a pass that failed (its JSON line in error-tickets.log has `error` or `failed`) is logged as
 *     `error-tickets:PassFailed`, once for each failed pass;
 *   - no pass for 2 hours is started at once; still none an hour later is logged as `error-tickets:Stale`.
 * Each of those is an error class: with metrics on it goes to PostHog, where the loop files its fix ticket on its next
 * pass, and a class with no ticket after an hour turns the outcome's proof check red. Neither a key nor a path is logged.
 */

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";
import { jobLoaded, labelPlistPath, readJob, settingsDir, startJob } from "./platform/darwin.mjs";
import { settingsFile } from "./settings.mjs";

export const ERROR_TICKETS_LABEL = "dev.swarmjanitor.error-tickets";
export const STALE_MS = 2 * 60 * 60_000;
export const logFileOf = (dir) => join(dir, "error-tickets.log");
const opsScript = (root) => join(root, "ops", "error-tickets.mjs");

/** The `errorTickets` setting of settings folder `dir`: null when it is not set, `{ error }` when it is not usable. */
export function errorTicketsConfig(dir) {
	let parsed;
	try {
		parsed = JSON.parse(readFileSync(settingsFile(dir), "utf8"));
	} catch {
		return null;
	}
	const c = parsed?.errorTickets;
	if (c === undefined) return null;
	const ok =
		c !== null &&
		typeof c === "object" &&
		[c.parent, c.posthogKeyRef, c.linearKeyFile].every((v) => typeof v === "string" && v) &&
		isAbsolute(c.linearKeyFile) &&
		(c.env === undefined || typeof c.env === "string");
	return ok ? { parent: c.parent, posthogKeyRef: c.posthogKeyRef, linearKeyFile: c.linearKeyFile, env: c.env } : { error: "errorTickets: needs parent, posthogKeyRef and linearKeyFile (an absolute path)" };
}

/**
 * Writes and loads the job for the copy at `root` (the folder that holds bin/ and ops/). Returns `{ changed }` when it
 * wrote a new or changed job, `{ reloaded }` when the same job was not loaded, `{}` when all is right, or `{ error }`.
 */
export async function ensureErrorTicketsJob({ home, root, config, nodePath = process.execPath, launchctl, uid }) {
	if (config.error) return { error: config.error };
	if (!existsSync(opsScript(root))) return { error: "the installed copy has no ops/error-tickets.mjs: the loop needs a git checkout" };
	const { plist } = await import(pathToFileURL(opsScript(root)).href);
	let text;
	try {
		text = plist({ checkout: root, node: nodePath, parent: config.parent, posthogKeyRef: config.posthogKeyRef, linearKeyFile: config.linearKeyFile, logFile: logFileOf(settingsDir(home)), env: config.env });
	} catch (e) {
		return { error: `errorTickets: ${e.message}` };
	}
	const opts = { launchctl, uid };
	const file = labelPlistPath(home, ERROR_TICKETS_LABEL);
	const old = readJob(file);
	const loaded = jobLoaded({ label: ERROR_TICKETS_LABEL, ...opts });
	if (old === text && loaded) return {};
	const problem = await startJob({ file, text, old, label: ERROR_TICKETS_LABEL, ...opts });
	if (problem) return { error: `${ERROR_TICKETS_LABEL}: ${problem}` };
	return old === text ? { reloaded: true } : { changed: true };
}

/** The last pass in the loop's log: `{ at, ok }` (at in ms), or null when there is none. */
export function lastPass(file) {
	let text;
	try {
		text = readFileSync(file, "utf8");
	} catch {
		return null;
	}
	const lines = text.trimEnd().split("\n");
	for (let i = lines.length - 1; i >= 0; i--) {
		try {
			const o = JSON.parse(lines[i]);
			const at = Date.parse(o?.at);
			if (Number.isFinite(at)) return { at, ok: o.error === undefined && !o.failed, why: String(o.error ?? o.reason ?? "").replace(/\s+/g, " ").slice(0, 200) };
		} catch {
			// a line the shell wrote, not a pass
		}
	}
	return null;
}

/** The engine's watch: `check()` at start and every hour. */
export function createErrorTicketsWatch({ dir, root, log, launchctl, uid, now = Date.now, nodePath }) {
	const home = dirname(dir);
	let reported = 0;
	let since = now();
	let kicked = false;
	const run = launchctl ?? ((args) => execFileSync("/bin/launchctl", args, { stdio: "ignore" }));
	return {
		async check() {
			const config = errorTicketsConfig(dir);
			if (!config) return;
			const r = await ensureErrorTicketsJob({ home, root, config, nodePath, launchctl, uid });
			if (r.error) return log({ errorTickets: "not installed", error: r.error, class: "error-tickets:NotLoaded" });
			if (r.changed) {
				since = now();
				log({ errorTickets: "installed", label: ERROR_TICKETS_LABEL });
			}
			if (r.reloaded) log({ errorTickets: "loaded again", error: "the error-ticket job was not loaded", class: "error-tickets:NotLoaded" });
			const pass = lastPass(logFileOf(dir));
			if (pass && !pass.ok && pass.at > reported) {
				reported = pass.at;
				log({ errorTickets: "pass failed", error: `an error-ticket pass failed${pass.why ? `: ${pass.why}` : ""}; its line is in error-tickets.log`, class: "error-tickets:PassFailed" });
			}
			if (now() - Math.max(pass?.at ?? 0, since) <= STALE_MS) {
				kicked = false;
				return;
			}
			if (kicked) return log({ errorTickets: "stale", error: "no error-ticket pass for over 2 hours", class: "error-tickets:Stale" });
			kicked = true;
			try {
				run(["kickstart", `gui/${uid ?? process.getuid()}/${ERROR_TICKETS_LABEL}`]);
			} catch {
				// the next check names it
			}
		},
	};
}
