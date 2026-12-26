/**
 * src/virama.mjs — what the process rules of the "virama" group share (src/rules/dead-test-runs.mjs,
 * idle-tool-servers.mjs, lower-bulk-work.mjs, pause-bulk-work.mjs, resume-bulk-work.mjs): the bulk and never-touch
 * lists as marks, the runs found in a process list, who may never be ended, the session marks of a process, and
 * the readers the fast loop does not carry (the environment, launchd's jobs, working folders, open files).
 * Every reader is a seam in `ctx` with a production default here, so a test hands its own.
 */

import { execFile } from "node:child_process";
import { basename } from "node:path";
import { promisify } from "node:util";
import { readJobPids } from "./launchd.mjs";
import { label, splitExe } from "./names.mjs";
import { childMap, isAlive, matches, subtree } from "./proc.mjs";

// ── the lists, as marks ─────────────────────────────────────────────────────

/** Always kept, whatever the user's list says: the system, the engine itself, virtual machines. */
const BUILT_IN_NEVER_TOUCH = Object.freeze([
	"^/System/",
	"^/usr/libexec/",
	"^/sbin/",
	"(^|/)launchd( |$)",
	"(^|/)WindowServer( |$)",
	"(^|/)kernel_task( |$)",
	"com\\.apple\\.Virtualization",
	"(^|/)(qemu|limactl|colima)( |$)",
	"swarmjanitor",
]);

/** The shipped list of a run holding a match, which is lowered and never paused: a git command holds a lock. */
export const LOWER_ONLY = "(^|/)git( |$)";

/** The entries of a list mark: a JSON array of strings when it starts with "[", else one entry a line. */
function listOf(text) {
	const t = String(text ?? "").trim();
	if (!t) return [];
	if (t.startsWith("[")) {
		const list = JSON.parse(t);
		if (!Array.isArray(list) || list.some((s) => typeof s !== "string")) throw new Error("a list mark is not a list of text");
		return list;
	}
	return t.split("\n").map((s) => s.trim()).filter(Boolean);
}

const patternCache = new Map();

/**
 * The patterns of a list mark. An entry starting "program:" is matched against the program and its first argument
 * only (e.g. "node /x/run.mjs"), never the rest of the command line. An empty or bad entry throws.
 */
export function patterns(text) {
	const key = String(text ?? "");
	let out = patternCache.get(key);
	if (!out) {
		out = listOf(key).map((src) => {
			const program = src.startsWith("program:");
			const body = program ? src.slice("program:".length) : src;
			if (body === "") throw new Error("an empty program: pattern");
			const re = new RegExp(body);
			re.programOnly = program;
			re.src = src; // as written, which names the run's kind
			return re;
		});
		if (patternCache.size > 50) patternCache.clear();
		patternCache.set(key, out);
	}
	return out;
}

/** The lists of one rule's marks, as patterns. A mark the rule does not have is an empty list. */
export function listsOf(marks) {
	return {
		bulkRe: patterns(marks.bulk),
		neverTouchRe: [...patterns(marks.neverTouch), ...BUILT_IN_NEVER_TOUCH.map((s) => new RegExp(s))],
		lowerOnlyRe: patterns(marks.lowerOnly),
		lowerOnlyUnderRe: patterns(marks.lowerOnlyUnder),
		pauseForeground: marks.pauseForeground === true,
	};
}

// ── who is never ended ──────────────────────────────────────────────────────

/** An agent session, by its program's name: `claude`, `codex`. */
const AGENT = /(^| )(claude|codex)$/;

