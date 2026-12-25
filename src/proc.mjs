// Reads the process table: the processes, their children and who is alive.

import { splitExe } from "./names.mjs";
import { PS, runText } from "./virama.mjs";

const PS_ARGS = ["-axww", "-o", "pid=,ppid=,uid=,stat=,pcpu=,rss=,lstart=,command="];
// The user id is optional (the judge reads it: a process of another user is never touched); stat starts with a
// letter. lstart looks like "Wed Nov 25 21:19:03 2026" (5 fields).
const LINE = /^\s*(\d+)\s+(\d+)\s+(?:(\d+)\s+)?([A-Za-z<]\S*)\s+([\d.]+)\s+(?:(\d+)\s+)?(\w{3}\s+\w{3}\s+\d+\s+[\d:]+\s+\d{4})\s+(.*)$/;

/** Parse `ps` output into process records. Lines that do not parse are skipped. */
export function parsePs(text) {
	const out = [];
	for (let at = 0; at < text.length; ) {
		let end = text.indexOf("\n", at);
		if (end < 0) end = text.length;
		const m = LINE.exec(text.slice(at, end));
		at = end + 1;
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

/** The process table, read with the one reader of virama.mjs: ended by its timeout (a rejection then), never blocking the loop. */
export async function readProcesses(run = runText) {
	return parsePs(await run(PS, PS_ARGS, { maxBuffer: 64 * 1024 * 1024 }));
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

/** True when a pid still belongs to the process that started at startKey (guards pid reuse). */
export function samePid(procs, pid, startKey) {
	return procs.some((p) => p.pid === pid && p.startKey === startKey);
}
