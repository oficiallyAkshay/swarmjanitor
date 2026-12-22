// Reads the process table and groups it into runs: one bulk command and everything under it.

import { execFileSync } from "node:child_process";
import { splitExe } from "./names.mjs";

const PS_ARGS = ["-axww", "-o", "pid=,ppid=,uid=,stat=,pcpu=,rss=,lstart=,command="];
// The user id is optional (the judge reads it: a process of another user is never touched); stat starts with a
// letter. lstart looks like "Wed Nov 25 21:19:03 2026" (5 fields).
const LINE = /^\s*(\d+)\s+(\d+)\s+(?:(\d+)\s+)?([A-Za-z<]\S*)\s+([\d.]+)\s+(?:(\d+)\s+)?(\w{3}\s+\w{3}\s+\d+\s+[\d:]+\s+\d{4})\s+(.*)$/;

/** Parse `ps` output into process records. Lines that do not parse are skipped. */
export function parsePs(text) {
	const out = [];
	for (const line of text.split("\n")) {
		const m = LINE.exec(line);
		if (!m) continue;
		const started = Date.parse(m[7]);
		out.push({
			pid: Number(m[1]),
			ppid: Number(m[2]),
			...(m[3] ? { uid: Number(m[3]) } : {}),
			stat: m[4],
			cpu: Number(m[5]),
			rssKb: m[6] ? Number(m[6]) : 0,
			started: Number.isFinite(started) ? started : 0,
			startKey: m[7].replace(/\s+/g, " "),
			command: m[8],
		});
	}
	return out;
}

export function readProcesses() {
	return parsePs(execFileSync("ps", PS_ARGS, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
}

/** Is a process alive? A process of another user still counts. */
export function isAlive(pid) {
	try {
		process.kill(pid, 0);
		return true;
	} catch (e) {
		return e.code === "EPERM";
	}
}

const pidMaps = new WeakMap();

/**
 * The processes of the list `procs` by process id, built once per list (a list of the same length): the fast loop asks it
 * for each of about 700 processes, and a map built on each ask cost most of the loop's CPU.
 */
export function pidMap(procs) {
	let hit = pidMaps.get(procs);
	if (!hit || hit.length !== procs.length) pidMaps.set(procs, (hit = { length: procs.length, map: new Map(procs.map((p) => [p.pid, p])) }));
	return hit.map;
}

export function childMap(procs) {
	const kids = new Map();
	for (const p of procs) {
		if (!kids.has(p.ppid)) kids.set(p.ppid, []);
		kids.get(p.ppid).push(p);
	}
	return kids;
}

/** Every descendant of root, root first. */
export function subtree(root, kids) {
	const out = [];
	const stack = [root];
	const seen = new Set();
	while (stack.length) {
		const p = stack.pop();
		if (seen.has(p.pid)) continue;
		seen.add(p.pid);
		out.push(p);
		for (const k of kids.get(p.pid) ?? []) stack.push(k);
	}
	return out;
}

const programPart = (cmd) => splitExe(cmd).slice(0, 2).join(" ");
const matchOne = (re, cmd) => re.test(re.programOnly ? programPart(cmd) : cmd);
export const matches = (res, cmd) => res.some((re) => matchOne(re, cmd));

const TEMP_DIRS = [/^\/private\/var\/folders\//, /^\/var\/folders\//, /^\/private\/tmp\//, /^\/tmp\//];

/**
 * Find bulk runs. A run's root is a process whose command matches a bulk pattern while no
 * ancestor does. Each run lists its whole tree and the flags that limit what may be done to it.
 * `cwdOf(pids)` (optional) maps pids to working folders. A lower-only match (git) whose folder is a
 * temp folder holds no lock anyone else needs, so it does not stop a pause; test suites run git there.
 * Without `cwdOf`, every lower-only match counts, which is enough where `pausable` is not read.
 */
const defaultIsAlive = isAlive;

export function findRuns(procs, cfg, selfPid = process.pid, { cwdOf, isAlive } = {}) {
	const byPid = new Map(procs.map((p) => [p.pid, p]));
	const kids = childMap(procs);
	const isBulk = (p) => matches(cfg.bulkRe, p.command);
	const hasBulkAncestor = (p) => {
		const seen = new Set();
		let cur = byPid.get(p.ppid);
		while (cur && !seen.has(cur.pid) && cur.pid > 1) {
			if (isBulk(cur)) return true;
			seen.add(cur.pid);
			cur = byPid.get(cur.ppid);
		}
		return false;
	};
	const runs = [];
	for (const p of procs) {
		if (p.pid === selfPid || !isBulk(p) || hasBulkAncestor(p)) continue;
		const tree = subtree(p, kids).filter((q) => q.pid !== selfPid);
		const neverTouch = tree.some((q) => matches(cfg.neverTouchRe, q.command));
		const lockers = tree.filter((q) => matches(cfg.lowerOnlyRe, q.command));
		let lowerOnly = lockers.length > 0;
		if (lowerOnly && cwdOf) {
			const cwd = cwdOf(lockers.map((q) => q.pid));
			// A git process that already exited holds no lock. An unreadable folder of a live one
			// counts as a real lock: fail safe.
			lowerOnly = lockers.some((q) => {
				const dir = cwd.get(q.pid);
				if (dir === undefined) return (isAlive ?? defaultIsAlive)(q.pid);
				return !TEMP_DIRS.some((re) => re.test(`${dir}/`));
			});
		}
		// A run started by a waiting caller (an agent session's tool call) is lost if paused for long: lower it only.
		let under = false;
		if (cfg.lowerOnlyUnderRe?.length) {
			const seenUp = new Set();
			for (let cur = byPid.get(p.ppid); cur && cur.pid > 1 && !seenUp.has(cur.pid); cur = byPid.get(cur.ppid)) {
				seenUp.add(cur.pid);
				if (matches(cfg.lowerOnlyUnderRe, cur.command)) {
					under = true;
					break;
				}
			}
		}
		// "+" in stat: the process is in its terminal's foreground group (a person is watching it).
		const foreground = tree.some((q) => q.stat.includes("+"));
		runs.push({
			id: `${p.pid}@${p.startKey}`,
			rootPid: p.pid,
			startKey: p.startKey,
			started: p.started,
			command: p.command,
			// The run's kind: the first bulk pattern its root command matches, as written in the config.
			kind: cfg.bulkRe.find((re) => matchOne(re, p.command))?.src ?? null,
			pids: tree.map((q) => q.pid),
			procs: tree,
			cpu: tree.reduce((n, q) => n + (q.cpu || 0), 0),
			neverTouch,
			pausable: !neverTouch && !lowerOnly && !under && (cfg.pauseForeground || !foreground),
		});
	}
	return runs;
}

/** True when a pid still belongs to the process that started at startKey (guards pid reuse). */
export function samePid(procs, pid, startKey) {
	return procs.some((p) => p.pid === pid && p.startKey === startKey);
}
