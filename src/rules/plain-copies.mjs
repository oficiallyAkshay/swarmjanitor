/**
 * src/rules/plain-copies.mjs — a folder under the repo roots with no `.git` that is a copy of a known repository.
 * The judge's `plainCopy` checks decide: its files are one commit the remote still holds, nothing in it changed
 * since the last restart or for the idle days, and nothing uses it.
 */

import { plainCopies, scanRepos } from "../worktrees-find.mjs";

export default {
	name: "plain-copies",
	about: "a folder with no .git under the repo roots that holds the files of a known repository",
	subject: "folder",
	owner: "session",
	judge: "plainCopy",
	rebuildable: false,
	act: "remove",
	on: true,
	// repoRoots: folders joined with ":" ("" is the known repositories' parent folders, "none" no search).
	marks: { idleDays: 7, repoRoots: "" },
	async find(ctx, marks) {
		const scan = await scanRepos(ctx, marks);
		return scan.ok ? plainCopies(scan, { idleDays: marks.idleDays }) : [];
	},
	idle: () => null,
};
