/**
 * src/settings.mjs — the user's `settings.json` in the settings folder: the engine's settings that are not a rule's
 * switch or marks (those are rules.json). For now it holds `boards`, a list of `{ "db": <a board's records file>,
 * "worktrees": <its run worktrees folder>, "work": <optional: the folder it keeps a folder per ticket in> }`, absolute paths; the process rules that read board runs get it on
 * each fast-loop pass, and the slow loop's owner readers too (src/owners/board.mjs); `ownerCommands`, a list of
 * commands, each a list of strings with an absolute program path first, that the slow loop asks as owner readers
 * (src/owners/command.mjs); and `autoUpdate` (true or false), which only `swarmjanitor update --auto` reads (src/setup.mjs).
 * It is read again whenever it changes. A board entry that is not two absolute paths, or an owner command that is not
 * such a list, is refused
 * and named in the log; a file that is not JSON is refused and the last good settings hold.
 */

import { readFileSync, statSync } from "node:fs";
import { isAbsolute, join } from "node:path";

/** The user's settings file, in the settings folder. */
export const settingsFile = (dir) => join(dir, "settings.json");

const isBoard = (b) => b !== null && typeof b === "object" && [b.db, b.worktrees].every((p) => typeof p === "string" && isAbsolute(p));

/** The settings in `parsed`, with each refused part and why. */
function readBoards(parsed) {
	const refused = [];
	const list = parsed?.boards;
	if (list === undefined) return { boards: [], refused };
	if (!Array.isArray(list)) return { boards: [], refused: ["boards: not a list"] };
	const boards = [];
	list.forEach((b, i) => {
		if (isBoard(b)) boards.push({ db: b.db, worktrees: b.worktrees, ...(typeof b.work === "string" && isAbsolute(b.work) ? { work: b.work } : {}) });
		else refused.push(`boards[${i}]: not { db, worktrees } as absolute paths`);
	});
	return { boards, refused };
}

const isCommand = (c) => Array.isArray(c) && c.length > 0 && c.every((a) => typeof a === "string") && isAbsolute(c[0]);

/** The owner commands in `parsed`, with each refused one and why. */
function readOwnerCommands(parsed) {
	const list = parsed?.ownerCommands;
	if (list === undefined) return { ownerCommands: [], refused: [] };
	if (!Array.isArray(list)) return { ownerCommands: [], refused: ["ownerCommands: not a list"] };
	const refused = [];
	const ownerCommands = list.filter((c, i) => isCommand(c) || (refused.push(`ownerCommands[${i}]: not a list of strings with an absolute program path first`), false));
	return { ownerCommands, refused };
}

/** The settings of folder `dir`: `current()` gives `{ boards, ownerCommands? }`, read again when the file changes. */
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
				const parsed = JSON.parse(readFileSync(file, "utf8"));
				const { boards, refused } = readBoards(parsed);
				const commands = readOwnerCommands(parsed);
				for (const why of [...refused, ...commands.refused]) log({ settings: "settings.json", refused: why });
				good = commands.ownerCommands.length ? { boards, ownerCommands: commands.ownerCommands } : { boards };
			} catch (e) {
				log({ settings: "settings.json", refused: `not read, the last good settings hold: ${e.message}` });
			}
			return good;
		},
	};
}
