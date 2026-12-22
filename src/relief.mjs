/**
 * src/relief.mjs — what each run does with the items the judge let go, in order:
 *
 *   1. every piece of waste (its owner is over, or it cannot be rebuilt), largest first, hot or cool, with no cap;
 *   2. then, only under pressure, the things kept for being rebuildable, largest first, until the pressure is back
 *      under its cool mark; the mark counts only after 1 minute back under (coolMark);
 *   3. work paused or slowed under pressure is resumed when cool; the list is kept in `paused.json`, so a start after a
 *      crash resumes what the last engine left paused or slowed.
 *
 * Anything that comes back within 10 minutes of being ended (a process with the same command started after the end,
 * a removed folder that is there again) is respawning: from then on it is only named, never acted on again.
 */

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { errorClass } from "./metrics.mjs";

export const RELIEF = { coolHoldMs: 60_000, respawnMs: 10 * 60_000 };

/**
 * The cool mark: `update(hot)` with each reading; `pressed()` is true while hot and until the reading has stayed
 * under for `coolHoldMs`.
 */
export function coolMark({ now = Date.now, holdMs = RELIEF.coolHoldMs } = {}) {
	let hot = false;
	let underSince = null;
	return {
		update(h) {
			if (h) [hot, underSince] = [true, null];
			else if (hot) [hot, underSince] = [false, now()];
		},
		pressed: () => hot || (underSince !== null && now() - underSince < holdMs),
	};
}

const isFolder = (item) => typeof item.path === "string";
const keyOf = (item) => (isFolder(item) ? item.path : item.command);
const sizeOf = (item) => (isFolder(item) ? (item.verdict?.bytes ?? 0) : (item.rssKb ?? 0) * 1024);
const isWaste = (item) => (isFolder(item) ? item.verdict?.waste : item.waste) !== false;
const actOf = (item) => (isFolder(item) ? (item.verdict?.act ?? "remove") : item.act);
const bySize = (a, b) => sizeOf(b) - sizeOf(a);

function readList(file) {
	try {
		const list = JSON.parse(readFileSync(file, "utf8"));
		return Array.isArray(list) ? list : [];
	} catch {
		return [];
	}
}

function writeList(file, list) {
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, JSON.stringify(list));
	renameSync(tmp, file);
}

/**
 * `act(item)` runs one act (`item.act`: remove, end, pause, slow or resume, a resume's `was` the pauses and slows
 * it undoes) and gives its result (`removed`, `ended`, `paused`, `slowed`, `lowered`, `resumed`); a result without them did
 * nothing. `dir` keeps the paused list and the respawning names.
 */
export function createRelief({ act, now = Date.now, dir = null, marks = RELIEF, log = () => {} }) {
	const files = dir && { paused: join(dir, "paused.json"), respawning: join(dir, "respawning.json") };
	if (dir) mkdirSync(dir, { recursive: true });
	// A list written before slows were kept holds pauses only.
	let paused = (files ? readList(files.paused) : []).map((p) => ({ ...p, was: Array.isArray(p.was) ? p.was : ["pause"] }));
	const respawning = new Set(files ? readList(files.respawning) : []);
	/** key -> { at, folder } of what was ended or removed in the last `respawnMs`. */
	const ended = new Map();

	const save = () => {
		if (!files) return;
		writeList(files.paused, paused);
		writeList(files.respawning, [...respawning]);
	};
	const cameBack = (key) => {
		ended.delete(key);
		respawning.add(key);
		log({ relief: "respawning", name: key });
		save();
	};

	const one = async (item) => {
		const what = actOf(item);
		let r;
		try {
			r = (await act({ ...item, act: what })) ?? {};
		} catch (e) {
			log({ relief: what, name: keyOf(item), error: String(e?.message ?? e), class: errorClass("relief", e) });
			return false;
		}
		// A slow at sight (`stays`) lasts until the process exits: it is not kept for the resume.
		if (r.paused || (r.slowed && !item.stays)) {
			const how = r.paused ? "pause" : "slow";
			const held = paused.find((p) => p.pid === item.pid && p.startKey === item.startKey);
			if (!held) paused.push({ pid: item.pid, startKey: item.startKey, command: item.command, was: [how] });
			else if (!held.was.includes(how)) held.was.push(how);
			save();
		}
		if (r.removed || r.ended) ended.set(keyOf(item), { at: now(), folder: isFolder(item) });
		return Boolean(r.removed || r.ended || r.paused || r.slowed || r.lowered);
	};

	return {
		/** Marks as respawning what came back within `respawnMs` of its end: `processes` the fresh process list. */
		observe({ processes = [] } = {}) {
			const t = now();
			for (const [key, e] of ended) {
				if (t - e.at > marks.respawnMs) ended.delete(key);
				else if (e.folder ? existsSync(key) : (processes ?? []).some((p) => p.command === key && (p.started ?? 0) >= e.at)) cameBack(key);
			}
		},

		/**
		 * One run over `goes`: all waste, then rebuildables while `pressed()`. Gives `{ acted, named, left }`: how many
		 * acts did something, what was only named for respawning, and the rebuildables left once cool.
		 */
		async run(goes, { pressed = () => false } = {}) {
			const named = [];
			const waste = [];
			const rebuildable = [];
			for (const item of goes) {
				if (respawning.has(keyOf(item))) named.push(keyOf(item));
				else (isWaste(item) || actOf(item) === "pause" ? waste : rebuildable).push(item);
			}
			let acted = 0;
			for (const item of waste.sort(bySize)) if (await one(item)) acted++;
			const left = [];
			for (const item of rebuildable.sort(bySize)) {
				if (left.length || !pressed()) left.push(keyOf(item));
				else if (await one(item)) acted++;
			}
			return { acted, named, left };
		},

		/** Resumes every paused or slowed process once `pressed()` is false. */
		async resume(pressed = () => false) {
			if (!paused.length || pressed()) return;
			for (const p of [...paused]) {
				await one({ ...p, act: "resume", waste: true });
				paused = paused.filter((q) => q !== p);
				save();
			}
		},
	};
}
