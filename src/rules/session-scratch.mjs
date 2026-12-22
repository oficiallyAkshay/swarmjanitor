/**
 * src/rules/session-scratch.mjs — each session's scratch folder in Claude's scratch root. The judge's `scratch`
 * checks decide: its session is over, or nothing in it changed since the last restart or for the idle days; nothing
 * uses it; and no git copy inside holds unsaved work.
 */

import { scratchCandidates } from "../worktrees-find.mjs";

export default {
	name: "session-scratch",
	about: "a session's scratch folder in Claude's scratch root",
	subject: "folder",
	owner: "session",
	judge: "scratch",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: { idleDays: 7 },
	find: (ctx, marks) => scratchCandidates(ctx, { idleDays: marks.idleDays }),
	idle: () => null,
};
