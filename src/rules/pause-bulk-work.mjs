/**
 * src/rules/pause-bulk-work.mjs — the newest bulk run (the bulk list the user sets), whole tree, stopped while the
 * Mac is hot, one run a pass. Never a run that holds a never-touch process or a git command (a stopped git holds its
 * lock), never one started under a lowerOnlyUnder ancestor (an agent session's tool call is lost if paused for long),
 * and never one a person watches in a terminal unless pauseForeground is set. A run found stopped is skipped: the
 * next newest is taken. The record that a pause happened, so a restart resumes it, belongs to the engine that acts.
 */

import { anyHot, bulkRuns, listenersUnread, untouchable, inRun, isStopped, LOWER_ONLY, listsOf, patterns, runIn, sameProcess } from "../virama.mjs";
import { matches } from "../proc.mjs";

export default {
	name: "pause-bulk-work",
	about: "the newest bulk run that holds no git command, no never-touch process and is no one's foreground work, paused while the Mac is hot",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "pause",
	on: true,
	marks: { bulk: "", neverTouch: "", lowerOnly: LOWER_ONLY, lowerOnlyUnder: "", pauseForeground: false },
	async find(ctx, marks) {
		if (!anyHot(ctx) || listenersUnread(ctx)) return [];
		const { runs } = await bulkRuns(ctx, marks);
		// A run that holds the engine, its probe or a program that serves others is never paused.
		const never = untouchable(ctx);
		const run = runs.filter((r) => r.pausable && !isStopped(r.procs[0]) && !r.procs.some(never)).sort((a, b) => b.started - a.started)[0];
		if (!run) return [];
		const treePids = run.procs.map((p) => p.pid);
		return run.procs.map((p) => ({ ...inRun(run, p), treePids }));
	},
	checks: [
		({ pid, startKey, look }) => (sameProcess(look.procs, { pid, startKey }) ? null : "the process is gone"),
		// Between the read and the stop the run may start a process the rules protect: then it is left running.
		({ runPid, runStartKey, treePids, marks, look }) => {
			const lists = listsOf(marks);
			const run = runIn(look.procs, lists, runPid, runStartKey);
			if (!run) return "its run is gone";
			if (run.neverTouch) return "its run holds a never-touch process";
			const known = new Set(treePids);
			return run.procs.some((q) => !known.has(q.pid) && matches(patterns(marks.lowerOnly), q.command)) ? "it started a process the rules protect" : null;
		},
	],
	idle: () => null,
};