// Always kept from ending. Patterns on the full command line, so a path with a space still matches.
const NEVER_END = Object.freeze({
	"an agent session": [/\.app\/Contents\/MacOS\/(claude|codex)( |$)/], // a desktop app's session, beside AGENT
	"an app": [/^\/Applications\//, /^\/Users\/[^/]+\/Applications\//], // installed apps, their helpers and servers
	"the Outcome Factory engine": [/\/Outcome Factory\/engine\//, /(^|\/)outcome-factory( |$)/],
});

/** Why a process is never ended, or null when a rule may end it. */
export function neverEndReason(p, lists) {
	if (AGENT.test(label(p.command))) return "an agent session";
	for (const [why, res] of Object.entries(NEVER_END)) if (res.some((re) => re.test(p.command))) return why;
	if (matches(lists.neverTouchRe, p.command)) return "never touched";
	return null;
}

/** The first reason any of these processes gives, or null. */
export const neverEndAny = (procs, lists) => procs.map((p) => neverEndReason(p, lists)).find(Boolean) ?? null;

// ── the shape of things ─────────────────────────────────────────────────────

export const SHELL = /^-?(sh|bash|zsh|dash)$/;
export const isShell = (p) => SHELL.test(basename(splitExe(p.command)[0] ?? ""));
export const keyOf = (p) => `${p.pid}@${p.startKey}`;

/** True while `p` is still in `procs` as the same process: same number, same start. */
export const sameProcess = (procs, p) => procs.some((q) => q.pid === p.pid && q.startKey === p.startKey);

/** The processes above `p`, nearest first, up to but not including pid 1. */
export function above(p, byPid) {
	const out = [];
	for (let cur = byPid.get(p.ppid); cur && cur.pid > 1 && !out.includes(cur); cur = byPid.get(cur.ppid)) out.push(cur);
	return out;
}

const TEMP_DIRS = [/^\/private\/var\/folders\//, /^\/var\/folders\//, /^\/private\/tmp\//, /^\/tmp\//];

/**
 * Bulk runs. A run's root is a process whose command matches a bulk pattern while no ancestor does. Each run lists
 * its whole tree and the flags that limit what may be done to it:
 *   neverTouch  the tree holds a never-touch match
 *   pausable    not never-touch, holds no git (lowerOnly) command, started under no lowerOnlyUnder ancestor, and
 *               watched by no terminal (unless pauseForeground)
 * `cwdOf(pids)` maps pids to working folders: a lower-only match whose folder is a temp folder holds no lock anyone
 * else needs, so it does not stop a pause (test suites run git there); without it every match counts.
 * `foreground` is a Set of pids that a terminal's foreground group holds (a person is watching them).
 */
function findRuns(procs, lists, { selfPid = process.pid, cwdOf, alive = () => true, foreground = new Set() } = {}) {
	const byPid = new Map(procs.map((p) => [p.pid, p]));
	const kids = childMap(procs);
	const isBulk = (p) => matches(lists.bulkRe, p.command);
	const runs = [];
	for (const p of procs) {
		if (p.pid === selfPid || !isBulk(p) || above(p, byPid).some(isBulk)) continue;
		const tree = subtree(p, kids).filter((q) => q.pid !== selfPid);
		const neverTouch = tree.some((q) => matches(lists.neverTouchRe, q.command));
		const lockers = tree.filter((q) => matches(lists.lowerOnlyRe, q.command));
		let lowerOnly = lockers.length > 0;
		if (lowerOnly && cwdOf) {
			const cwd = cwdOf(lockers.map((q) => q.pid));
			// A git process that already exited holds no lock. An unreadable folder of a live one counts as a real lock.
			lowerOnly = lockers.some((q) => {
				const dir = cwd.get(q.pid);
				if (dir === undefined) return alive(q.pid);
				return !TEMP_DIRS.some((re) => re.test(`${dir}/`));
			});
		}
		// A run started by a waiting caller (an agent session's tool call) is lost if paused for long: lower it only.
		const under = lists.lowerOnlyUnderRe.length > 0 && above(p, byPid).some((q) => matches(lists.lowerOnlyUnderRe, q.command));
		const watched = tree.some((q) => q.stat.includes("+") || foreground.has(q.pid));
		runs.push({
			rootPid: p.pid,
			startKey: p.startKey,
			started: p.started,
			command: p.command,
			// The run's kind: the first bulk pattern its root command matches, as written in the mark.
			kind: lists.bulkRe.find((re) => matches([re], p.command))?.src ?? null,
			procs: tree,
			neverTouch,
			watched,
			pausable: !neverTouch && !lowerOnly && !under && (lists.pauseForeground || !watched),
		});
	}
	return runs;
}

/** True when the process is stopped (state T). */
export const isStopped = (p) => p.stat.startsWith("T");

// ── readers the fast loop does not carry ────────────────────────────────────

/**
 * The session marks of each process, from `ps -E` lines of "pid start command environment". Only what follows the
 * known command line is read, and only these two names; two different answers count as none. A process with either
 * mark gets `{ pid, session }`, the missing one null. A line is taken only when its start (within two seconds) and
 * its command are those of the record, so a process the number was reused by is never given another's marks.
 */
export function parseOwners(text, procs) {
	const byPid = new Map(procs.map((p) => [p.pid, p]));
	const out = new Map();
	// One line at a time, never a list of every line: a line holds the whole environment of a process.
	for (let at = 0; at < text.length; ) {
		let end = text.indexOf("\n", at);
		if (end < 0) end = text.length;
		const line = text.slice(at, end);
		at = end + 1;
		const m = /^\s*(\d+)\s+(\w{3}\s+\w{3}\s+\d+\s+[\d:]+\s+\d{4})\s+(.*)$/.exec(line);
		const p = m && byPid.get(Number(m[1]));
		if (!p || Math.abs(Date.parse(m[2]) - p.started) > 2000 || !m[3].startsWith(`${p.command} `)) continue;
		const env = m[3].slice(p.command.length);
		const only = (re) => {
			const found = new Set();
			for (const x of env.matchAll(re)) if (found.add(x[1]).size > 1) break;
			return found.size === 1 ? [...found][0] : null;
		};
		const pid = Number(only(/(?<= )CLAUDE_PID=(\d+)(?= |$)/g));
		const session = only(/(?<= )CLAUDE_CODE_SESSION_ID=([\w-]+)(?= |$)/g);
		if (pid > 1 || session) out.set(p.pid, { pid: pid > 1 ? pid : null, session });
	}
	return out;
}

const execFileP = promisify(execFile);

// Fixed program paths, as the platform's own readers use (src/platform/darwin.mjs): a scheduled job's PATH has no /usr/sbin.
const darwin = process.platform === "darwin";
export const PS = darwin ? "/bin/ps" : "ps";
const LAUNCHCTL = darwin ? "/bin/launchctl" : "launchctl";
const LSOF = darwin ? "/usr/sbin/lsof" : "lsof";

/** How long each reader waits for its program: the fast loop's one-second watch never waits on one longer. */
export const READ_TIMEOUT_MS = 20_000;

/** The default runner of the readers: the program's output as text, ended by the timeout (a rejection then). */
export const runText = async (file, args, opts = {}) => (await execFileP(file, args, { encoding: "utf8", timeout: READ_TIMEOUT_MS, killSignal: "SIGKILL", ...opts })).stdout;

/**
 * pid -> { pid, session } of the session that started each process; null when it cannot be read in time. With `pids`
 * only those processes' environments are read (`ps -p`), else all of the caller's own.
 */
export async function readOwners(procs, pids = null, run = runText) {
	try {
		const which = pids ? (pids.length ? ["-Eww", "-p", pids.join(",")] : null) : ["-Eaxww"];
		if (!which) return new Map();
		return parseOwners(await run(PS, [...which, "-o", "pid=,lstart=,command="], { maxBuffer: 64 * 1024 * 1024 }), procs);
	} catch {
		return null;
	}
}

/** The pids launchd runs as jobs; null when unknown (then nothing counts as adopted). */
export async function readLaunchdPids(run = runText) {
	try {
		return await readJobPids(() => run(LAUNCHCTL, ["list"]));
	} catch {
		return null;
	}
}

/** Each pid's working folder, from one lsof call; an unreadable pid is left out. */
async function readCwds(pids, run = runText) {
	const out = new Map();
	if (pids.length === 0) return out;
	try {
		let pid = null;
		for (const line of (await run(LSOF, ["-a", "-d", "cwd", "-Fpn", "-p", pids.join(",")])).split("\n")) {
			if (line.startsWith("p")) pid = Number(line.slice(1));
			else if (line.startsWith("n") && pid !== null) out.set(pid, line.slice(1));
		}
	} catch {}
	return out;
}

/** Which of these pids a terminal's foreground group holds (state with "+"), from one ps call. */
async function readForeground(pids, run = runText) {
	const out = new Set();
	if (pids.length === 0) return out;
	try {
		for (const line of (await run(PS, ["-o", "pid=,stat=", "-p", pids.join(",")])).split("\n")) {
			const [pid, stat] = line.trim().split(/\s+/);
			if (stat?.includes("+")) out.add(Number(pid));
		}
	} catch {}
	return out;
}

/** The readers a rule's find uses: `ctx`'s own where a test gave one, else the real one. */
export const readersOf = (ctx) => ({
	owners: ctx.owners ?? readOwners,
	launchdPids: ctx.launchdPids ?? readLaunchdPids,
	cwdOf: ctx.cwdOf ?? readCwds,
	foreground: ctx.foreground ?? readForeground,
	alive: ctx.alive ?? isAlive,
});

/** The Mac is hot on memory, or on memory or CPU. The engine hands both in `ctx`; a missing one is not hot. */
export const memoryHot = (ctx) => ctx.memHot === true;
/**
 * What bulk work may never touch, as a test on one process: the engine and its probe (`ctx.skipPids`), and a program
 * that serves others (it listens on a port or a local socket: its pid is in `ctx.listening`, from heat.mjs listenerPids).
 * `ctx.listening` null means the listeners are not read yet: the rules act on nothing until they are.
 */
export function untouchable(ctx) {
	const skip = new Set(ctx.skipPids ?? []);
	return (p) => skip.has(p.pid) || Boolean(ctx.listening?.has(p.pid));
}
export const listenersUnread = (ctx) => ctx.listening === null;
export const anyHot = (ctx) => ctx.memHot === true || ctx.cpuHot === true;
export const isCool = (ctx) => ctx.memHot === false && ctx.cpuHot === false;

// ── tool servers ────────────────────────────────────────────────────────────

export const isAgent = (p) => AGENT.test(label(p.command));
const isNpx = (p) => /^(npx|node npx|node npx-cli\.js)$/.test(label(p.command)) || /^npm exec( |$)/.test(p.command);

/**
 * Every tool server, with the processes above it up to its agent session: its parent is a session, or npx under
 * one (npx may start it through a shell). A shell straight under a session is a tool call.
 */
export function toolServers(procs) {
	const byPid = new Map(procs.map((p) => [p.pid, p]));
	const out = [];
	for (const p of procs) {
		if (isAgent(p) || isNpx(p) || isShell(p)) continue;
		const chain = [];
		let cur = byPid.get(p.ppid);
		if (cur && isShell(cur)) {
			chain.push(cur);
			cur = byPid.get(cur.ppid);
			if (!cur || !isNpx(cur)) continue;
		}
		if (cur && isNpx(cur)) {
			chain.push(cur);
			cur = byPid.get(cur.ppid);
		}
		if (!cur || !isAgent(cur)) continue;
		out.push({ proc: p, chain: [...chain, cur] });
	}
	return out;
}

/** Parse `lsof -F pftdn`: pid -> its open files, each { type, dev, name }. */
export function parseLsof(text) {
	const out = new Map();
	let files = null;
	let f = null;
	for (const line of text.split("\n")) {
		const [k, v] = [line[0], line.slice(1)];
		if (k === "p") out.set(Number(v), (files = []));
		else if (k === "f" && files) files.push((f = { type: "", dev: "", name: "" }));
		else if (f && k === "t") f.type = v;
		else if (f && k === "d") f.dev = v;
		else if (f && k === "n") f.name = v;
	}
	return out;
}

/**
 * A copy has connected when it holds a network connection, or a pipe or local socket whose other end is neither its
 * own nor held by the session that started it (and the npx and shell between them).
 */
export function connected(server, files) {
	const ends = new Set();
	for (const q of [server.proc, ...server.chain]) for (const f of files.get(q.pid) ?? []) if (f.dev) ends.add(f.dev);
	return (files.get(server.proc.pid) ?? []).some((f) => {
		if (/^IPv[46]$/.test(f.type)) return f.name.includes("->");
		return (f.type === "PIPE" || f.type === "unix") && f.name.startsWith("->0x") && !ends.has(f.name.slice(2));
	});
}

/** The open files of these processes from one `lsof` call, or null when it fails. A gone pid is no failure. */
export function readOpenFiles(pids) {
	return new Promise((done) => {
		execFile(LSOF, ["-n", "-P", "-F", "pftdn", "-p", pids.join(",")], { encoding: "utf8", timeout: 20_000, maxBuffer: 64 * 1024 * 1024 }, (err, out) =>
			done(err && !out ? null : parseLsof(out ?? "")),
		);
	});
}

// ── the bulk work rules ─────────────────────────────────────────────────────

/**
 * The bulk runs of a process list, read as the pause step does: a terminal's foreground group and a git command's
 * working folder are read (one call each) only when some run has them to decide. `[]` when the rule has no bulk list.
 */
export async function bulkRuns(ctx, marks) {
	const lists = listsOf(marks);
	if (lists.bulkRe.length === 0) return { lists, runs: [] };
	const procs = ctx.processes;
	const first = findRuns(procs, lists);
	if (first.length === 0) return { lists, runs: [] };
	const read = readersOf(ctx);
	const foreground = await read.foreground(first.flatMap((r) => r.procs.map((p) => p.pid)));
	// A git command's working folder is read ahead, for the runs that hold one.
	const lockers = first.flatMap((r) => r.procs.filter((q) => matches(lists.lowerOnlyRe, q.command)).map((q) => q.pid));
	const cwd = lockers.length ? await read.cwdOf(lockers) : new Map();
	return { lists, runs: findRuns(procs, lists, { foreground, cwdOf: () => cwd, alive: read.alive }) };
}

/** The run whose root is `rootPid` (and start `startKey`) in `procs`, as findRuns reads it, or undefined. */
export const runIn = (procs, lists, rootPid, startKey) => findRuns(procs, lists).find((r) => r.rootPid === rootPid && r.startKey === startKey);

/** A candidate of a run: the process, and which run it belongs to. */
export const inRun = (run, p) => ({ ...p, runPid: run.rootPid, runStartKey: run.startKey });
