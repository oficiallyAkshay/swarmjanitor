/**
 * src/sizer.mjs — sizes the folders the walk left alone and did not measure, a little each pass, at low priority.
 * Sizes are kept in `sizes.json` in the settings folder (path -> bytes) so they last across restarts. Each pass sizes
 * the folders that have none yet, one niced `du -sk` each, one at a time (the many children of one parent, such as the temp folder, come from one niced `du -d 1` of it), and stops at its time budget; a folder gone from the status is forgotten. The sizing never runs while
 * the engine is hot, so it adds no load when the Mac is busy.
 */

import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { platform } from "./platform/index.mjs";

/** The wall time one sizing pass spends, and the quiet time after one (and after the engine starts) before the next begins. */
export const SIZER_MARKS = { budgetMs: 20_000, gapMs: 300_000 };

/** A parent with at least this many unsized children is listed once (du -d 1) instead of one du for each child. */
export const BULK_MIN = 8;

export const sizesFile = (dir) => join(dir, "sizes.json");

/** The kept sizes as a Map; empty when the file is missing or unreadable. */
export function loadSizes(dir) {
	try {
		const o = JSON.parse(readFileSync(sizesFile(dir), "utf8"));
		return new Map(Object.entries(o).filter(([, n]) => Number.isFinite(n)));
	} catch {
		return new Map();
	}
}

function saveSizes(dir, sizes) {
	const file = sizesFile(dir);
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify(Object.fromEntries(sizes))}\n`);
	renameSync(tmp, file);
}

/**
 * One sizing pass: measures some of `unsized` (paths), adds them to `sizes` and saves. `keep(path)` tells which known
 * sizes are still wanted. Gives how many it measured.
 */
export async function sizePass({ dir, sizes, unsized, keep, hot = () => false, now = Date.now, marks = SIZER_MARKS, measure = (p, o) => platform.duBytes(p, { lowPriority: true, ...o }), childSizes = platform.childSizes }) {
	let dropped = false;
	for (const p of [...sizes.keys()]) if (!keep(p)) dropped = sizes.delete(p) || dropped;
	let measured = 0;
	const ac = new AbortController();
	const stop = now() + marks.budgetMs;
	const timer = setTimeout(() => ac.abort(), marks.budgetMs);
	try {
		// The children of a parent that holds many (the temp folder) come from one listing of it, in the path form the
		// status keys them by (du prints each child under the parent as given); the rest are measured one by one.
		const by = new Map();
		for (const p of unsized) by.set(dirname(p), [...(by.get(dirname(p)) ?? []), p]);
		const single = [];
		for (const [parent, list] of [...by].sort((a, b) => b[1].length - a[1].length)) {
			if (list.length < BULK_MIN) {
				single.push(...list);
				continue;
			}
			if (hot() || ac.signal.aborted || now() >= stop) break;
			const want = new Set(list);
			for (const { path, bytes } of await childSizes(parent, { lowPriority: true, signal: ac.signal })) {
				if (want.has(path) && bytes > 0) {
					sizes.set(path, bytes);
					measured++;
				}
			}
		}
		for (const p of single) {
			if (hot() || ac.signal.aborted || now() >= stop) break;
			const n = await measure(p, { signal: ac.signal });
			// 0 is a failed read (a folder is never empty to du): it is asked again next pass.
			if (n > 0) {
				sizes.set(p, n);
				measured++;
			}
		}
	} finally {
		clearTimeout(timer);
	}
	if (measured || dropped) saveSizes(dir, sizes);
	return measured;
}
