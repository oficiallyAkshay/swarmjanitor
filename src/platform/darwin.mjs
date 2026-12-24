/**
 * src/platform/darwin.mjs — the macOS part of the platform module: every
 * operating-system call swarmjanitor makes, every fixed binary path and every
 * macOS folder. The rest of the code reaches these only through
 * src/platform/index.mjs. A port adds a file beside this one with the same names.
 *
 * FAIL CLOSED. A probe that fails, times out or gives an unreadable answer
 * returns null ("could not verify"), and every caller treats null like "in use".
 */

import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statfsSync, writeFileSync } from "node:fs";
import { chmod, lstat, readdir } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { getSystemErrorMap, promisify } from "node:util";

const execFileP = promisify(execFile);

export const supported = true;
export const systemName = "macOS";

// Absolute, because scheduled jobs run with a PATH that has no /usr/sbin: by
// bare name the lookup failed there and every pass read "could not verify".
export const LSOF_BIN = "/usr/sbin/lsof";
export const PS_BIN = "/bin/ps";
export const TOP_BIN = "/usr/bin/top";
const DU_BIN = "/usr/bin/du";
const RM_BIN = "/bin/rm";
const NICE_BIN = "/usr/bin/nice";
const RENICE_BIN = "/usr/bin/renice";
const TASKPOLICY_BIN = "/usr/sbin/taskpolicy";
const OSASCRIPT_BIN = "/usr/bin/osascript";
const GETCONF_BIN = "/usr/bin/getconf";
const LAUNCHCTL_BIN = "/bin/launchctl";
const SW_VERS_BIN = "/usr/bin/sw_vers";
const OPEN_BIN = "/usr/bin/open";
const CURL_BIN = "/usr/bin/curl";
// launchd's own PATH for the scheduled job.
const JOB_PATH = "/usr/bin:/bin:/usr/sbin:/sbin";

/** The reasons a rule gives when the open-file list or the process list could not be read. */
export const OPEN_FILES_FAILED = "lsof failed";
export const PROCESSES_FAILED = "ps failed";

// ── folders ─────────────────────────────────────────────────────────────────

const APP_SUPPORT = "Library/Application Support";
// The folder that holds the Claude desktop app's data folders, one per app copy.
/** The settings folder: settings, records and the cache. */
export const settingsDir = (home = homedir()) => join(home, ".swarmjanitor");
export const appSupportDir = join(homedir(), APP_SUPPORT);
/** The Claude desktop app's worktree registry under `home`. */
export const worktreeRegistryPath = (home = homedir()) => join(home, APP_SUPPORT, "Claude/git-worktrees.json");
// The desktop app's session records (`cwd`, `worktreePath`, `isArchived`) and
// Claude's history folders, one per working directory.
export const appSessionsDir = join(homedir(), APP_SUPPORT, "Claude/claude-code-sessions");
export const historyDir = join(homedir(), ".claude/projects");
export const headlessSessionsDir = join(homedir(), ".claude/sessions");
export const playwrightRoot = join(homedir(), "Library/Caches/ms-playwright");
/** Go's module cache: GOMODCACHE, else `pkg/mod` in the first GOPATH folder, else in ~/go. */
export const goModCacheDir = (env = process.env) => env.GOMODCACHE || join(String(env.GOPATH ?? "").split(":")[0] || join(homedir(), "go"), "pkg", "mod");
/** Caches that download or build again (the developer-cache rule). */
export const devCacheDirs = [
	...[".npm/_cacache", ".npm/_npx", ".cache/pre-commit", ".cache/gh", "Library/Caches/go-build"].map((p) => join(homedir(), p)),
	goModCacheDir(),
	...["Library/Caches/org.swift.swiftpm", "Library/Developer/Xcode/DerivedData"].map((p) => join(homedir(), p)),
];
/** Where the Mac app may be installed. */
export const appDirs = (home = homedir()) => ["/Applications", join(home, "Applications")];
/** Claude's scratch root for this user: `claude-<uid>` in CLAUDE_CODE_TMPDIR, else in /private/tmp. */
export const scratchRoot = (env = process.env) => `${env.CLAUDE_CODE_TMPDIR || "/private/tmp"}/claude-${userId()}`;
// Folders the system or npx empties; a job that points into one stops when it is cleaned.
export const tempRoots = () => ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"];

