/**
 * src/rules/finished-board-runs.mjs — a folder a board keeps for one of its runs (the board's run worktrees, set in
 * `boards` of settings.json) once that run is done, failed or cancelled. The board's records sort the folders: a run
 * that is live keeps its folder, a run that is over lets it go, and a folder no run names stays until the backstop.
 * The judge's session questions decide the rest: nothing uses it, and no git work in it is saved only there. A linked
 * git worktree is the `worktrees` rule's, never this one's. Folders sit right inside the board's folder, or one level
 * down inside a repository folder.
 */

import { lstatSync, readdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { boardOwner } from "../owners/board.mjs";

const isDir = (p) => {
	try {
		const st = lstatSync(p);
		return st.isDirectory() && !st.isSymbolicLink();
	} catch {
		return false;
	}
};

const isLinkedWorktree = (p) => {
	try {
		return lstatSync(join(p, ".git")).isFile();
	} catch {
		return false;
	}
};

const names = (dir) => {
	try {
		return readdirSync(dir);
	} catch {
		return [];
	}
};

/** The run folders under each board's worktrees folder, each named by a run or not: `{ path, run }`. */
export function boardFolders(boards, ask) {
	const found = [];
	for (const { worktrees } of boards) {
		let root;
		try {
			root = realpathSync(worktrees);
		} catch {
			continue;
		}
		for (const first of names(root)) {
			const path = join(root, first);
			if (!isDir(path)) continue;
			// A folder a run names is a run folder; one no run names may be a repository folder that holds them.
			const level = ask({ path }) === "not mine" ? names(path).map((n) => join(path, n)) : [path];
			for (const p of level) if (isDir(p) && !isLinkedWorktree(p)) found.push({ path: p });
		}
	}
	return found;
}

export default {
	name: "finished-board-runs",
	about: "a board run's folder whose run is over, that nothing uses and no unsaved git work sits in",
	subject: "folder",
	owner: "session",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find(ctx) {
		const boards = ctx.boards ?? [];
		if (!boards.length) return [];
		try {
			// A board whose records cannot be read says nothing about which runs are live: it finds nothing.
			const owner = boardOwner({ boards });
			return boardFolders(boards, (item) => [owner(item)].flat()[0]);
		} catch {
			return [];
		}
	},
	idle: () => null,
};
