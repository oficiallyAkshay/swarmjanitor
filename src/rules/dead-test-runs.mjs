/**
 * src/rules/dead-test-runs.mjs — a `node --test` run a Claude Code session left behind when it ended. A session puts
 * its own process number (CLAUDE_PID) and session id (CLAUDE_CODE_SESSION_ID) into the environment of everything it
 * starts; that survives a wrapper shell and an adoption by launchd, so it tells a leftover of an ended session from a
 * background run of a live one. The rule needs exactly that proof and goes only while memory is hot: no proof, no act.
 */

import { basename } from "node:path";
import { splitExe } from "../names.mjs";
import { childMap, matches, subtree } from "../proc.mjs";
import { above, isShell, listsOf, memoryHot, neverEndAny, readersOf, sameProcess } from "../virama.mjs";
import { ruleFacts } from "../facts.mjs";

/** `node`, then only flags up to `--test`: never a script that takes --test, or a shell that names it. */
function isTestRun(p) {
	const [exe, ...args] = splitExe(p.command);
	if (basename(exe ?? "") !== "node") return false;
	const flags = args.slice(0, args.findIndex((a) => !a.startsWith("-")) >>> 0);
	return flags.includes("--test");
}

/** Every test run, each with its whole tree and the processes above it, nearest first. */
export function testRuns(procs) {
	const byPid = new Map(procs.map((p) => [p.pid, p]));
	const kids = childMap(procs);
	const runs = [];
	for (const root of procs.filter(isTestRun)) {
		const up = above(root, byPid);
		if (!up.some(isTestRun)) runs.push({ root, above: up, tree: subtree(root, kids) });
	}
	return runs;
}

/** Why a run must be left alone, or null when its session has ended for certain. */
export function keepReason({ root, above: up, tree }, { procs, lists, jobs, owners }) {
	const all = [...up, ...tree];
	const mine = new Set(all.map((p) => p.pid));
	// An owner started before what it owns: a process with its number that started later is another one.
	const alive = (owner, p) => owner?.pid > 1 && procs.some((q) => q.pid === owner.pid && q.started <= p.started);
	const held = neverEndAny(all, lists);
	if (held === "an agent session") return "its session is live";
	if (all.some((p) => alive(owners.get(p.pid), p))) return "its session is live";
	// The same session may go on in a new process after a resume: its id in any other process keeps the run, in the
	// environment or the command line. A process whose own session process has ended is no such proof.
	const ids = new Set(all.map((p) => owners.get(p.pid)?.session).filter(Boolean));
	const showsId = (q, id) => q.command.includes(id) || (owners.get(q.pid)?.session === id && (!owners.get(q.pid).pid || alive(owners.get(q.pid), q)));
	if ([...ids].some((id) => procs.some((q) => !mine.has(q.pid) && showsId(q, id)))) return "its session is live";
	if (held) return held;
	// From here, proof that the session owned it: up to launchd, every process shows both marks of one session, and
	// each is a shell or part of a bulk run. A service or tmux a session once started is neither.
	const chain = [root, ...up];
	const top = chain.at(-1);
	if (top.ppid !== 1 || jobs.has(top.pid)) return "no ended session owns it";
	if (!chain.every((p) => owners.get(p.pid)?.pid && owners.get(p.pid)?.session)) return "a session mark is missing";
	if (new Set(chain.map((p) => owners.get(p.pid).session)).size !== 1) return "two sessions in its chain";
	const isBulk = (p) => matches(lists.bulkRe, p.command);
	const inBulk = (i) => up.slice(i).some((p) => !isShell(p) && isBulk(p));
	if (!up.every((p, i) => isShell(p) || inBulk(i))) return "no ended session owns it";
	return null;
}

export default {
	...ruleFacts("dead-test-runs"),
	async find(ctx, marks) {
		if (!memoryHot(ctx)) return [];
		const runs = testRuns(ctx.processes);
		if (runs.length === 0) return [];
		const read = readersOf(ctx);
		const lists = listsOf(marks);
		const procs = ctx.processes;
		// Candidates are chosen before any environment is read: first only the processes of the runs (each run and what
		// is above and below it), and the rest of the environments, with launchd's jobs, only when a run is still
		// without a reason to keep it. More marks only add reasons to keep, so a run kept now stays kept.
		const members = [...new Set(runs.flatMap((r) => [...r.above, ...r.tree].map((p) => p.pid)))];
		let owners = await read.owners(procs, members);
		let jobs = new Set();
		// An unreadable state is no proof.
		if (!owners) return [];
		const open = (o, j) => runs.filter((r) => !keepReason(r, { procs, lists, jobs: j, owners: o }));
		if (open(owners, jobs).length) {
			[jobs, owners] = await Promise.all([read.launchdPids(), read.owners(procs)]);
			if (!jobs || !owners) return [];
		}
		const out = [];
		for (const run of runs) {
			if (keepReason(run, { procs: ctx.processes, lists, jobs, owners })) continue;
			// The session may come back before the act: the proof is read again from the list then in hand.
			const proof = (procs) => {
				const root = procs.find((p) => p.pid === run.root.pid && p.startKey === run.root.startKey);
				if (!root) return "it is gone";
				const now = testRuns(procs).find((r) => r.root.pid === root.pid);
				return now ? keepReason(now, { procs, lists, jobs, owners }) : "it is no longer a test run";
			};
			for (const p of run.tree) out.push({ ...p, runPid: run.root.pid, proof });
		}
		return out;
	},
	checks: [
		({ pid, startKey, look }) => (sameProcess(look.procs, { pid, startKey }) ? null : "the process is gone"),
		({ proof, look }) => proof(look.procs),
	],
	idle: () => null,
};