// The only shape a Chrome-copy root may resolve to: the per-user temp parent
// macOS hands out under /private/var/folders, then X/<bundle id>.code_sign_clone.
export const CHROME_ROOT_RE = /^\/private\/var\/folders\/[^/]{2}\/[^/]+\/X\/(com\.google\.Chrome|org\.chromium\.Chromium)\.code_sign_clone$/;
const CHROME_ROOT_NAMES = ["com.google.Chrome.code_sign_clone", "org.chromium.Chromium.code_sign_clone"];
// The only shape the swept temp folder may resolve to.
export const TEMP_ROOT_RE = /^\/private\/var\/folders\/[^/]{2}\/[^/]+\/T$/;
/** The temp folder every user shares; its entries of this user are swept as the user temp folder's. */
export const sharedTempDir = () => "/tmp";
export const SHARED_TEMP_RE = /^\/private\/tmp$/;
// A temp pass stops when fseventsd uses too much memory; only macOS has it.
export const FSEVENTSD = true;

// ── user, paths, processes ──────────────────────────────────────────────────

// Guarded as Claude Code guards it: a system with no getuid reads 0.
export const userId = () => process.getuid?.() ?? 0;

// APFS compares names case-insensitively, so two spellings are one folder.
export const pathKey = (p) => String(p).toLowerCase();

/** Kill the process group `pid` leads; `killImpl` is only swapped by a test. */
export function killGroup(pid, killImpl = process.kill) {
	killImpl(-pid, "SIGKILL");
}

// Absolute, because a detached session-start process may have no PATH to it.
const UV_CANDIDATES = [join(homedir(), ".local/bin/uv"), join(homedir(), ".cargo/bin/uv"), "/opt/homebrew/bin/uv", "/usr/local/bin/uv"];

export function findUv({ existsSyncImpl = existsSync } = {}) {
	return UV_CANDIDATES.find((p) => existsSyncImpl(p)) ?? null;
}

const GO_CANDIDATES = ["/opt/homebrew/bin/go", "/usr/local/go/bin/go", "/usr/local/bin/go"];

export function findGo({ existsSyncImpl = existsSync } = {}) {
	return GO_CANDIDATES.find((p) => existsSyncImpl(p)) ?? null;
}

/** The folder `npm install --global --prefix <prefix>` puts packages in. */
export const globalModulesDir = (prefix) => join(prefix, "lib", "node_modules");

// The system's error codes by the words the system gives them, in lower case ("permission denied": EACCES).
const CODE_OF = new Map([...getSystemErrorMap().values()].map(([code, words]) => [words, code]));

/**
 * Deletes `path` and everything in it with `rm -rf`, in a process of its own: node's own delete of a tree of 30,000
 * files left the engine 36 to 55 MB of resident memory outside its heap, and one walk that removed a worktree took it
 * over its memory mark. A failure carries the code of rm's first complaint (EACCES, EPERM, ENOTEMPTY).
 */
async function rmTree(path, { execImpl = execFileP } = {}) {
	try {
		await execImpl(RM_BIN, ["-rf", "--", path]);
	} catch (e) {
		const said = String(e?.stderr ?? "").split("\n")[0];
		throw Object.assign(new Error(said || String(e?.message ?? e)), { code: CODE_OF.get(said.slice(said.lastIndexOf(": ") + 2).toLowerCase()) ?? e?.code });
	}
}

/**
 * Delete one folder and everything in it. Some tools leave their own folders read-only (the Go module cache keeps
 * every folder at 0555), so a plain delete fails with EACCES on the first file inside. Then every folder in the tree
 * that this user owns gets its owner's read, write and search bits back, and the delete runs once more. A folder the
 * user does not own, or the parent of `path`, is never changed: its EACCES still reaches the caller.
 */
export async function removeTree(path, { remove = rmTree, uid = process.getuid?.() } = {}) {
	try {
		await remove(path);
	} catch (e) {
		if (e?.code !== "EACCES") throw e;
		await ownFoldersWritable(path, uid);
		await remove(path);
	}
}

