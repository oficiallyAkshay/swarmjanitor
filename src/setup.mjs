/**
 * src/setup.mjs — `swarmjanitor setup`, `swarmjanitor retire` and `swarmjanitor update`. Each returns
 * `{ changes, problems }`: one line per thing it changed and one per thing it could not do. A thing already right is
 * left alone and named nowhere, so a second run gives no changes.
 *
 * setup   copies the old settings into the settings folder (old/virama/config.json, old/trash-panda/settings.json),
 *         carries Virama's scripts into hooks.json and the old metrics choice when this tool has none yet, writes and
 *         loads the io.github.swarmjanitor.* jobs (the engine, the update job every 5 minutes, the app's login item when the
 *         Mac app is installed), adds the session-end hook to Claude's settings and sets `"autoUpdate": true` in
 *         settings.json. On the maintainer's Mac (settings.json holds `errorTickets`) it also loads the hourly
 *         error-ticket job (error-tickets-job.mjs). The old folders keep their files: Virama and Trash Panda run until
 *         retire.
 * retire  first copies the old logs into old/<tool>/ of the settings folder (the report reads them there), then
 *         unloads and deletes the old jobs, removes Trash Panda's session-start hook, quits and deletes the old Mac
 *         apps and uninstalls the old packages (from npm's global folder and from ~/.local). The old folders and their files stay; so do Virama's root rules in
 *         /etc/sudoers.d (Swarm Janitor does not use or remove them; its fseventsd restart runs through the Mac app's helper).
 * update  (the update job runs it with --auto, which does nothing while `autoUpdate` is not true) moves a git
 *         checkout to the remote's main, or installs a newer package, and restarts the engine through launchd whenever
 *         the code it started from (engine.json) differs from the installed copy, also when another program pulled it. The
 *         new engine runs the canary self-test at once on the new code (daemon.mjs) and brings an older update job's
 *         file up to date (`refreshUpdateJob`).
 *
 * Every outside call is a seam: `launchctl` and `uid` (the job loader), `npm`, `git`, `quitApp`, `appDirs`.
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { ERROR_TICKETS_LABEL, ensureErrorTicketsJob, errorTicketsConfig } from "./error-tickets-job.mjs";
import { SCRIPT_KEYS, hooksFile } from "./hooks.mjs";
import { setMetrics } from "./metrics.mjs";
import { APP_LABEL, LABEL, RUST_LABEL, UPDATE_LABEL, appDirs, appPlist, jobLoaded, jobPlist, labelPlistPath, readJob, rustJobPlist, settingsDir, startJob, stopJob } from "./platform/darwin.mjs";
import { isAlive } from "./proc.mjs";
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
// Trash Panda's session-start and session-end hooks, by the shape its own setup writes.
const TP_TAILS = [" session-start; exit 0", " session-end; exit 0"];
const isTrashPanda = (h) =>
	typeof h?.command === "string" && TP_TAILS.some((tail) => h.command.endsWith(tail) && /claude-leftovers-cleanup\.mjs'$/.test(h.command.slice(0, -tail.length)));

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

/**
 * Rewrites and reloads the update job's file when setup installed one whose text differs from this code's (an older
 * interval), with the node and script it already names. Gives `{ changed }` or `{ error }`; no file: nothing to do.
 */
export const refreshUpdateJob = (opts) => refreshJob({ ...opts, label: UPDATE_LABEL });

