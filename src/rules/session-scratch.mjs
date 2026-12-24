/**
 * src/rules/session-scratch.mjs — each session's scratch folder in Claude's scratch root. The judge's `scratch`
 * checks decide: its session is over, or nothing in it changed since the last restart or for the idle days; nothing
 * uses it; and no git copy inside holds unsaved work.
 */

import { scratchCandidates } from "../worktrees-find.mjs";
import { ruleFacts } from "../facts.mjs";

export default {
	...ruleFacts("session-scratch"),
	find: (ctx, marks) => scratchCandidates(ctx, { idleDays: marks.idleDays }),
	idle: () => null,
};