/** How many folders one `rm` deletes: its argument list stays far under the system's limit. */
export const TREES_AT_ONCE = 200;

/**
 * Deletes every folder of `paths` with one `rm -rf` for each TREES_AT_ONCE of them, not one each: a clearing that
 * removed 1,308 folders on the dev Mac spent most of its 12 s starting a process for each. Gives the paths that are
 * still there (rm could not delete them); the caller deletes each of those alone with removeTree, which knows the fix
 * for read-only folders and says why it failed.
 */
export async function removeTrees(paths, { execImpl = execFileP } = {}) {
	for (let i = 0; i < paths.length; i += TREES_AT_ONCE) await execImpl(RM_BIN, ["-rf", "--", ...paths.slice(i, i + TREES_AT_ONCE)]).catch(() => {});
	const left = [];
	for (const path of paths) await lstat(path).then(() => left.push(path), () => {});
	return left;
}

/** Adds u+rwx to every folder under `path` (itself included) that `uid` owns. Never follows a link; best effort. */
async function ownFoldersWritable(path, uid) {
	let st;
	try {
		st = await lstat(path);
	} catch {
		return;
	}
	if (!st.isDirectory() || st.uid !== uid) return;
	if ((st.mode & 0o700) !== 0o700) await chmod(path, (st.mode & 0o7777) | 0o700).catch(() => {});
	let names;
	try {
		names = await readdir(path);
	} catch {
		return;
	}
	for (const name of names) await ownFoldersWritable(join(path, name), uid);
}

/** npm run by the given Node when npm sits beside it, so a job with a bare PATH finds it. */
export function npmCommand(nodePath) {
	const cli = join(dirname(dirname(nodePath)), "lib", "node_modules", "npm", "bin", "npm-cli.js");
	return existsSync(cli) ? [nodePath, cli] : ["npm"];
}

// ── probes ──────────────────────────────────────────────────────────────────

// Every process's current working directory, in lsof's machine-readable
// field form (`p<pid>` / `fcwd` / `n<path>` records). -n/-P skip DNS and port
// lookups, -w drops warnings; a clean run exits 0 in ~0.2s.
const LSOF_ARGS = ["-n", "-P", "-w", "-d", "cwd", "-F", "pn"];
const LSOF_OPTS = { maxBuffer: 64 * 1024 * 1024, timeout: 30_000 };

// In the C locale of a scheduled job lsof writes a byte it cannot print as \xHH.
const unescapeBytes = (path) => path.replace(/(?:\\x[0-9a-f]{2})+/gi, (run) => Buffer.from(run.replace(/\\x/gi, ""), "hex").toString("utf8"));

/**
 * Pure: the cwd paths in lsof `-F pn` output. An escaped path is listed both as
 * printed and as read back, since a real name can hold the same characters.
 */
export function parseLsofCwds(stdout) {
	return String(stdout ?? "")
		.split("\n")
		.filter((l) => l.startsWith("n") && l.length > 1)
		.flatMap((l) => {
			const printed = l.slice(1);
			const read = unescapeBytes(printed);
			return read === printed ? [printed] : [printed, read];
		});
}

/** Every live process's cwd, or `null` when lsof could not be run cleanly. */
export async function liveCwds({ execImpl = execFileP } = {}) {
	try {
		const { stdout } = await execImpl(LSOF_BIN, LSOF_ARGS, LSOF_OPTS);
		return parseLsofCwds(stdout);
	} catch {
		return null;
	}
}

/** Every open file path on the system from one lsof pass, or null when lsof failed. */
export async function openFilePaths({ execImpl = execFileP } = {}) {
	try {
		const { stdout } = await execImpl(LSOF_BIN, ["-n", "-P", "-w", "-F", "n"], { maxBuffer: 512 * 1024 * 1024, timeout: 120_000 });
		return parseLsofCwds(stdout);
	} catch {
		return null;
	}
}

