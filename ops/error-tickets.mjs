#!/usr/bin/env node
/**
 * ops/error-tickets.mjs — the maintainer's hourly loop: each new Swarm Janitor error class in PostHog opens one fix
 * ticket on Linear, and a class already ticketed is not filed again. It runs on the maintainer's own machine (the
 * one that runs the board), never on a user's Mac, and holds no key: both keys are read at run time.
 *
 *   node ops/error-tickets.mjs run --parent <issue> [--posthog-key-ref <op ref>] [--linear-key-file <path>]
 *   node ops/error-tickets.mjs install --parent <issue> --posthog-key-ref <op ref> --linear-key-file <path> [--env NAME=value]
 *
 * --env sets one variable in the agent: the one its login shell needs to reach the key store, when it needs one.
 *
 * `run` makes one pass and prints one JSON line. `install` writes a launchd agent that makes a pass at load and then
 * every hour, after it brings this checkout up to date.
 *
 * A pass:
 *   1. asks PostHog (a HogQL query, read-only key) for every error class Swarm Janitor sent in the last 30 days and
 *      when each was first seen;
 *   2. asks Linear for every ticket whose title holds a class marker `[sj-error <class>]`, open, done, canceled or
 *      archived;
 *   3. files one child ticket of the parent for each class with no ticket, with the parent's team and labels, in the
 *      team's first not-started state.
 * Only a value of the `<place>:<kind>` shape is filed: nothing else from PostHog reaches a ticket.
 *
 * Keys: POSTHOG_READ_KEY or `op read <--posthog-key-ref>`; LINEAR_API_KEY or the file `--linear-key-file`.
 */

import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { PRODUCT, isClass } from "../src/metrics.mjs";

export const POSTHOG_HOST = "https://us.posthog.com";
export const POSTHOG_PROJECT = 673207;
export const LINEAR_URL = "https://api.linear.app/graphql";
export const LABEL = "dev.swarmjanitor.error-tickets";
const HOUR_MS = 60 * 60_000;

export const marker = (cls) => `[sj-error ${cls}]`;
const MARKER = /\[sj-error ([^\]\s]+)\]/;

/** Every error class sent in the last 30 days, with when it was first seen: [{ cls, first }] (first in ms). */
export async function errorClasses({ key, fetchImpl = fetch }) {
	const query =
		"select properties.error_class as c, min(timestamp) as first from events " +
		`where event = '$exception' and properties.product = '${PRODUCT}' and timestamp > now() - interval 30 day ` +
		"group by c order by first";
	const res = await fetchImpl(`${POSTHOG_HOST}/api/projects/${POSTHOG_PROJECT}/query/`, {
		method: "POST",
		headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
		// force_blocking: without it PostHog can answer from a cache up to an hour old and miss a new class.
		body: JSON.stringify({ query: { kind: "HogQLQuery", query }, refresh: "force_blocking" }),
		signal: AbortSignal.timeout(60_000),
	});
	if (!res.ok) throw new Error(`PostHog query failed: ${res.status}`);
	const body = await res.json();
	return (body.results ?? []).filter(([c]) => isClass(c)).map(([cls, first]) => ({ cls, first: Date.parse(first) }));
}

/** One Linear GraphQL call; throws on an HTTP or GraphQL error, never with the key in the message. */
export function linearClient({ key, fetchImpl = fetch }) {
	return async (query, variables = {}) => {
		const res = await fetchImpl(LINEAR_URL, {
			method: "POST",
			headers: { authorization: key, "content-type": "application/json" },
			body: JSON.stringify({ query, variables }),
			signal: AbortSignal.timeout(30_000),
		});
		const body = await res.json().catch(() => ({}));
		if (!res.ok || body.errors?.length) throw new Error(`Linear call failed: ${res.status} ${body.errors?.[0]?.message ?? ""}`.trim());
		return body.data;
	};
}

