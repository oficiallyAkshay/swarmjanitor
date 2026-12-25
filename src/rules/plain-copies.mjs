/**
 * src/rules/plain-copies.mjs — a folder under the repo roots with no `.git` that is a copy of a known repository.
 * The judge's `plainCopy` checks decide: its files are one commit the remote still holds, nothing in it changed
 * since the last restart or for the idle days, and nothing uses it.
 */

import { plainCopies, scanRepos } from "../worktrees-find.mjs";
import { ruleFacts } from "../facts.mjs";

export default {
	...ruleFacts("plain-copies"),
	// repoRoots: folders joined with ":" ("" is the known repositories' parent folders, "none" no search).
	async find(ctx, marks) {
		const scan = await scanRepos(ctx, marks);
		return scan.ok ? plainCopies(scan, { idleDays: marks.idleDays }) : [];
	},
	idle: () => null,
};