/** The same for job `label`, the engine's or the update job's: reloading the engine's starts it again. */
async function refreshJob({ home, dir = settingsDir(home), label, launchctl, uid, wait }) {
	const file = labelPlistPath(home, label);
	const old = readJob(file);
	const args = [...(old ?? "").matchAll(/<string>([^<]*)<\/string>/g)].map((m) => m[1].replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
	const at = args.indexOf("/bin/sh");
	if (old === null || at < 0 || args.length < at + 5) return { changed: false };
	const text = jobPlist({ nodePath: args[at + 3], scriptPath: args[at + 4], dir, update: label === UPDATE_LABEL });
	if (text === old) return { changed: false };
	const problem = await startJob({ file, text, old, label, launchctl, uid, wait });
	return problem ? { error: `${label}: ${problem}` } : { changed: true };
}

/**
 * `update`'s last step: the engine's job file is rewritten and reloaded when an older setup wrote it (the engine as
 * background work), so a merged change to the job reaches the Mac with the next update run. With `auto`, only while
 * settings.json holds `"autoUpdate": true`.
 */
export async function refreshEngineJob({ home, dir = settingsDir(home), auto = false, launchctl, uid, wait }) {
	if (auto && readJson(settingsFile(dir)).value?.autoUpdate !== true) return { changes: [], problems: [] };
	const r = await refreshJob({ home, dir, label: LABEL, launchctl, uid, wait });
	if (r.changed || r.error) return { changes: r.changed ? ["rewrote the engine job and started the engine again"] : [], problems: r.error ? [r.error] : [] };
	// A job file setup wrote whose job is not loaded (a reload that failed, a bootout): load it again.
	const file = labelPlistPath(home, LABEL);
	const text = readJob(file);
	if (text === null || jobLoaded({ label: LABEL, launchctl, uid })) return { changes: [], problems: [] };
	const problem = await startJob({ file, text, old: text, label: LABEL, launchctl, uid, wait });
	return problem ? { changes: [], problems: [`${LABEL}: ${problem}`] } : { changes: ["loaded the engine job again: it was not loaded"], problems: [] };
}

/** The real swift; a release build of the probe takes about half a minute. */
const defaultSwift = (args) => execFileSync("swift", args, { stdio: "ignore", timeout: 15 * 60_000 });
/** The probe the engine starts (src/probe.mjs reads the same place). */
const probeBuilt = (root) => join(root, "mac", ".build", "release", "swarmjanitor-probe");
/** Builds the probe in the installed copy `root`: `{ skipped }` when the copy holds no Swift package, else `{ error }` (null when built). */
function buildProbe(root, swift) {
	if (!existsSync(join(root, "mac", "Package.swift"))) return { skipped: true };
	try {
		swift(["build", "-c", "release", "--product", "swarmjanitor-probe", "--package-path", join(root, "mac")]);
		return { error: existsSync(probeBuilt(root)) ? null : "the build made no probe" };
	} catch (e) {
		return { error: e.message };
	}
}

/** The Rust preview engine the Rust job starts. */
export const rustBinary = (root) => join(root, "rust", "target", "release", "swarmjanitor-rs");
/** Where a Mac keeps cargo; launchd's PATH holds none of them. */
const cargoPaths = (home) => [join(home, ".cargo", "bin", "cargo"), "/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"];
/** The build command: at the lowest priority (nice 19), from the locked dependencies only. */
export const rustBuildCommand = (cargo) => ({ file: "/usr/bin/nice", args: ["-n", "19", cargo, "build", "--release", "--locked"] });
/** The real build; throws "cargo not found" (code ENOCARGO) when no cargo is installed. */
function defaultCargo({ cwd, home = homedir() }) {
	const cargo = cargoPaths(home).find((p) => existsSync(p));
	if (!cargo) throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
	const { file, args } = rustBuildCommand(cargo);
	execFileSync(file, args, { cwd, stdio: "ignore", timeout: 30 * 60_000, env: { ...process.env, PATH: `${dirname(cargo)}:/usr/bin:/bin` } });
}
const rustStatusFile = (dir) => join(dir, "rust.json");
/** What the last Rust build did: { state: "built" | "failed" | "no-cargo", why, tree } or null. */
export const rustStatus = (dir) => readJson(rustStatusFile(dir)).value;

/**
 * Builds the Rust engine in the installed copy `root` with the locked dependencies, only when rust/ changed (its git
 * tree differs from the one last built) or no binary exists. Never throws and never stops the Node engine: a missing
 * cargo or a failed build leaves the last good binary where it is, and rust.json says why (the status). Gives
 * `{ built, problem }`.
 */
function buildRust({ root, dir, git, cargo = defaultCargo, now = Date.now() }) {
	if (!existsSync(join(root, "rust", "Cargo.toml"))) return {};
	let tree = null;
	try {
		if (existsSync(join(root, ".git"))) tree = git(["-C", root, "rev-parse", "HEAD:rust"]).trim();
	} catch {}
	const last = rustStatus(dir);
	if (existsSync(rustBinary(root)) && last?.state === "built" && last.tree === tree) return {};
	if (last && last.state !== "built" && last.tree === tree && tree !== null) return {};
	const record = (state, why) => writeIfChanged(rustStatusFile(dir), jsonText({ state, why, tree, at: new Date(now).toISOString() }));
	try {
		cargo({ cwd: join(root, "rust") });
	} catch (e) {
		const no = e?.code === "ENOCARGO";
		const why = no ? "cargo not found: the Node engine goes on" : `the build failed: ${String(e.message).split("\n")[0]}; the last good binary stays`;
		record(no ? "no-cargo" : "failed", why);
		return { problem: `rust engine not built: ${why}` };
	}
	if (!existsSync(rustBinary(root))) {
		record("failed", "the build made no binary");
		return { problem: "rust engine not built: the build made no binary" };
	}
	record("built", "built from the locked dependencies");
	return { built: true };
}

/**
 * Writes and loads the Rust preview's own job when the binary exists. A job that fails to load is a problem line and
 * nothing else: the Node engine's job is not touched.
 */
export async function ensureRustJob({ home, dir = settingsDir(home), root, auto = false, launchctl, uid, wait }) {
	if (auto && readJson(settingsFile(dir)).value?.autoUpdate !== true) return { changes: [], problems: [] };
	const binary = rustBinary(root);
	if (!existsSync(binary)) return { changes: [], problems: [] };
	const r = await ensureJob(home, RUST_LABEL, rustJobPlist({ binary, dir }), { launchctl, uid, wait });
	return { changes: r.changed ? [`loaded the job ${RUST_LABEL}`] : [], problems: r.error ? [r.error] : [] };
}

/** The Mac app's bundle, or null when it is not installed. */
const ourApp = (dirs) => dirs.map((d) => join(d, "Swarm Janitor.app")).find((a) => existsSync(join(a, "Contents/MacOS/Swarm Janitor"))) ?? null;

/**
 * `swarmjanitor setup`. `nodePath` and `scriptPath` are the node and the swarmjanitor script the jobs and hook run.
 */
export async function setup({ home, nodePath = process.execPath, scriptPath, launchctl, uid, apps = appDirs(home), swift = defaultSwift, cargo, git = defaultGit }) {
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

	// The engine sees memory pressure and processes only through the probe: build it before the engine starts.
	const root = dirname(dirname(scriptPath));
	if (!existsSync(probeBuilt(root))) {
		const built = buildProbe(root, swift);
		if (built.error) problems.push(`probe not built: ${built.error}`);
		else if (!built.skipped) changes.push("built the probe (mac/.build/release/swarmjanitor-probe)");
	}

	// The Rust preview is built beside the probe; it never holds back the Node engine.
	const rust = buildRust({ root, dir, git, cargo });
	if (rust.problem) problems.push(rust.problem);
	else if (rust.built) changes.push("built the Rust engine (rust/target/release/swarmjanitor-rs)");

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
	const rustJob = await ensureRustJob({ home, dir, root, ...opts });
	changes.push(...rustJob.changes);
	problems.push(...rustJob.problems);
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
const defaultNpm = (args) => execFileSync("npm", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
function globalPackages(npm, prefixArgs = []) {
	try {
		return Object.keys(JSON.parse(npm(["ls", "-g", "--depth=0", "--json", ...prefixArgs])).dependencies ?? {});
	} catch {
		return [];
	}
}
/** npm's own global folder, and `~/.local` when packages were installed there (`npm install -g --prefix ~/.local`). */
function npmPrefixes(home) {
	const local = join(home, ".local");
	return existsSync(join(local, "lib", "node_modules")) ? [[], ["--prefix", local]] : [[]];
}

/** Asks a running app to quit; an app that does not run is not started. */
function defaultQuitApp(id) {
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
	const hook = editClaudeSettings(home, (s) => {
		if (!s.hooks) return;
		dropHooks(s, "SessionStart", isTrashPanda);
		dropHooks(s, "SessionEnd", isTrashPanda);
	});
	if (hook.error) problems.push(`Trash Panda's session hooks not removed: ${hook.error}`);
	else if (hook.changed) changes.push("removed Trash Panda's session hooks from ~/.claude/settings.json");

	for (const t of Object.values(OLD)) {
		for (const d of apps) {
			const app = join(d, t.app.name);
			if (!existsSync(app)) continue;
			quitApp(t.app.id);
			rmSync(app, { recursive: true, force: true });
			changes.push(`deleted ${app}`);
		}
	}

	for (const prefixArgs of npmPrefixes(home)) {
		const installed = globalPackages(npm, prefixArgs);
		const where = prefixArgs.length ? " from ~/.local" : "";
		for (const t of Object.values(OLD)) {
			if (!installed.includes(t.pkg)) continue;
			try {
				npm(["uninstall", "-g", t.pkg, ...prefixArgs]);
				changes.push(`uninstalled the package ${t.pkg}${where}`);
			} catch (e) {
				problems.push(`${t.pkg} not uninstalled${where}: ${e.message}`);
			}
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
const defaultGit = (args) => execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

/** The version of the package installed at `root`. */
const installedVersion = (root) => JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;

/**
 * The code the running engine started from (`engine.json` beside its lock, written by daemon.mjs), `null` when its
 * record is missing or names another process, or `undefined` when no engine runs (no lock held by a live process).
 */
function engineCode(dir, alive = isAlive) {
	const pid = Number.parseInt(readText(join(dir, "engine.pid")) ?? "", 10);
	if (!pid || !alive(pid)) return undefined;
	const rec = readJson(join(dir, "engine.json")).value;
	return rec?.pid === pid && typeof rec.code === "string" ? rec.code : null;
}

/** How long a walk the engine records (`walkSince` in engine.json) holds a restart: the slow loop's 15-minute mark. */
export const WALK_HOLD_MS = 15 * 60_000;

/** True while the running engine records a walk that began under WALK_HOLD_MS ago. */
function engineWalking(dir, { alive = isAlive, now = Date.now() } = {}) {
	const pid = Number.parseInt(readText(join(dir, "engine.pid")) ?? "", 10);
	const rec = readJson(join(dir, "engine.json")).value;
	return Boolean(pid && alive(pid) && rec?.pid === pid && Number.isFinite(rec.walkSince) && now - rec.walkSince < WALK_HOLD_MS);
}

export const FAILS_BEFORE_ROLLBACK = 3;

/** The dry start: loads the engine of `commit` from a copy of it in a temp folder, and returns the fault text or null. */
function defaultDry(root, commit) {
	const tmp = mkdtempSync(join(tmpdir(), "swarmjanitor-dry-"));
	try {
		const tar = join(tmp, "code.tar");
		execFileSync("git", ["-C", root, "archive", "--format=tar", "-o", tar, commit], { stdio: "ignore" });
		const code = join(tmp, "code");
		mkdirSync(code);
		execFileSync("tar", ["-xf", tar, "-C", code], { stdio: "ignore" });
		execFileSync(process.execPath, [join(code, "bin", "swarmjanitor.mjs"), "load-check"], { stdio: ["ignore", "pipe", "pipe"], timeout: 60_000 });
		return null;
	} catch (e) {
		return String(e.stderr || e.message).trim().split("\n").filter(Boolean).slice(-3).join(" | ") || "the engine did not load";
	} finally {
		rmSync(tmp, { recursive: true, force: true });
	}
}

/**
 * `swarmjanitor update [--auto]`. `root` is the installed copy (the folder that holds bin/). With `auto`, nothing runs
 * unless settings.json holds `"autoUpdate": true`. The engine restarts whenever the code it started from differs from
 * the installed copy, however the copy got there: this run, or another program's `git pull`; while a git checkout's
 * engine walks (engineWalking), it is left to restart itself once the walk ends, when its minute check sees the new commit.
 * A new main is loaded in a dry start (`dry`) before the switch: when it fails the installed copy stays and the fault is
 * reported once. When the engine of the installed copy is down at FAILS_BEFORE_ROLLBACK runs in a row, the copy goes back to the
 * last commit whose engine ran (`good`), and the bad commit is not taken again. The record is update.json beside the lock.
 */
export function update({ dir, root, auto = false, git = defaultGit, swift = defaultSwift, cargo, launchctl, uid, alive = isAlive, now = Date.now(), dry = defaultDry }) {
	if (auto && readJson(settingsFile(dir)).value?.autoUpdate !== true) return { changes: [], problems: [] };
	const stateFile = join(dir, "update.json");
	const state = { ...readJson(stateFile).value };
	const before0 = JSON.stringify(state);
	const save = () => {
		if (JSON.stringify(state) === before0) return;
		try {
			mkdirSync(dir, { recursive: true });
			writeFileSync(stateFile, `${JSON.stringify(state)}\n`);
		} catch {}
	};
	const early = [];
	let moved = false;
	let installed;
	try {
		if (existsSync(join(root, ".git"))) {
			// Main as the remote has it, whatever the copy's own history: a copy left on another commit, or one main's
			// squash merges have passed, still follows. A local edit that main changes stops the checkout and is named.
			const before = git(["-C", root, "rev-parse", "HEAD"]).trim();
			git(["-C", root, "fetch", "-q", "origin", "main"]);
			const candidate = git(["-C", root, "rev-parse", "FETCH_HEAD"]).trim();
			installed = before;
			if (candidate !== before && candidate !== state.bad && candidate !== state.rejected) {
				const fault = dry(root, candidate);
				if (fault) {
					state.rejected = candidate;
					early.push(`not installed ${candidate}: its engine does not load (${fault}); the installed copy keeps running`);
				} else {
					installed = candidate;
					moved = true;
					git(["-C", root, "checkout", "-q", "-B", "main", installed]);
				}
			}
		} else installed = installedVersion(root);
	} catch (e) {
		return { changes: [], problems: [`update failed: ${e.message}`] };
	}
	const out = (r, withRust = true) => {
		save();
		const rust = withRust ? buildRust({ root, dir, git, cargo, now }) : {};
		const changes = [...r.changes];
		if (rust.built) {
			changes.push("built the Rust engine");
			// Its own job, never the Node engine's: a new binary starts under the same label.
			const loader = launchctl ?? ((args) => execFileSync("/bin/launchctl", args, { stdio: "ignore" }));
			try {
				loader(["kickstart", "-k", `gui/${uid ?? process.getuid()}/${RUST_LABEL}`]);
			} catch {}
		}
		return { changes, problems: [...early, ...r.problems, ...(rust.problem ? [rust.problem] : [])] };
	};
	const running = engineCode(dir, alive);
	if (running === installed) {
		state.good = installed;
		state.fails = 0;
	} else if (running === undefined && installed !== state.good) {
		state.fails = (state.fails ?? 0) + 1;
		if (state.fails >= FAILS_BEFORE_ROLLBACK && state.good && existsSync(join(root, ".git"))) {
			const bad = installed;
			try {
				git(["-C", root, "checkout", "-q", "-B", "main", state.good]);
			} catch (e) {
				return out({ changes: [], problems: [`rollback to ${state.good} failed: ${e.message}`] }, false);
			}
			state.bad = bad;
			state.fails = 0;
			const loader = launchctl ?? ((args) => execFileSync("/bin/launchctl", args, { stdio: "ignore" }));
			try {
				loader(["kickstart", "-k", `gui/${uid ?? process.getuid()}/${LABEL}`]);
			} catch {}
			return out({ changes: [`went back to ${state.good}`], problems: [`the engine of ${bad} failed to start ${FAILS_BEFORE_ROLLBACK} times in a row; went back to ${state.good}`] }, false);
		}
	}
	const stale = running !== undefined && running !== installed;
	if (!moved && !stale) {
		// A copy set up before setup built the probe: build it once, else nothing to do.
		if (existsSync(probeBuilt(root))) return out({ changes: [], problems: [] });
		const built = buildProbe(root, swift);
		if (built.skipped) return out({ changes: [], problems: [] });
		return out(built.error ? { changes: [], problems: [`probe not built: ${built.error}`] } : { changes: ["built the probe"], problems: [] });
	}
	// The probe is built again from the installed code too: another program may have pulled its sources.
	const problems = [];
	const built = buildProbe(root, swift);
	if (built.error) problems.push(`probe not rebuilt: ${built.error}`);
	if (existsSync(join(root, ".git")) && engineWalking(dir, { alive, now })) return out({ changes: [`left the engine to restart on ${installed} once its walk ends`], problems });
	const loader = launchctl ?? ((args) => execFileSync("/bin/launchctl", args, { stdio: "ignore" }));
	try {
		loader(["kickstart", "-k", `gui/${uid ?? process.getuid()}/${LABEL}`]);
	} catch {
		// the engine job is not loaded: nothing to restart
	}
	const change = moved ? "updated the installed copy and restarted the engine" : `restarted the engine: it ran ${running ?? "unknown code"}, the installed copy is ${installed}`;
	return out({ changes: [change], problems });
}