function parseLockHolders(stdout) {
	const holders = [];
	for (const line of String(stdout ?? "").split("\n")) {
		if (line.startsWith("p")) holders.push({ pid: line.slice(1), command: "" });
		else if (line.startsWith("c") && holders.length) holders.at(-1).command = line.slice(1);
	}
	return holders;
}

/**
 * The processes (`{ pid, command }`) that hold `file` open; [] when none or when that could not be read. With `pids`
 * only those processes are asked: lsof then reads a few processes, not every one on the Mac (0.4 seconds).
 */
export async function fileHolders(file, { execImpl = execFileP, pids = null } = {}) {
	let stdout;
	try {
		stdout = (await execImpl(LSOF_BIN, ["-n", "-P", "-w", "-F", "pc", ...(pids ? ["-a", "-p", pids.join(",")] : []), file], { timeout: 30_000 })).stdout;
	} catch (e) {
		// lsof exits 1 with no output when nobody holds the file
		stdout = e?.stdout;
	}
	return parseLockHolders(stdout);
}

/** ps `etime` (`[[dd-]hh:]mm:ss`) in ms, or NaN. */
function etimeMs(s) {
	const m = /^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+)$/.exec(s);
	if (!m) return Number.NaN;
	const [, d = 0, h = 0, min, sec] = m;
	return (((Number(d) * 24 + Number(h)) * 60 + Number(min)) * 60 + Number(sec)) * 1000;
}

/** Every process's start time and command line, or null when ps failed or gave an unreadable line. */
export async function processList({ execImpl = execFileP, now = Date.now() } = {}) {
	try {
		const { stdout } = await execImpl(PS_BIN, ["-axww", "-o", "etime=", "-o", "args="], { maxBuffer: 64 * 1024 * 1024, timeout: 30_000 });
		const procs = [];
		for (const line of String(stdout).split("\n")) {
			const m = /^\s*(\S+)\s+(.*)$/.exec(line);
			if (!m) continue;
			const ms = etimeMs(m[1]);
			if (Number.isNaN(ms)) return null;
			procs.push({ startMs: now - ms, args: m[2] });
		}
		return procs;
	} catch {
		return null;
	}
}

// The free-space figure lives on the data volume; `/` is the sealed system one.
export const DATA_VOLUME = "/System/Volumes/Data";

/** Free bytes, total bytes and free percent (one decimal) of `volume`; all null when it cannot be read. */
export function diskSpace(volume = DATA_VOLUME, { statfsImpl = statfsSync } = {}) {
	try {
		const s = statfsImpl(volume);
		const free = Number(s.bavail) * Number(s.bsize);
		const total = Number(s.blocks) * Number(s.bsize);
		if (!(total > 0)) throw new Error("no size");
		return { freeBytes: free, totalBytes: total, freePct: Math.round((free / total) * 1000) / 10 };
	} catch {
		return { freeBytes: null, totalBytes: null, freePct: null };
	}
}

/**
 * Sets the priority of process `pid`: "background" (taskpolicy -b: background priority, held to the efficiency
 * cores), "normal" (taskpolicy -B) or "lowest" (renice 20). Throws when the call fails; with code ESRCH when the
 * process is gone (it can exit between the list read and the call), as `process.kill` does.
 */
export async function setPriority(pid, how, { execImpl = execFileP } = {}) {
	const [bin, args] = how === "lowest" ? [RENICE_BIN, ["-n", "20", "-p", String(pid)]] : [TASKPOLICY_BIN, [how === "background" ? "-b" : "-B", "-p", String(pid)]];
	try {
		await execImpl(bin, args, { timeout: 10_000 });
	} catch (e) {
		if (/No such process/i.test(String(e?.stderr ?? "") + String(e?.message ?? ""))) e.code = "ESRCH";
		throw e;
	}
}

/** The listed size of `path` in bytes; 0 when it cannot be read. */
export async function duBytes(path, { execImpl = execFileP } = {}) {
	try {
		const { stdout } = await execImpl(DU_BIN, ["-sk", path], { timeout: 120_000 });
		const kb = Number.parseInt(String(stdout).split(/\s/)[0], 10);
		return Number.isFinite(kb) ? kb * 1024 : 0;
	} catch {
		return 0;
	}
}

