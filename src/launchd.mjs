/**
 * src/launchd.mjs — whether a process is a job launchd runs, or part of one. launchd starts a job with parent 1, the
 * same parent a leftover has, so the parent alone never tells them apart; ending a job only makes launchd start it
 * again. Every rule asks here before it ends, pauses or slows a process (src/rules.mjs, src/daemon.mjs). When launchd
 * cannot be asked, the answer is "keep it".
 */

import { pidMap } from "./proc.mjs";

/** The running jobs in `launchctl list` output (lines of pid, last exit status and label): label to pid. */
export function parseJobs(text) {
	const jobs = new Map();
	for (const line of String(text ?? "").split("\n")) {
		const m = /^\s*(\d+)\s+(?:-?\d+|-)\s+(\S+)/.exec(line);
		if (m && Number(m[1]) > 0) jobs.set(m[2], Number(m[1]));
	}
	return jobs;
}

/**
 * The job that runs process `p`, or part of it: `p` itself, or a process above it, is a running job. `jobs` is a set
 * of pids, or null when launchd could not be asked. Gives a reason to keep it, or null when it is no job's.
 */
export function jobKeep(p, procs, jobs) {
	if (!(jobs instanceof Set)) return "launchd cannot be asked whether it is a job, so it is kept";
	const byPid = pidMap(procs ?? []);
	const seen = new Set();
	for (let cur = p; cur && cur.pid > 1 && !seen.has(cur.pid); cur = byPid.get(cur.ppid)) {
		seen.add(cur.pid);
		if (jobs.has(cur.pid)) return cur === p ? "launchd runs it as a job" : "it is part of a job launchd runs";
	}
	return null;
}

/** Asks once: a function that gives the jobs of `ask()` (a set, or null on any failure) the first time and again after. */
export function askOnce(ask) {
	let done = null;
	return () => (done ??= Promise.resolve().then(ask).then((r) => (r instanceof Set ? r : null), () => null));
}

/** The running jobs' pids from the platform's `launchctl list`, or null when it cannot be read. */
export async function readJobPids(list) {
	const text = await list();
	return typeof text === "string" ? new Set(parseJobs(text).values()) : null;
}