/** The parent's team, labels and the team's first not-started state. */
async function parentOf(linear, parent) {
	const data = await linear(
		"query($id: String!) { issue(id: $id) { id team { id states(filter: { type: { eq: \"unstarted\" } }) { nodes { id position } } } labels { nodes { id } } } }",
		{ id: parent },
	);
	const issue = data.issue;
	if (!issue) throw new Error("The parent ticket was not found");
	const [state] = [...issue.team.states.nodes].sort((a, b) => a.position - b.position);
	return { id: issue.id, teamId: issue.team.id, labelIds: issue.labels.nodes.map((l) => l.id), stateId: state?.id };
}

/** Every class that has a ticket, in any state, archived too. */
async function ticketedClasses(linear) {
	const found = new Set();
	let after = null;
	for (let page = 0; page < 20; page++) {
		const data = await linear(
			"query($after: String) { issues(first: 250, after: $after, includeArchived: true, filter: { title: { contains: \"[sj-error \" } }) { nodes { title } pageInfo { hasNextPage endCursor } } }",
			{ after },
		);
		for (const { title } of data.issues.nodes) {
			const m = title.match(MARKER);
			if (m) found.add(m[1]);
		}
		if (!data.issues.pageInfo.hasNextPage) break;
		after = data.issues.pageInfo.endCursor;
	}
	return found;
}

function description(cls) {
	const [place, kind] = cls.split(":");
	return [
		`Swarm Janitor sent a new error class to PostHog: \`${cls}\`.`,
		"",
		`Find where \`${place}\` fails with \`${kind}\`, fix the cause, and add a test that makes this error and shows it handled.`,
		"",
		"Filed by the hourly loop in ops/error-tickets.mjs. The class marker in the title stops a second ticket.",
	].join("\n");
}

/**
 * One pass. Returns { classes, ticketed, filed: [identifier], unticketedOverHour }: the last is the count of
 * classes first seen over an hour ago that still have no ticket after the pass (the proof's number, 0 when well).
 */
export async function pass({ posthogKey, linearKey, parent, fetchImpl = fetch, now = Date.now, dryRun = false }) {
	const classes = await errorClasses({ key: posthogKey, fetchImpl });
	const linear = linearClient({ key: linearKey, fetchImpl });
	const ticketed = await ticketedClasses(linear);
	const fresh = classes.filter(({ cls }) => !ticketed.has(cls));
	const filed = [];
	let failed = 0;
	let reason;
	if (fresh.length && !dryRun) {
		const p = await parentOf(linear, parent);
		for (const { cls } of fresh) {
			try {
				const data = await linear("mutation($i: IssueCreateInput!) { issueCreate(input: $i) { success issue { identifier } } }", {
					i: { teamId: p.teamId, parentId: p.id, stateId: p.stateId, labelIds: p.labelIds, title: `Fix the Swarm Janitor error ${marker(cls)}`, description: description(cls) },
				});
				if (!data.issueCreate.success) throw new Error("not created");
				filed.push(data.issueCreate.issue.identifier);
				ticketed.add(cls);
			} catch (e) {
				failed++;
				reason ??= String(e?.message ?? e);
			}
		}
	}
	const unticketedOverHour = classes.filter(({ cls, first }) => !ticketed.has(cls) && now() - first > HOUR_MS).length;
	return { classes: classes.length, ticketed: classes.length - fresh.length, filed, failed, ...(reason ? { reason } : {}), unticketedOverHour };
}

// ── the command line ─────────────────────────────────────────────────────────

function args(argv) {
	const out = { _: [] };
	for (let i = 0; i < argv.length; i++) {
		if (argv[i].startsWith("--")) {
			const name = argv[i].slice(2);
			out[name] = argv[i + 1] && !argv[i + 1].startsWith("--") ? argv[++i] : true;
		} else out._.push(argv[i]);
	}
	return out;
}

function posthogKeyFrom(a, env) {
	if (env.POSTHOG_READ_KEY) return env.POSTHOG_READ_KEY;
	if (typeof a["posthog-key-ref"] === "string") return execFileSync("op", ["read", a["posthog-key-ref"]], { encoding: "utf8", timeout: 30_000 }).trim();
	throw new Error("No PostHog key: set POSTHOG_READ_KEY or pass --posthog-key-ref");
}

