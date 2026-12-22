/**
 * src/setup.mjs — `swarmjanitor setup`, `swarmjanitor retire` and `swarmjanitor update`. Each returns
 * `{ changes, problems }`: one line per thing it changed and one per thing it could not do. A thing already right is
 * left alone and named nowhere, so a second run gives no changes.
 *
 * setup   copies the old settings into the settings folder (old/virama/config.json, old/trash-panda/settings.json),
 *         carries Virama's scripts into hooks.json and the old metrics choice when this tool has none yet, writes and
 *         loads the io.github.swarmjanitor.* jobs (the engine, the daily update job, the app's login item when the
 *         Mac app is installed), adds the session-end hook to Claude's settings and sets `"autoUpdate": true` in
 *         settings.json. On the maintainer's Mac (settings.json holds `errorTickets`) it also loads the hourly
 *         error-ticket job (error-tickets-job.mjs). The old folders keep their files: Virama and Trash Panda run until
 *         retire.
 * retire  first copies the old logs into old/<tool>/ of the settings folder (the report reads them there), then
 *         unloads and deletes the old jobs, removes Trash Panda's session-start hook, quits and deletes the old Mac
 *         apps and uninstalls the old packages. The old folders and their files stay; so do Virama's root rules in
 *         /etc/sudoers.d (the fseventsd guard uses the same one-command rule).
 * update  (the update job runs it with --auto, which does nothing while `autoUpdate` is not true) pulls a git
 *         checkout fast-forward, or installs the package again, then restarts the engine.
 *
 * Every outside call is a seam: `launchctl` and `uid` (the job loader), `npm`, `git`, `quitApp`, `appDirs`.
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { ERROR_TICKETS_LABEL, ensureErrorTicketsJob, errorTicketsConfig } from "./error-tickets-job.mjs";
import { SCRIPT_KEYS, hooksFile } from "./hooks.mjs";
import { setMetrics } from "./metrics.mjs";
import { APP_LABEL, LABEL, UPDATE_LABEL, appDirs, appPlist, jobLoaded, jobPlist, labelPlistPath, readJob, settingsDir, startJob, stopJob } from "./platform/darwin.mjs";
import { settingsFile } from "./settings.mjs";

/** The old tools: their folders under home, the files setup and retire copy, their jobs, apps and packages. */
export const OLD = Object.freeze({
	virama: { folder: ".virama", settings: ["config.json"], logs: ["log.jsonl", "log.jsonl.1"], jobs: ["dev.virama"], app: { name: "Virama.app", id: "io.github.virama.app" }, pkg: "virama" },
	"trash-panda": {
		folder: ".trash-panda",
		settings: ["settings.json"],
		logs: ["history.jsonl", "history.jsonl.1", "removals.jsonl", "removals.jsonl.1", "events.jsonl", "events.jsonl.1"],
		jobs: ["io.github.trash-panda.tick", "io.github.trash-panda.app"],
		app: { name: "Trash Panda.app", id: "io.github.trash-panda.app" },
		pkg: "@oficiallyakshay/trash-panda",
	},
});

/** Where a copied old file lives: `<settings folder>/old/<tool>/<name>`. */
export const keptPath = (home, tool, name) => join(settingsDir(home), "old", tool, name);

/** Claude's user settings, which hold the session hooks. */
export const claudeSettingsPath = (home) => join(home, ".claude", "settings.json");

