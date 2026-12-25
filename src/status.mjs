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
 * `{ "at": <ISO time>, "rows": [{ "agent", "session", "kind", "counts": { "clearable": n, ... }, "alive", "bytes", "sized", "clearable": [paths],
 * "backstop", "never", "kept" }] }`
 */

import { lstatSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { UNKNOWN, makerOf } from "./makers.mjs";
import { BACKSTOP_KEEP } from "./judge.mjs";

export const STATES = ["clearable", "backstop", "never", "kept"];

/** The most folders one state of one row lists; its count holds them all. */
export const STATUS_LIST_MAX = 20;

/** The file the Mac app reads. */
export const statusFile = (dir) => join(dir, "status.json");

/** The state of one judge verdict. Questions 5 (protected) and 6 (safe to touch) are never cleared. */
export function stateOf(verdict) {
	if (verdict.keep === undefined || verdict.keep === null) return "clearable";
	if (verdict.question === 7 && verdict.keep === BACKSTOP_KEEP) return "backstop";
	if (verdict.question === 5 || verdict.question === 6) return "never";
	return "kept";
}

const zeros = () => Object.fromEntries(STATES.map((s) => [s, 0]));

/** The rules whose folder name is the worktree or session folder itself: with no session read, the name stands for it. */
const NAMED_BY_FOLDER = new Set(["worktree", "scratch"]);

/** The file that keeps one entry per folder across walks, beside `status.json`. */
export const foldersFile = (dir) => join(dir, "status-folders.json");

/**
 * The last status per folder, kept across walks: `path -> { rule, agent, session, state, bytes, alive }`. A walk that saw
 * only some folders (a memory spell, a stop, a hand-over) merges what it saw into this, so the status is never older
 * than the last walk that reached each folder. Read from `status-folders.json`; an unreadable file is an empty store.
 */
export function loadStore(dir) {
	const store = new Map();
	try {
		const file = JSON.parse(readFileSync(foldersFile(dir), "utf8"));
		for (const [path, e] of Object.entries(file?.folders ?? {})) {
			if (Array.isArray(e) && STATES.includes(e[3])) store.set(path, { rule: e[0], agent: e[1], session: e[2], state: e[3], bytes: Number.isFinite(e[4]) ? e[4] : null, alive: Boolean(e[5]) });
		}
	} catch {}
	return store;
}

/** Writes the store whole, like the status. */
export function saveStore(dir, store) {
	const file = foldersFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	const folders = {};
	for (const [path, e] of store) folders[path] = [e.rule, e.agent, e.session, e.state, e.bytes, e.alive ? 1 : 0];
	writeFileSync(tmp, JSON.stringify({ folders }));
	renameSync(tmp, file);
}

/** Records the sizes the engine measured elsewhere (the report's listing of the biggest folders) on the folders it knows. */
export function sizeStore(store, sizes) {
	for (const [path, bytes] of sizes) {
		const e = store.get(path);
		if (e && Number.isFinite(bytes) && bytes > 0) e.bytes = bytes;
	}
}

const gone = (path) => {
	try {
		lstatSync(path);
		return false;
	} catch {
		return true;
	}
};

/**
 * Collects each slow-loop candidate's verdict (slowPass `onSeen`); `rows()` gives them grouped, sorted for a stable file.
 * With a `store`, what the walk sees is merged into it by path, and `rows({ full })` drops the folders that are gone
 * (every unseen one after a `full` walk) and groups the whole store.
 */
export function statusRows({ store = new Map() } = {}) {
	const visited = new Set();
	return {
		seen(item, verdict) {
			if (!item.rule) return; // the canary's planted folders are no one's
			const was = store.get(item.path);
			// What names the owner: the owner reader and session of the verdict, else the folder's session id, else what an
			// earlier walk knew, else the app a known path or rule shows, else the worktree's own folder name.
			const maker = makerOf({ path: item.path, rule: item.rule, agent: verdict.agent, session: verdict.session ?? item.id }, { source: () => UNKNOWN });
			const agent = verdict.agent ?? was?.agent ?? (maker.agent !== UNKNOWN ? maker.agent : null);
			const session = verdict.session ?? item.id ?? was?.session ?? (NAMED_BY_FOLDER.has(item.rule) ? basename(item.path) : null);
			const state = stateOf(verdict);
			// The size the engine already measured (a scratch walk lists it); none is guessed and none starts a walk.
			const bytes = Number.isFinite(verdict.bytes) ? verdict.bytes : (was?.bytes ?? null);
			visited.add(item.path);
			store.set(item.path, { rule: item.rule, agent, session, state, bytes, alive: state === "kept" && verdict.question === 2 });
		},
		rows({ full = false } = {}) {
			for (const [path] of store) if (!visited.has(path) && (full || gone(path))) store.delete(path);
			const byKey = new Map();
			for (const [path, e] of store) {
				const key = JSON.stringify([e.agent, e.session, e.rule]);
				let row = byKey.get(key);
				if (!row) byKey.set(key, (row = { agent: e.agent, session: e.session, kind: e.rule, counts: zeros(), alive: 0, bytes: zeros(), sized: zeros(), ...Object.fromEntries(STATES.map((s) => [s, []])) }));
				if (e.alive) row.alive++;
				if (e.bytes !== null) {
					row.bytes[e.state] += e.bytes;
					row.sized[e.state]++;
				}
				if (row.counts[e.state]++ < STATUS_LIST_MAX) row[e.state].push(path);
			}
			return [...byKey.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, row]) => row);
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
