/**
 * src/owners/board.mjs — the reader for a board's runs: each board in the
 * setting `boards` names its records file (`db`, the board's SQLite file with
 * its `runs` table) and the folder of its run worktrees (`worktrees`). A run's
 * worktree is `<worktrees>[/<repo>]/<run id>`, the id with every character
 * outside letters, digits, `.`, `_` and `-` turned into `-`.
 *
 *   no        a run whose state is not over (running, waiting, ...) owns it:
 *             a waiting run is paused, not over
 *   yes       the run that owns it is done, failed or cancelled
 *   not mine  outside every board's worktrees, or no run has that name (a run
 *             whose record vanished is no one's, never over)
 *
 * The file is opened read only, once per look. A board whose file cannot be
 * read throws, which keeps every item.
 */

import { existsSync } from "node:fs";
import { pathKeys } from "../probes.mjs";
import { isInside, platform } from "../platform/index.mjs";

const OVER = new Set(["done", "failed", "cancelled"]);

/** The folder name a board gives the worktree of run `id`. */
export const runFolder = (id) => String(id).replace(/[^\w.-]+/g, "-");

function readRuns(db) {
	// A missing file is not an empty board: it cannot say which runs are live.
	if (!existsSync(db)) throw new Error("no board records file");
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db, { readOnly: true });
	try {
		return d.prepare("SELECT id, state FROM runs").all();
	} finally {
		d.close();
	}
}

export function boardOwner({ boards = [] }) {
	const read = boards.map(({ db, worktrees }) => ({
		roots: pathKeys(worktrees),
		// Keyed as path keys are spelled (lower case on a Mac).
		over: new Map(readRuns(db).map((r) => [platform.pathKey(runFolder(r.id)), OVER.has(r.state)])),
	}));
	return (item) => {
		for (const key of pathKeys(item.path)) {
			for (const { roots, over } of read) {
				const root = roots.find((r) => isInside(key, r));
				if (!root) continue;
				// The run's folder is the first or, under a repository folder, the second name below the root.
				const [first, second] = key.slice(root.length + 1).split("/");
				const said = over.get(first) ?? over.get(second);
				if (said === false) return ["no", "its board run is live"];
				if (said === true) return "yes";
			}
		}
		return "not mine";
	};
}