const quote = (s) => `'${String(s).replaceAll("'", "'\\''")}'`;
const HOOK_TAIL = ` session-end --pid "$PPID"; exit 0`;
/** The session-end hook command; ends quietly (exit 0) when node or the script is gone. */
export const hookCommand = (nodePath, scriptPath) => `[ -x ${quote(nodePath)} ] && [ -f ${quote(scriptPath)} ] && ${quote(nodePath)} ${quote(scriptPath)}${HOOK_TAIL}`;
const isOurs = (h) => typeof h?.command === "string" && h.command.endsWith(HOOK_TAIL) && /swarmjanitor\.mjs'$/.test(h.command.slice(0, -HOOK_TAIL.length));
// Trash Panda's session-start hook, by the shape its own setup writes.
const TP_TAIL = " session-start; exit 0";
const isTrashPanda = (h) => typeof h?.command === "string" && h.command.endsWith(TP_TAIL) && /claude-leftovers-cleanup\.mjs'$/.test(h.command.slice(0, -TP_TAIL.length));

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const readText = (file) => {
	try {
		return readFileSync(file, "utf8");
	} catch {
		return null;
	}
};

/** Write `text` to `file` only when it differs; true when it wrote. */
function writeIfChanged(file, text) {
	if (readText(file) === text) return false;
	mkdirSync(dirname(file), { recursive: true });
	writeFileSync(file, text);
	return true;
}

/** Copy `from` to `to` only when `from` exists and `to` differs; true when it copied. */
function copyIfChanged(from, to) {
	const text = readText(from);
	if (text === null || readText(to) === text) return false;
	mkdirSync(dirname(to), { recursive: true });
	copyFileSync(from, to);
	return true;
}

/** Copies each named file of each old tool into old/<tool>/; the lines of what it copied. */
function keepOld(home, kind) {
	const changes = [];
	for (const [tool, t] of Object.entries(OLD)) {
		for (const name of t[kind]) if (copyIfChanged(join(home, t.folder, name), keptPath(home, tool, name))) changes.push(`kept ${t.folder}/${name} in old/${tool}/`);
	}
	return changes;
}

/** A JSON file as an object: `{ value }` (null when missing), or `{ error }` when it is not a JSON object. */
function readJson(file) {
	const text = readText(file);
	if (text === null) return { value: null };
	try {
		const value = JSON.parse(text);
		return isObject(value) ? { value } : { error: `${file} is not a JSON object` };
	} catch (e) {
		return { error: `${file} is not JSON: ${e.message}` };
	}
}
const jsonText = (v) => `${JSON.stringify(v, null, 2)}\n`;

/** Carries Virama's scripts and the old metrics choice, only where this tool has no setting of its own yet. */
function carrySettings(home, dir) {
	const changes = [];
	const virama = readJson(join(home, ".virama", "config.json")).value ?? {};
	const tp = readJson(join(home, ".trash-panda", "settings.json")).value ?? {};
	const scripts = Object.fromEntries(SCRIPT_KEYS.filter((k) => Array.isArray(virama[k])).map((k) => [k, virama[k]]));
	if (Object.keys(scripts).length && !existsSync(hooksFile(dir))) {
		if (Number.isInteger(virama.scriptTimeoutSec)) scripts.scriptTimeoutSec = virama.scriptTimeoutSec;
		writeIfChanged(hooksFile(dir), jsonText(scripts));
		changes.push(`moved Virama's scripts (${Object.keys(scripts).join(", ")}) into hooks.json`);
	}
	if ((virama.metrics === true || tp.metrics === true) && !existsSync(join(dir, "metrics"))) {
		setMetrics(dir, true);
		changes.push("moved the old metrics choice: metrics on");
	}
	return changes;
}

/** Edits Claude's settings with `edit(settings)` (it changes the object in place); writes only on a change. */
function editClaudeSettings(home, edit) {
	const file = claudeSettingsPath(home);
	const { value, error } = readJson(file);
	if (error) return { error };
	const settings = value ?? {};
	if (settings.hooks !== undefined && !isObject(settings.hooks)) return { error: `${file}: hooks is not an object` };
	const before = jsonText(settings);
	try {
		edit(settings);
	} catch (e) {
		return { error: `${file}: ${e.message}` };
	}
	const after = jsonText(settings);
	if (after === before) return { changed: false };
	writeIfChanged(file, after);
	return { changed: true };
}

