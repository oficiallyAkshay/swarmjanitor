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
 * `bytes` sums the sizes of the folders of each state, and `sized` counts the folders that had one. A folder left alone
 * is sized by the walk or, at low priority over later passes, by the sizing job; one inside another left-alone folder
 * is counted once, in the outer one, and counts as sized, so `sized` equals `counts` once the job has caught up.
 *
 * `why` gives, for each state, the index in `reasons` of each listed path, in the order of that state's list (null for a path with no reason), the judge's distinct reasons for the row's verdicts, so a reason several folders share is written once (added fields; a row without them is still read).
 *
 * `{ "at": <ISO time>, "rows": [{ "agent", "session", "kind", "counts": { "clearable": n, ... }, "alive", "bytes", "sized", "clearable": [paths],
 * "backstop", "never", "kept", "reasons": [text], "why": { state: [index or null] } }] }`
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

/**
 * Collects each slow-loop candidate's verdict (slowPass `onSeen`); `rows()` gives them grouped, sorted for a stable file.
 * A folder left alone (any state but clearable) takes its size from the walk when it listed one, else from `sizes` (a
 * Map of path to bytes the sizing job measured over earlier passes, src/sizer.mjs). A folder inside another left-alone
 * folder is counted once, in the outer one. `unsized()` lists the outer left-alone folders with no size yet.
 */
export function statusRows({ sizes = new Map() } = {}) {
	const byKey = new Map();
	const left = new Map();
	let anyBytes = false;
	const sizeOf = (e) => (Number.isFinite(e.bytes) ? e.bytes : sizes.get(e.path));
	/** The left-alone folders that are not inside another one: each is tested by its parents, so no sort of every path is needed. */
	const outer = () => {
		const inside = (path) => {
			for (let i = path.lastIndexOf("/"); i > 0; i = path.lastIndexOf("/", i - 1)) if (left.has(path.slice(0, i))) return true;
			return false;
		};
		return [...left.values()].filter((e) => !inside(e.path));
	};
	return {
		seen(item, verdict) {
			if (!item.rule) return; // the canary's planted folders are no one's
			const agent = verdict.agent ?? null;
			const session = verdict.session ?? item.id ?? null;
			const key = JSON.stringify([agent, session, item.rule]);
			let row = byKey.get(key);
			if (!row) byKey.set(key, (row = { agent, session, kind: item.rule, counts: zeros(), alive: 0, bytes: zeros(), sized: zeros(), ...Object.fromEntries(STATES.map((s) => [s, []])), reasons: [], why: Object.fromEntries(STATES.map((s) => [s, []])) }));
			const state = stateOf(verdict);
			if (state === "kept" && verdict.question === 2) row.alive++;
			if (state === "clearable") {
				// The size the walk already measured (a scratch walk lists it); none is guessed and none starts a walk.
				if (Number.isFinite(verdict.bytes)) {
					row.bytes[state] += verdict.bytes;
					row.sized[state]++;
				}
			} else {
				left.set(item.path, { path: item.path, row, state, bytes: verdict.bytes });
				if (Number.isFinite(verdict.bytes)) anyBytes = true;
			}
			if (row.counts[state]++ < STATUS_LIST_MAX) {
				row[state].push(item.path);
				const why = reasonOf(verdict);
				let at = why ? row.reasons.indexOf(why) : -1;
				if (why && at < 0) at = row.reasons.push(why) - 1;
				row.why[state].push(why ? at : null);
			}
		},
		leftPaths: () => [...left.keys()],
		unsized: () => outer().filter((e) => sizeOf(e) === undefined).map((e) => e.path),
		rows() {
			const add = new Map([...byKey.values()].map((row) => [row, { bytes: { ...row.bytes }, sized: { ...row.sized } }]));
			// With no size known for any left-alone folder there is nothing to add, so no nesting is worked out.
			const tops = new Set(anyBytes || sizes.size ? outer() : []);
			for (const e of anyBytes || sizes.size ? left.values() : []) {
				const n = tops.has(e) ? sizeOf(e) : 0; // a nested folder is inside its outer one's size: sized, with no bytes of its own
				if (n === undefined) continue;
				const a = add.get(e.row);
				a.bytes[e.state] += n;
				a.sized[e.state]++;
			}
			return [...byKey.entries()].sort(([x], [y]) => (x < y ? -1 : 1)).map(([, row]) => ({ ...row, ...add.get(row) }));
		},
	};
}

/** Writes the status whole: the app never reads half a file. */
export function writeStatus(dir, rows, now = new Date()) {
	const file = statusFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify({ at: now.toISOString(), rows })}\n`);
	renameSync(tmp, file);
}