/** `{ path, bytes }` for `dir` and each folder directly under it, from one pass (partial output kept on timeout or when `signal` ends it). */
export async function childSizes(dir, { execImpl = execFileP, timeoutMs = 120_000, lowPriority = false, signal } = {}) {
	let stdout = "";
	const [bin, ...args] = [...(lowPriority ? [NICE_BIN, "-n", "19"] : []), DU_BIN, "-k", "-d", "1", dir];
	try {
		({ stdout } = await execImpl(bin, args, { timeout: timeoutMs, maxBuffer: 16 * 1024 * 1024, signal }));
	} catch (e) {
		stdout = e?.stdout ?? "";
	}
	return String(stdout)
		.split("\n")
		.map((l) => l.match(/^(\d+)\s+(.+)$/))
		.filter(Boolean)
		.map((m) => ({ path: m[2], bytes: Number(m[1]) * 1024 }));
}

/** The user temp folder macOS names, whatever TMPDIR says, or null when it cannot be read. */
export function userTempDir({ execFileSyncImpl = execFileSync } = {}) {
	// It never changes while a process runs: the system's answer is asked once, not by three rules on every walk.
	if (execFileSyncImpl === execFileSync && userTemp !== undefined) return userTemp;
	let tmp = null;
	try {
		tmp = String(execFileSyncImpl(GETCONF_BIN, ["DARWIN_USER_TEMP_DIR"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] })).trim().replace(/\/+$/, "") || null;
	} catch {}
	if (execFileSyncImpl === execFileSync && tmp !== null) userTemp = tmp;
	return tmp;
}
let userTemp;

/** The two Chrome-copy roots under this user's temp parent, or [] when it cannot be read. */
export function chromeCopyRoots(opts) {
	const tmp = userTempDir(opts);
	return tmp ? CHROME_ROOT_NAMES.map((n) => join(dirname(tmp), "X", n)) : [];
}

const MB_IN = { B: 1 / 1024 ** 2, K: 1 / 1024, M: 1, G: 1024 };

/** fseventsd's memory in MB, or null when it cannot be read. top counts compressed pages; ps does not. */
export async function fseventsdMb({ execImpl = execFileP } = {}) {
	try {
		const { stdout } = await execImpl(TOP_BIN, ["-l", "1", "-stats", "command,mem"], { maxBuffer: 16 * 1024 * 1024, timeout: 60_000 });
		const m = /^fseventsd\s+([\d.]+)([BKMG])[+-]?\s*$/m.exec(String(stdout));
		return m ? Math.round(Number(m[1]) * MB_IN[m[2]]) : null;
	} catch {
		return null;
	}
}

/** The system's version ("15.2"), or null when it cannot be read. */
export function osVersion({ execImpl = execFileSync, timeout } = {}) {
	try {
		return String(execImpl(SW_VERS_BIN, ["-productVersion"], { encoding: "utf8", timeout, stdio: ["ignore", "pipe", "ignore"] })).trim();
	} catch {
		return null;
	}
}

// ── the notification ────────────────────────────────────────────────────────

// The words arrive as arguments, never as script text: a folder name cannot run as AppleScript.
const NOTIFY_SCRIPT = ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];

/** Show one notification; false when it could not be shown. */
export async function notify({ title, body }, { execImpl = execFileP } = {}) {
	try {
		await execImpl(OSASCRIPT_BIN, [...NOTIFY_SCRIPT.flatMap((line) => ["-e", line]), title, body], { timeout: 10_000 });
		return true;
	} catch {
		return false;
	}
}

// ── one web request ─────────────────────────────────────────────────────────

/**
 * POSTs `body` (JSON text) to `url` by curl, a program of its own that ends with the request, and follows no
 * redirect. The engine's own `fetch` loads the HTTP client and TLS into the engine: it then held 9 MB more from its
 * first request on and 30 MB more from a later one, for as long as it ran. Rejects when curl fails or `timeoutMs` passes.
 */
