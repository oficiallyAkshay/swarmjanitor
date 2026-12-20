/**
 * src/cache.mjs — what one run may reuse from the last: `cache.json` in the
 * settings folder (~/.swarmjanitor). It holds only paths, ids, flags and keep reasons, never
 * anything a session said, only offsets into transcripts and names found there. A missing or broken file is an empty cache, and a
 * failed write costs only the time to look again.
 */

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const FORMAT = 3;
// Sessions that are gone are remembered up to this many, newest last.
const REMEMBERED = 5000;
export const VERDICT_MAX_AGE_MS = 24 * 60 * 60 * 1000;

const empty = () => ({ format: FORMAT, records: {}, seen: {}, short: {}, mentions: {}, verdicts: {} });
const newest = (o) => Object.fromEntries(Object.entries(o).slice(-REMEMBERED));

export function openCache(dir) {
	const file = join(dir, "cache.json");
	let data = empty();
	let text = "";
	try {
		text = readFileSync(file, "utf8");
		const parsed = JSON.parse(text);
		if (parsed?.format === FORMAT) data = { ...data, ...parsed };
	} catch {
		// no cache yet, or not one of ours
	}
	const hits = {};
	return {
		data,
		// Reuses counted by part (verdicts, records, transcripts, mentions), for the run's history line.
		hits,
		hit(part) {
			hits[part] = (hits[part] ?? 0) + 1;
		},
		save(now = Date.now()) {
			data.seen = newest(data.seen);
			// Offsets of files that are gone are not kept.
			for (const k of ["short", "mentions"]) data[k] = Object.fromEntries(Object.entries(data[k]).filter(([f]) => existsSync(f)));
			data.verdicts = Object.fromEntries(Object.entries(data.verdicts).filter(([, v]) => now - v.at < VERDICT_MAX_AGE_MS));
			const next = JSON.stringify(data);
			if (next === text) return;
			try {
				mkdirSync(dir, { recursive: true });
				const tmp = `${file}.tmp-${process.pid}`;
				writeFileSync(tmp, next, { mode: 0o600 });
				renameSync(tmp, file);
				text = next;
			} catch {
				// the next run looks again
			}
		},
	};
}