function linearKeyFrom(a, env) {
	if (env.LINEAR_API_KEY) return env.LINEAR_API_KEY;
	if (typeof a["linear-key-file"] === "string") return readFileSync(a["linear-key-file"], "utf8").trim();
	throw new Error("No Linear key: set LINEAR_API_KEY or pass --linear-key-file");
}

const xml = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const sh = (s) => `'${String(s).replace(/'/g, "'\\''")}'`;

/** The launchd agent: a pass at load and every hour, through a login shell so `op` finds its sign-in. */
export function plist({ checkout, node, parent, posthogKeyRef, linearKeyFile, logFile, env }) {
	const m = env === undefined ? null : String(env).match(/^([A-Za-z_][A-Za-z0-9_]*)=(.*)$/);
	if (env !== undefined && !m) throw new Error("--env takes NAME=value");
	const script = join(checkout, "ops", "error-tickets.mjs");
	const line =
		`git -C ${sh(checkout)} pull -q --ff-only >/dev/null 2>&1; ` +
		`exec ${sh(node)} ${sh(script)} run --parent ${sh(parent)} --posthog-key-ref ${sh(posthogKeyRef)} --linear-key-file ${sh(linearKeyFile)}`;
	return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>${LABEL}</string>
	<key>ProgramArguments</key>
	<array><string>/bin/zsh</string><string>-lc</string><string>${xml(line)}</string></array>
${m ? `\t<key>EnvironmentVariables</key><dict><key>${xml(m[1])}</key><string>${xml(m[2])}</string></dict>\n` : ""}	<key>RunAtLoad</key><true/>
	<key>StartInterval</key><integer>3600</integer>
	<key>StandardOutPath</key><string>${xml(logFile)}</string>
	<key>StandardErrorPath</key><string>${xml(logFile)}</string>
</dict>
</plist>
`;
}

export async function main(argv = process.argv.slice(2), env = process.env) {
	const a = args(argv);
	const [cmd] = a._;
	if (typeof a.parent !== "string" || !["run", "install"].includes(cmd)) {
		console.error("usage: error-tickets.mjs run|install --parent <issue> [--posthog-key-ref <op ref>] [--linear-key-file <path>] [--env NAME=value] [--dry-run]");
		return 2;
	}
	if (cmd === "install") {
		if (typeof a["posthog-key-ref"] !== "string" || typeof a["linear-key-file"] !== "string") {
			console.error("install needs --posthog-key-ref and --linear-key-file: the agent reads both keys at each pass");
			return 2;
		}
		const checkout = resolve(dirname(fileURLToPath(import.meta.url)), "..");
		const logDir = join(homedir(), ".swarmjanitor");
		mkdirSync(logDir, { recursive: true });
		const file = join(homedir(), "Library", "LaunchAgents", `${LABEL}.plist`);
		mkdirSync(dirname(file), { recursive: true });
		writeFileSync(
			file,
			plist({ checkout, node: process.execPath, parent: a.parent, posthogKeyRef: a["posthog-key-ref"], linearKeyFile: resolve(a["linear-key-file"]), logFile: join(logDir, "error-tickets.log"), env: typeof a.env === "string" ? a.env : undefined }),
		);
		const domain = `gui/${process.getuid()}`;
		try {
			execFileSync("launchctl", ["bootout", `${domain}/${LABEL}`], { stdio: "ignore" });
		} catch {}
		execFileSync("launchctl", ["bootstrap", domain, file]);
		console.log(JSON.stringify({ installed: LABEL, every: "1h" }));
		return 0;
	}
	const at = new Date().toISOString();
	try {
		const result = await pass({ posthogKey: posthogKeyFrom(a, env), linearKey: linearKeyFrom(a, env), parent: a.parent, dryRun: a["dry-run"] === true });
		console.log(JSON.stringify({ at, ...result }));
		return result.failed ? 1 : 0;
	} catch (e) {
		console.log(JSON.stringify({ at, error: String(e?.message ?? e) }));
		return 1;
	}
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exitCode = await main();