export function postJson(url, body, { timeoutMs = 5000, spawnImpl = spawn } = {}) {
	return new Promise((done, fail) => {
		// -q: no curlrc of the person changes the request. The body goes in by stdin, never on the command line.
		const args = ["-q", "-sS", "-o", "/dev/null", "--max-time", String(Math.ceil(timeoutMs / 1000)), "-H", "content-type: application/json", "--data-binary", "@-", url];
		const child = spawnImpl(CURL_BIN, args, { stdio: ["pipe", "ignore", "ignore"], timeout: timeoutMs + 1000 });
		child.on("error", fail);
		child.on("exit", (code) => (code === 0 ? done() : fail(new Error(`curl ended with ${code}`))));
		child.stdin.on("error", () => {});
		child.stdin.end(body);
	});
}

// ── the background job ──────────────────────────────────────────────────────

export const LABEL = "io.github.swarmjanitor.engine";
// The Mac app's login item: its own file, apart from the engine's job.
export const APP_LABEL = "io.github.swarmjanitor.app";
// The update job: `swarmjanitor update --auto` every 5 minutes, which does nothing while `autoUpdate` is off.
export const UPDATE_LABEL = "io.github.swarmjanitor.update";
export const UPDATE_EVERY_SEC = 300;
// Runs with $0 = node and $1 = script; when either is gone it logs one line to its log and stops.
const jobScript = (command) => `m=; [ -x "$0" ] || m="$0"; [ -f "$1" ] || m="$1"; [ -z "$m" ] || { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) swarmjanitor job: $m is missing; run setup again from the installed copy" >&2; exit 0; }; exec "$0" "$1" ${command}`;

const xml = (s) => String(s).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const agentsDir = (home) => join(home, "Library", "LaunchAgents");
export const plistPath = (home) => join(agentsDir(home), `${LABEL}.plist`);
export const appPlistPath = (home) => join(agentsDir(home), `${APP_LABEL}.plist`);
/** The plist file of job `label` under `home`. */
export const labelPlistPath = (home, label) => join(agentsDir(home), `${label}.plist`);

/**
 * The job plist text: the one engine process, started at login and started again by launchd whenever it ends
 * (KeepAlive), at most once every 10 seconds; launchd's own PATH. A job whose node or script is gone exits 0 and
 * launchd does not start it again. With `update`, the update job instead: `update --auto` every
 * UPDATE_EVERY_SEC, its output in update.log.
 */
// The update job runs as background work. The engine runs at standard priority, a nice of 10 below the agents' work:
// as background work macOS keeps it on the efficiency cores, where a walk of seconds took minutes while the Mac was busy.
const BACKGROUND = `	<key>ProcessType</key>
	<string>Background</string>`;
const ENGINE_PRIORITY = `	<key>ProcessType</key>
	<string>Standard</string>
	<key>Nice</key>
	<integer>10</integer>`;

export function jobPlist({ nodePath, scriptPath, dir, update = false }) {
	const args = ["/bin/sh", "-c", jobScript(update ? "update --auto" : "run"), nodePath, scriptPath].map((a) => `\t\t<string>${xml(a)}</string>`).join("\n");
	const when = update
		? `	<key>StartInterval</key>
	<integer>${UPDATE_EVERY_SEC}</integer>`
		: `	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>10</integer>`;
	const log = xml(join(dir, update ? "update.log" : "engine.log"));
	return `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>${update ? UPDATE_LABEL : LABEL}</string>
	<key>ProgramArguments</key>
	<array>
${args}
	</array>
${when}
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>${JOB_PATH}</string>
	</dict>
${update ? BACKGROUND : ENGINE_PRIORITY}
	<key>StandardOutPath</key>
	<string>${log}</string>
	<key>StandardErrorPath</key>
	<string>${log}</string>
</dict>
</plist>
`;
}

/** The app's login item plist: opens `app` at login. */
export function appPlist(app) {
	const args = [OPEN_BIN, "-a", app].map((a) => `\t\t<string>${xml(a)}</string>`).join("\n");
	return `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>${APP_LABEL}</string>
	<key>ProgramArguments</key>
	<array>
${args}
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
`;
}

/** The job file's text, or null when it is missing. */
export function readJob(file) {
	try {
		return readFileSync(file, "utf8");
	} catch {
		return null;
	}
}

