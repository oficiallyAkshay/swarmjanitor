/**
 * src/rules/idle-node-modules.mjs — a `node_modules` folder in a checkout that was unchanged since the last restart or
 * for the idle days. It goes even when the checkout holds unsaved work (that work is never touched: only the folder is
 * removed), while the package file and lockfile exist and git ignores the folder and tracks nothing in it.
 *
 * It runs the judge's `rebuildable` checks and keeps what is not on their idle branch; rebuildable-folders keeps what
 * is on it (for `node_modules`), so each folder has one rule. Both rules must carry the same `idleDays`.
 */

import { JUDGE_CHECKS } from "../judge.mjs";
import { fromLook, rebuildableFolders } from "../rebuildables.mjs";

export default {
	name: "idle-node-modules",
	about: "a node_modules folder in a checkout unchanged since the last restart or for the idle days, with its package file and lockfile present",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: { idleDays: 7 },
	find: (ctx, marks) => rebuildableFolders(ctx, marks, ["node_modules"]),
	checks: [fromLook, ...JUDGE_CHECKS.rebuildable],
	idle: (it) => (it.found.idle ? null : "its checkout changed since the last restart or within the idle days"),
};
