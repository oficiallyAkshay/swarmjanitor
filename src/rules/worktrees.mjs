/**
 * src/rules/worktrees.mjs — a linked git worktree (never the main checkout) of a repository the desktop app's
 * registry names or that sits under the repo roots. The judge's `worktree` checks decide: its session is over, or
 * no session owns it and nothing in it changed since the last restart or for the idle days; git does not lock it;
 * it is clean; nothing uses it; and the repository keeps its commits. Its branch is never touched.
 */

import { scanRepos, linkedCopies } from "../worktrees-find.mjs";

export default {
	name: "worktrees",
	about: "a linked git worktree of a known repository, whose session is over or that nothing owns and nothing touched",
	subject: "folder",
	owner: "session",
	judge: "worktree",
	rebuildable: false,
	act: "remove",
	on: true,
	// repoRoots: folders joined with ":" ("" is the known repositories' parent folders, "none" no search).
	marks: { idleDays: 7, worktreesAnywhere: true, repoRoots: "" },
	async find(ctx, marks) {
		const scan = await scanRepos(ctx, marks);
		return scan.ok ? linkedCopies(scan, { anywhere: marks.worktreesAnywhere, idleDays: marks.idleDays }) : [];
	},
	// The judge kind holds the idle check (restart or idle days, unless the session is proven over).
	idle: () => null,
};
