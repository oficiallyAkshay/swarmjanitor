/**
 * src/owners/ — who owns an item. The judge (src/judge.mjs) asks every owner
 * reader "is this item's session over?" and each answers `yes`, `no` or
 * `not mine`, as a string or as `[answer, why]`. An item is
 * `{ path, id?, shortScratch? }`. The readers are the only files that know how
 * a product keeps its records: add one here, or list a command in the setting
 * `ownerCommands`. They read the desktop app's session records (desktop.mjs),
 * headless sessions (headless.mjs), board runs (board.mjs, setting `boards`)
 * and owner commands (command.mjs). Who owns a process is read from the
 * process list alone (process.mjs), apart from this set, so a record reader
 * that fails never blocks memory relief.
 *
 * Each reader carries its name (`desktop`, `headless`, `command 1`, ...), and
 * every answer is counted in `answers` (a run's history line shows them): over,
 * running or paused, not mine, failed. A reader that cannot read its records
 * is named in `answers.unreadable`, and why in `answers.error`.
 */

import { boardOwner } from "./board.mjs";
import { commandOwner } from "./command.mjs";
import { desktopOwner } from "./desktop.mjs";
import { headlessOwner } from "./headless.mjs";

const ANSWER_KEY = { yes: "over", no: "running", "not mine": "notMine" };

/** A fresh count of answers per reader, for one run. */
export const newAnswers = () => ({ readers: {}, unreadable: [] });

/** `ask`, named, with each answer counted in `answers`. */
function counted(name, ask, answers) {
	const row = (answers.readers[name] ??= { over: 0, running: 0, notMine: 0, failed: 0 });
	const named = async (item) => {
		try {
			const said = await ask(item);
			const key = ANSWER_KEY[[said].flat()[0]];
			row[key ?? "failed"] += 1;
			return said;
		} catch (e) {
			row.failed += 1;
			throw e;
		}
	};
	named.reader = name;
	return named;
}

/** Every reader, loaded once for one look, or null when one of them cannot read its records. */
export function loadOwners({ commands = [], boards = [], execImpl, answers = newAnswers(), ...ctx }) {
	// What one look reads once and lets go with its readers: the listing of the transcripts (transcripts.mjs).
	ctx.once = {};
	const makers = [
		["desktop", () => desktopOwner(ctx)],
		["headless", () => headlessOwner(ctx)],
		...(boards.length ? [["board", () => boardOwner({ boards })]] : []),
		...commands.map((c, i) => [`command ${i + 1}`, () => commandOwner(c, { execImpl })])];
	const owners = [];
	for (const [name, make] of makers) {
		try {
			owners.push(counted(name, make(), answers));
		} catch {
			if (!answers.unreadable.includes(name)) answers.unreadable.push(name);
			return null;
		}
	}
	return owners;
}