/** Drops every hook item `drop` matches from the `event` list, and a group or list left empty by it. */
function dropHooks(settings, event, drop) {
	const groups = settings.hooks?.[event];
	if (!Array.isArray(groups)) return;
	const kept = [];
	for (const g of groups) {
		if (!Array.isArray(g?.hooks)) {
			kept.push(g);
			continue;
		}
		const items = g.hooks.filter((h) => !drop(h));
		if (items.length === g.hooks.length) kept.push(g);
		else if (items.length) kept.push({ ...g, hooks: items });
	}
	if (kept.length) settings.hooks[event] = kept;
	else delete settings.hooks[event];
	if (!Object.keys(settings.hooks).length) delete settings.hooks;
}

/** Writes job `label` and loads it, unless its file already holds `text` and it is loaded. */
async function ensureJob(home, label, text, opts) {
	const file = labelPlistPath(home, label);
	const old = readJob(file);
	if (old === text && jobLoaded({ label, ...opts })) return { changed: false };
	const problem = await startJob({ file, text, old, label, ...opts });
	return problem ? { error: `${label}: ${problem}` } : { changed: true };
}

/** The Mac app's bundle, or null when it is not installed. */
const ourApp = (dirs) => dirs.map((d) => join(d, "Swarm Janitor.app")).find((a) => existsSync(join(a, "Contents/MacOS/Swarm Janitor"))) ?? null;

/**
 * `swarmjanitor setup`. `nodePath` and `scriptPath` are the node and the swarmjanitor script the jobs and hook run.
 */
export async function setup({ home, nodePath = process.execPath, scriptPath, launchctl, uid, apps = appDirs(home) }) {
	const dir = settingsDir(home);
	const opts = { launchctl, uid };
	const changes = keepOld(home, "settings").map((l) => l.replace(/^kept/, "moved"));
	const problems = [];
	changes.push(...carrySettings(home, dir));

	const settings = readJson(settingsFile(dir));
	if (settings.error) problems.push(`auto-update not turned on: ${settings.error}`);
	else if (settings.value?.autoUpdate !== true) {
		writeIfChanged(settingsFile(dir), jsonText({ ...settings.value, autoUpdate: true }));
		changes.push("turned auto-update on (settings.json autoUpdate)");
	}

	const jobs = [
		[LABEL, jobPlist({ nodePath, scriptPath, dir })],
		[UPDATE_LABEL, jobPlist({ nodePath, scriptPath, dir, update: true })],
	];
	const app = ourApp(apps);
	if (app) jobs.push([APP_LABEL, appPlist(app)]);
	for (const [label, text] of jobs) {
		const r = await ensureJob(home, label, text, opts);
		if (r.error) problems.push(r.error);
		else if (r.changed) changes.push(`loaded the job ${label}`);
	}
	const tickets = errorTicketsConfig(dir);
	if (tickets) {
		const r = await ensureErrorTicketsJob({ home, root: dirname(dirname(scriptPath)), config: tickets, nodePath, ...opts });
		if (r.error) problems.push(r.error);
		else if (r.changed || r.reloaded) changes.push(`loaded the job ${ERROR_TICKETS_LABEL}`);
	}

	const command = hookCommand(nodePath, scriptPath);
	const hook = editClaudeSettings(home, (s) => {
		const list = s.hooks?.SessionEnd;
		if (list !== undefined && !Array.isArray(list)) throw new Error("hooks.SessionEnd is not a list");
		if (list?.some((g) => Array.isArray(g?.hooks) && g.hooks.some((h) => h?.command === command))) return;
		if (s.hooks) dropHooks(s, "SessionEnd", isOurs);
		s.hooks ??= {};
		s.hooks.SessionEnd = [...(s.hooks.SessionEnd ?? []), { hooks: [{ type: "command", command }] }];
	});
	if (hook.error) problems.push(`session hook not installed: ${hook.error}`);
	else if (hook.changed) changes.push("installed the session-end hook in ~/.claude/settings.json");
	return { changes, problems };
}

