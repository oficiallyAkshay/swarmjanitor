/**
 * src/status.mjs — the status file the light Mac app reads: `status.json` in the settings folder, written whole after
 * each slow-loop walk. One row per agent (the owner reader that knew the folder: desktop, headless, board, command N;
 * null when none did), session (null when none is known) and kind (the rule that found it), with the folders in each
 * state:
 *
 *   clearable  the judge lets it go now
 *   backstop   no owner is known and it changed lately: it goes once unchanged since the last restart or for the idle days
 *   never      protected, or not safe to touch: no rule clears it
 *   kept       kept for now: its owner is alive or unread, it is in use, it holds unsaved work, its rule is off
 *
 * Each state lists at most `STATUS_LIST_MAX` folders, the first the walk saw, and `counts` gives how many it holds, so
 * the file stays small on a Mac with tens of thousands of folders:
 *
 * `alive` counts the folders kept because their owner (a session) is alive, so a reader can tell the agents that run from
 * the ones that stopped and are not cleared yet.
 *
 * `bytes` sums the sizes the walk measured for the folders of each state, and `sized` counts the folders that had one
 * (a size is only what the walk already listed; the rest are counted, never sized).
 *
 * `why` maps each listed path to the judge's reason for its verdict (added field; a row without it is still read).
 *
 * `{ "at": <ISO time>, "rows": [{ "agent", "session", "kind", "counts": { "clearable": n, ... }, "alive", "bytes", "sized", "clearable": [paths],
 * "backstop", "never", "kept", "why": { path: reason } }] }`
 */

import { renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BACKSTOP_KEEP } from "./judge.mjs";

export const STATES = ["clearable", "backstop", "never", "kept"];

/** The most folders one state of one row lists; its count holds them all. */
export const STATUS_LIST_MAX = 20;

/** The file the Mac app reads. */
export const statusFile = (dir) => join(dir, "status.json");

/** The most characters of one recorded reason. */
export const WHY_MAX = 240;

/** The judge's own reason for a verdict: a keep or a remove that says why; none when it gives only a flag. */
export function reasonOf(verdict) {
	const r = typeof verdict.keep === "string" ? verdict.keep : typeof verdict.remove === "string" ? verdict.remove : null;
	return r && r.length > WHY_MAX ? `${r.slice(0, WHY_MAX - 1)}…` : r;
}

/** The state of one judge verdict. Questions 5 (protected) and 6 (safe to touch) are never cleared. */
export function stateOf(verdict) {
	if (verdict.keep === undefined || verdict.keep === null) return "clearable";
	if (verdict.question === 7 && verdict.keep === BACKSTOP_KEEP) return "backstop";
	if (verdict.question === 5 || verdict.question === 6) return "never";
	return "kept";
}

const zeros = () => Object.fromEntries(STATES.map((s) => [s, 0]));

/** Collects each slow-loop candidate's verdict (slowPass `onSeen`); `rows()` gives them grouped, sorted for a stable file. */
export function statusRows() {
	const byKey = new Map();
	return {
		seen(item, verdict) {
			if (!item.rule) return; // the canary's planted folders are no one's
			const agent = verdict.agent ?? null;
			const session = verdict.session ?? item.id ?? null;
			const key = JSON.stringify([agent, session, item.rule]);
			let row = byKey.get(key);
			if (!row) byKey.set(key, (row = { agent, session, kind: item.rule, counts: zeros(), alive: 0, bytes: zeros(), sized: zeros(), ...Object.fromEntries(STATES.map((s) => [s, []])), why: {} }));
			const state = stateOf(verdict);
			if (state === "kept" && verdict.question === 2) row.alive++;
				// The size the walk already measured (a scratch walk lists it); none is guessed and none starts a walk.
				if (Number.isFinite(verdict.bytes)) {
					row.bytes[state] += verdict.bytes;
					row.sized[state]++;
				}
			if (row.counts[state]++ < STATUS_LIST_MAX) {
				row[state].push(item.path);
				const why = reasonOf(verdict);
				if (why) row.why[item.path] = why;
			}
		},
		rows: () => [...byKey.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, row]) => row),
	};
}

/** Writes the status whole: the app never reads half a file. */
export function writeStatus(dir, rows, now = new Date()) {
	const file = statusFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify({ at: now.toISOString(), rows })}\n`);
	renameSync(tmp, file);
}
