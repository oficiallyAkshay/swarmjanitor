/**
 * src/rules/lower-bulk-work.mjs — the processes of a bulk run (a test suite, a build, a install: the bulk list the
 * user sets) while the Mac is hot, run at the lowest priority so the person's own work keeps its speed. Never a run
 * that holds a never-touch process. A run with a git command or one a person watches in a terminal is lowered too:
 * lowering costs it nothing but speed. Lowering again a process already lowered changes nothing.
 */

import { anyHot, bulkRuns, listenersUnread, untouchable, inRun, listsOf, runIn, sameProcess } from "../virama.mjs";

export default {
	name: "lower-bulk-work",
	about: "a process of a bulk run (the bulk list) that holds no never-touch process, lowered while the Mac is hot",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "lower",
	on: true,
	marks: { bulk: "", neverTouch: "" },
	async find(ctx, marks) {
		if (!anyHot(ctx) || listenersUnread(ctx)) return [];
		const { runs } = await bulkRuns(ctx, marks);
		const never = untouchable(ctx);
		return runs.filter((r) => !r.neverTouch).flatMap((r) => r.procs.filter((p) => !never(p)).map((p) => inRun(r, p)));
	},
	checks: [
		({ pid, startKey, look }) => (sameProcess(look.procs, { pid, startKey }) ? null : "the process is gone"),
		// A never-touch process may have joined the run since it was found.
		({ runPid, runStartKey, marks, look }) => (runIn(look.procs, listsOf(marks), runPid, runStartKey)?.neverTouch ? "its run holds a never-touch process" : null),
	],
	idle: () => null,
};
