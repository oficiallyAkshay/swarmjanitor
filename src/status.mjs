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

import { closeSync, lstatSync, openSync, readSync, renameSync, writeFileSync, writeSync } from "node:fs";
import { basename, join } from "node:path";
import { UNKNOWN, makerOf } from "./makers.mjs";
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
	// A parsed string is a copy each time: the few distinct rules, agents and reasons are shared, so 90,000 folders hold each once.
	const shared = new Map();
	const one = (v) => {
		if (typeof v !== "string") return v ?? null;
		let t = shared.get(v);
		if (t === undefined) shared.set(v, (t = v));
		return t;
	};
	let fd;
	try {
		fd = openSync(foldersFile(dir), "r");
		const buf = Buffer.alloc(65536);
		let rest = "";
		const take = (line) => {
			if (!line) return;
			try {
				const e = JSON.parse(line);
				if (Array.isArray(e) && typeof e[0] === "string" && STATES.includes(e[4])) store.set(e[0], { rule: one(e[1]), agent: one(e[2]), session: one(e[3]), state: one(e[4]), bytes: Number.isFinite(e[5]) ? e[5] : null, alive: Boolean(e[6]), why: one(e[7]) });
			} catch {}
		};
		// Read in small blocks, never the whole file as one string: a big file would cost memory the engine never gives back.
		for (let n; (n = readSync(fd, buf, 0, buf.length, null)) > 0; ) {
			rest += buf.toString("utf8", 0, n);
			const lines = rest.split("\n");
			rest = lines.pop();
			for (const line of lines) take(line);
		}
		take(rest);
	} catch {}
	if (fd !== undefined) closeSync(fd);
	return store;
}

/** Writes the store whole, like the status: one line per folder, in small batches, so no big string or object is held. */
export function saveStore(dir, store) {
	const file = foldersFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	const fd = openSync(tmp, "w");
	try {
		let batch = "";
		for (const [path, e] of store) {
			batch += `${JSON.stringify([path, e.rule, e.agent, e.session, e.state, e.bytes, e.alive ? 1 : 0, e.why ?? null])}\n`;
			if (batch.length > 65536) {
				writeSync(fd, batch);
				batch = "";
			}
		}
		if (batch) writeSync(fd, batch);
	} finally {
		closeSync(fd);
	}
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
 * (every unseen one after a `full` walk) and groups the whole store. A folder left alone (any state but clearable) takes
 * its size from the store when a walk or the report listed one, else from `sizes` (a Map of path to bytes the sizing job
 * measured over earlier passes, src/sizer.mjs). A folder inside another left-alone folder is counted once, in the outer
 * one. `unsized()` lists the outer left-alone folders with no size yet.
 */
export function statusRows({ store = new Map(), sizes = new Map() } = {}) {
	const visited = new Set();
	const isLeft = (path) => store.get(path)?.state !== undefined && store.get(path).state !== "clearable";
	const left = () => {
		const out = [];
		for (const [path, e] of store) if (e.state !== "clearable") out.push([path, e]);
		return out;
	};
	const sizeOf = (path, e) => (Number.isFinite(e.bytes) ? e.bytes : sizes.get(path));
	/** The left-alone folders that are not inside another one: each is tested by its parents, so no sort of every path is needed. */
	const outer = () => {
		const inside = (path) => {
			for (let i = path.lastIndexOf("/"); i > 0; i = path.lastIndexOf("/", i - 1)) if (isLeft(path.slice(0, i))) return true;
			return false;
		};
		return left().filter(([path]) => !inside(path));
	};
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
			store.set(item.path, { rule: item.rule, agent, session, state, bytes, alive: state === "kept" && verdict.question === 2, why: reasonOf(verdict) });
		},
		rows({ full = false } = {}) {
			for (const [path] of store) if (!visited.has(path) && (full || gone(path))) store.delete(path);
			const byKey = new Map();
			// With no size known for any left-alone folder there is nothing to add, so no nesting is worked out.
			let anyBytes = sizes.size > 0;
			for (const e of store.values()) if (Number.isFinite(e.bytes)) anyBytes = true;
			const tops = new Set(anyBytes ? outer().map(([path]) => path) : []);
			const anySize = tops.size > 0;
			for (const [path, e] of store) {
				const key = `${e.agent}\0${e.session}\0${e.rule}`;
				let row = byKey.get(key);
				if (!row) byKey.set(key, (row = { agent: e.agent, session: e.session, kind: e.rule, counts: zeros(), alive: 0, bytes: zeros(), sized: zeros(), ...Object.fromEntries(STATES.map((s) => [s, []])), reasons: [], why: Object.fromEntries(STATES.map((s) => [s, []])) }));
				if (e.alive) row.alive++;
				// A clearable folder counts only a size already measured; a folder left alone takes the store's, else the sizing job's,
				// and one inside another left-alone folder is sized with no bytes of its own (its outer folder holds them).
				const n = e.state === "clearable" ? (Number.isFinite(e.bytes) ? e.bytes : undefined) : !anySize ? undefined : tops.has(path) ? sizeOf(path, e) : 0;
				if (n !== undefined) {
					row.bytes[e.state] += n;
					row.sized[e.state]++;
				}
				if (row.counts[e.state]++ < STATUS_LIST_MAX) {
					row[e.state].push(path);
					let at = e.why ? row.reasons.indexOf(e.why) : -1;
					if (e.why && at < 0) at = row.reasons.push(e.why) - 1;
					row.why[e.state].push(e.why ? at : null);
				}
			}
			return [...byKey.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, row]) => row);
		},
		leftPaths: () => left().map(([path]) => path),
		unsized: () => outer().filter(([path, e]) => sizeOf(path, e) === undefined).map(([path]) => path),
	};
}

/** Writes the status whole: the app never reads half a file. */
export function writeStatus(dir, rows, now = new Date()) {
	const file = statusFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify({ at: now.toISOString(), rows })}\n`);
	renameSync(tmp, file);
}
