/**
 * src/rules/rebuildable-folders.mjs — a `node_modules` or Swift `.build` folder in a linked worktree that can be made
 * again: git ignores it and tracks nothing in it, the worktree holds no unfinished work, nothing uses it, and the
 * package file and lockfile are committed and unchanged. A worktree the app does not own goes only when space is low.
 *
 * An idle checkout's `node_modules` is the rule idle-node-modules's: the judge's check settles that branch too, and
 * this rule keeps what that branch took, so the two never pick one folder for different reasons. Both rules must
 * carry the same `idleDays` for that to hold.
 */

import { JUDGE_CHECKS } from "../judge.mjs";
import { fromLook, rebuildableFolders } from "../rebuildables.mjs";

const idleBranchIsTheOtherRules = (it) => (it.found.idle && it.name === "node_modules" ? "idle: idle-node-modules decides it" : null);

export default {
	name: "rebuildable-folders",
	about: "a node_modules or Swift .build folder in a linked worktree that git ignores, with no unfinished work, no use, and a committed lockfile",
	subject: "folder",
	owner: "none",
	rebuildable: true,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: { idleDays: 7 },
	find: (ctx, marks) => rebuildableFolders(ctx, marks),
	checks: [fromLook, ...JUDGE_CHECKS.rebuildable, idleBranchIsTheOtherRules],
	// The judge's own checks decided what a rebuildable folder needs; nothing is left for idle to ask.
	idle: () => null,
};