/** The real npm, and the global packages it lists (none when npm cannot list). */
export const defaultNpm = (args) => execFileSync("npm", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
function globalPackages(npm) {
	try {
		return Object.keys(JSON.parse(npm(["ls", "-g", "--depth=0", "--json"])).dependencies ?? {});
	} catch {
		return [];
	}
}

/** Asks a running app to quit; an app that does not run is not started. */
export function defaultQuitApp(id) {
	try {
		execFileSync("/usr/bin/osascript", ["-e", `if application id "${id}" is running then tell application id "${id}" to quit`], { stdio: "ignore", timeout: 15_000 });
	} catch {
		// it may have quit already
	}
}

/** `swarmjanitor retire`. */
export async function retire({ home, launchctl, uid, npm = defaultNpm, quitApp = defaultQuitApp, apps = appDirs(home) }) {
	const opts = { launchctl, uid };
	const changes = keepOld(home, "logs");
	const problems = [];

	for (const t of Object.values(OLD)) {
		for (const label of t.jobs) {
			const file = labelPlistPath(home, label);
			if (jobLoaded({ label, ...opts })) {
				await stopJob(label, opts);
				changes.push(`unloaded the job ${label}`);
			}
			if (existsSync(file)) {
				rmSync(file);
				changes.push(`deleted ~/Library/LaunchAgents/${label}.plist`);
			}
		}
	}
	const hook = editClaudeSettings(home, (s) => s.hooks && dropHooks(s, "SessionStart", isTrashPanda));
	if (hook.error) problems.push(`Trash Panda's session hook not removed: ${hook.error}`);
	else if (hook.changed) changes.push("removed Trash Panda's session-start hook from ~/.claude/settings.json");

	for (const t of Object.values(OLD)) {
		for (const d of apps) {
			const app = join(d, t.app.name);
			if (!existsSync(app)) continue;
			quitApp(t.app.id);
			rmSync(app, { recursive: true, force: true });
			changes.push(`deleted ${app}`);
		}
	}

	const installed = globalPackages(npm);
	for (const t of Object.values(OLD)) {
		if (!installed.includes(t.pkg)) continue;
		try {
			npm(["uninstall", "-g", t.pkg]);
			changes.push(`uninstalled the package ${t.pkg}`);
		} catch (e) {
			problems.push(`${t.pkg} not uninstalled: ${e.message}`);
		}
	}
	// Virama's own link to its command.
	const link = join(home, ".local", "bin", "virama");
	let isLink = false;
	try {
		isLink = lstatSync(link).isSymbolicLink();
	} catch {}
	if (isLink) {
		unlinkSync(link);
		changes.push("deleted the link ~/.local/bin/virama");
	}
	return { changes, problems };
}

/** The real git. */
export const defaultGit = (args) => execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

/**
 * `swarmjanitor update [--auto]`. `root` is the installed copy (the folder that holds bin/). With `auto`, nothing runs
 * unless settings.json holds `"autoUpdate": true`.
 */
export function update({ dir, root, auto = false, git = defaultGit, npm = defaultNpm, launchctl, uid }) {
	if (auto && readJson(settingsFile(dir)).value?.autoUpdate !== true) return { changes: [], problems: [] };
	try {
		if (existsSync(join(root, ".git"))) {
			const out = git(["-C", root, "pull", "--ff-only"]);
			if (/Already up to date/i.test(out)) return { changes: [], problems: [] };
		} else npm(["install", "-g", "swarmjanitor@latest"]);
	} catch (e) {
		return { changes: [], problems: [`update failed: ${e.message}`] };
	}
	const loader = launchctl ?? ((args) => execFileSync("/bin/launchctl", args, { stdio: "ignore" }));
	try {
		loader(["kickstart", "-k", `gui/${uid ?? process.getuid()}/${LABEL}`]);
	} catch {
		// the engine job is not loaded: nothing to restart
	}
	return { changes: ["updated the installed copy and restarted the engine"], problems: [] };
}
