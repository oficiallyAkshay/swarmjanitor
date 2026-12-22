/**
 * src/settings.mjs — the user's `settings.json` in the settings folder: the engine's settings that are not a rule's
 * switch or marks (those are rules.json). For now it holds `boards`, a list of `{ "db": <a board's records file>,
 * "worktrees": <its run worktrees folder> }`, both absolute paths; the process rules that read board runs get it on
 * each fast-loop pass, and `autoUpdate` (true or false), which only `swarmjanitor update --auto` reads (src/setup.mjs).
 * It is read again whenever it changes. A board entry that is not two absolute paths is refused
 * and named in the log; a file that is not JSON is refused and the last good settings hold.
 */

import { readFileSync, statSync } from "node:fs";
import { isAbsolute, join } from "node:path";

/** The user's settings file, in the settings folder. */
export const settingsFile = (dir) => join(dir, "settings.json");

const isBoard = (b) => b !== null && typeof b === "object" && [b.db, b.worktrees].every((p) => typeof p === "string" && isAbsolute(p));

/** The settings in `parsed`, with each refused part and why. */
export function readBoards(parsed) {
	const refused = [];
	const list = parsed?.boards;
	if (list === undefined) return { boards: [], refused };
	if (!Array.isArray(list)) return { boards: [], refused: ["boards: not a list"] };
	const boards = [];
	list.forEach((b, i) => {
		if (isBoard(b)) boards.push({ db: b.db, worktrees: b.worktrees });
		else refused.push(`boards[${i}]: not { db, worktrees } as absolute paths`);
	});
	return { boards, refused };
}

/** The settings of folder `dir`: `current()` gives `{ boards }`, read again when the file changes. */
export function createSettings(dir, { log = () => {} } = {}) {
	const file = settingsFile(dir);
	let stamp;
	let good = { boards: [] };
	return {
		file,
		current() {
			let st = null;
			try {
				st = statSync(file);
			} catch {}
			const now = st ? `${st.mtimeMs}:${st.size}:${st.ino}` : "none";
			if (now === stamp) return good;
			stamp = now;
			if (!st) return (good = { boards: [] });
			try {
				const { boards, refused } = readBoards(JSON.parse(readFileSync(file, "utf8")));
				for (const why of refused) log({ settings: "settings.json", refused: why });
				good = { boards };
			} catch (e) {
				log({ settings: "settings.json", refused: `not read, the last good settings hold: ${e.message}` });
			}
			return good;
		},
	};
}
