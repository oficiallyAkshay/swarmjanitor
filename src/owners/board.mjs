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
 * A board may also name `work`, a folder of one folder per ticket (named by the ticket's id, in any case, with or
 * without the dash, and any suffix). The `tickets` table (id, stage) says whether that ticket is closed (stage
 * `done`): a closed ticket's folder is over, an open one's is not, and a folder whose ticket is not in the table is
 * kept and named. A board with no `tickets` table keeps every such folder.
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

/** The ticket id a work folder's name starts with, spelled as the board does ("oss4507-job" is "OSS-4507"), or null. */
export const ticketOfFolder = (name) => {
	const m = /^([a-z]{2,5})-?(\d+)(?![a-z\d])/i.exec(name);
	return m ? `${m[1]}-${m[2]}`.toUpperCase() : null;
};

function readTickets(db) {
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db, { readOnly: true });
	try {
		return new Map(d.prepare("SELECT id, stage FROM tickets").all().map((t) => [String(t.id).toUpperCase(), t.stage]));
	} catch {
		// No tickets table: no ticket can be called closed.
		return new Map();
	} finally {
		d.close();
	}
}

export function boardOwner({ boards = [] }) {
	const works = boards.filter((b) => b.work).map(({ db, work }) => ({ roots: pathKeys(work), tickets: readTickets(db) }));
	const read = boards.map(({ db, worktrees }) => ({
		roots: pathKeys(worktrees),
		// Keyed as path keys are spelled (lower case on a Mac).
		over: new Map(readRuns(db).map((r) => [platform.pathKey(runFolder(r.id)), OVER.has(r.state)])),
	}));
	return (item) => {
		for (const key of pathKeys(item.path)) {
			for (const { roots, tickets } of works) {
				const root = roots.find((r) => isInside(key, r));
				if (!root) continue;
				const name = key.slice(root.length + 1).split("/")[0];
				const id = ticketOfFolder(name);
				const stage = id && tickets.get(id);
				if (stage === "done") return "yes";
				if (stage) return ["no", `its ticket ${id} is open`];
				return ["no", `no known ticket for the folder ${name}`];
			}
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