/** Delete the job file. */
export const removeJob = (file) => rmSync(file);

/** The real launchctl; `execImpl` is only swapped by a test. A failure carries launchctl's own error text. */
export function defaultLaunchctl(args, execImpl = execFileSync) {
	try {
		execImpl(LAUNCHCTL_BIN, args, { stdio: ["ignore", "ignore", "pipe"], encoding: "utf8" });
	} catch (e) {
		const said = String(e.stderr ?? "").trim();
		throw new Error(said ? `launchctl ${args[0]}: ${said}` : e.message);
	}
}

/** What `launchctl list` prints (the jobs launchd runs for this user, with their pids), or null when it cannot be read. */
export function launchctlList({ execImpl = execFile } = {}) {
	return new Promise((done) => {
		execImpl(LAUNCHCTL_BIN, ["list"], { encoding: "utf8", timeout: 10_000, maxBuffer: 16 * 1024 * 1024 }, (err, out) => done(err || !String(out ?? "").trim() ? null : String(out)));
	});
}

/** The options a test may pass to replace the job's loader, user id and wait between tries. */
export const JOB_SEAMS = ["launchctl", "uid", "wait"];
const ctl = (o) => o.launchctl ?? defaultLaunchctl;
const uidOf = (o) => o.uid ?? userId();

/**
 * Bootout returns before launchd has let go of the job; a bootstrap until then fails ("5: Input/output error").
 * So a bootstrap is tried BOOTSTRAP_TRIES times, BOOTSTRAP_WAIT_MS apart: about 10 seconds in all.
 */
export const BOOTSTRAP_TRIES = 20;
export const BOOTSTRAP_WAIT_MS = 500;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function bootstrap(file, opts) {
	for (let i = 1; ; i++) {
		try {
			return await ctl(opts)(["bootstrap", `gui/${uidOf(opts)}`, file]);
		} catch (e) {
			if (i >= BOOTSTRAP_TRIES) throw e;
			await (opts.wait ?? sleep)(BOOTSTRAP_WAIT_MS);
		}
	}
}

/** Stop the job `label` (`LABEL` or `APP_LABEL`); a job not loaded is no error. */
export async function stopJob(label, opts = {}) {
	try {
		await ctl(opts)(["bootout", `gui/${uidOf(opts)}/${label}`]);
	} catch {
		// not loaded
	}
}

/**
 * Write the file of job `label` (default the engine's) and load it. `old` is the file's earlier text (null: none);
 * on a failed load it is put back and loaded again. Returns null, or the problem.
 */
export async function startJob({ file, text, old, label = LABEL, ...opts }) {
	mkdirSync(dirname(file), { recursive: true });
	writeFileSync(file, text);
	await stopJob(label, opts);
	try {
		await bootstrap(file, opts);
	} catch (e) {
		if (old === null) rmSync(file);
		else {
			writeFileSync(file, old);
			// The older job was booted out above; without this the cleanup would stop.
			try {
				await bootstrap(file, opts);
			} catch (e2) {
				return `launchctl bootstrap failed: ${e.message}; the old file did not load either: ${e2.message}`;
			}
		}
		return `launchctl bootstrap failed: ${e.message}`;
	}
	return null;
}

/** True when job `label` (default the engine's) is loaded. Reads only. */
export function jobLoaded({ label = LABEL, ...opts } = {}) {
	try {
		ctl(opts)(["print", `gui/${uidOf(opts)}/${label}`]);
		return true;
	} catch {
		return false;
	}
}

/** The other background jobs of this user, as `{ label, text }`; [] when there are none to read. */
export function otherJobs({ home, launchAgentsDir = agentsDir(home) }) {
	let files = [];
	try {
		files = readdirSync(launchAgentsDir).filter((f) => f !== `${LABEL}.plist`);
	} catch {
		// no LaunchAgents folder
	}
	return files.map((f) => {
		let text = "";
		try {
			text = readFileSync(join(launchAgentsDir, f), "utf8");
		} catch {
			// unreadable: names nothing
		}
		return { label: `a LaunchAgents file (${f})`, text };
	});
}
