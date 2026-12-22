/**
 * src/rules/resume-bulk-work.mjs — the oldest stopped bulk run (the bulk list the user sets), whole tree, started
 * again once the Mac is cool, one run a pass: the one stopped first is likely nearest to done. Never a run that holds a
 * never-touch process. It acts only when the engine says both memory and CPU are cool, never on a missing reading.
 */

import { bulkRuns, inRun, isCool, isStopped, listsOf, runIn, sameProcess } from "../virama.mjs";

export default {
	name: "resume-bulk-work",
	about: "a stopped bulk run, the oldest first, resumed once the Mac is cool",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "resume",
	on: true,
	marks: { bulk: "", neverTouch: "" },
	async find(ctx, marks) {
		if (!isCool(ctx)) return [];
		const { runs } = await bulkRuns(ctx, marks);
		const run = runs.filter((r) => !r.neverTouch && r.procs.some(isStopped)).sort((a, b) => a.started - b.started)[0];
		return run ? run.procs.filter(isStopped).map((p) => inRun(run, p)) : [];
	},
	checks: [
		({ pid, startKey, look }) => {
			const p = look.procs.find((q) => q.pid === pid && q.startKey === startKey);
			return !p ? "the process is gone" : isStopped(p) ? null : "it is running";
		},
		({ runPid, runStartKey, marks, look }) => (runIn(look.procs, listsOf(marks), runPid, runStartKey)?.neverTouch ? "its run holds a never-touch process" : null),
	],
	idle: () => null,
};
