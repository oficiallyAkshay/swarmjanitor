/**
 * src/cache.mjs — what one run may reuse from the last: `cache.json` in the
 * settings folder (~/.swarmjanitor). It holds only paths, ids, flags and keep reasons, never
 * anything a session said, only offsets into transcripts and names found there. A missing or broken file is an empty cache, and a
 * failed write costs only the time to look again. The engine also keeps here when the last walk (`walkedAt`) and the
 * last canary plant (`canaryAt`) began, so a restart does not run them again early, and the backstop roots a walk
 * reads (`roots`), so a restart does not wait to find them again, and the code the canary last tested (`testedOn`). A verdict is a kept verdict, or the number of a look
 * keep in `keeps` (src/slow.mjs), so tens of thousands of them stay small.
 */

import { closeSync, existsSync, mkdirSync, openSync, readFileSync, renameSync, writeSync } from "node:fs";
import { join } from "node:path";

const FORMAT = 3;
// Sessions that are gone are remembered up to this many, newest last.
const REMEMBERED = 5000;

// Verdicts written in one piece of the file: a cache of 70,000 verdicts is never one string in memory.
const CHUNK = 1000;

const empty = () => ({ format: FORMAT, records: {}, seen: {}, short: {}, mentions: {}, verdicts: {} });
const newest = (o) => Object.fromEntries(Object.entries(o).slice(-REMEMBERED));

export function openCache(dir) {
	const file = join(dir, "cache.json");
	let data = empty();
	try {
		const parsed = JSON.parse(readFileSync(file, "utf8"));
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
		save() {
			data.seen = newest(data.seen);
			// Offsets of files that are gone are not kept.
			for (const k of ["short", "mentions"]) data[k] = Object.fromEntries(Object.entries(data[k]).filter(([f]) => existsSync(f)));
			// A kept verdict holds until its item changes (its print, checked on use). One of an item that is gone goes at the
			// next whole walk, which keeps only the verdicts of the candidates it saw: no path is looked up here.
			const tmp = `${file}.tmp-${process.pid}`;
			try {
				mkdirSync(dir, { recursive: true });
				const fd = openSync(tmp, "w", 0o600);
				try {
					const { verdicts, ...rest } = data;
					writeSync(fd, `${JSON.stringify(rest).slice(0, -1)},"verdicts":{`);
					let part = [];
					const flush = (last) => {
						if (part.length) writeSync(fd, part.join(","));
						part = [];
						if (!last) writeSync(fd, ",");
					};
					for (const p in verdicts) {
						if (part.length === CHUNK) flush(false);
						part.push(`${JSON.stringify(p)}:${JSON.stringify(verdicts[p])}`);
					}
					flush(true);
					writeSync(fd, "}}");
				} finally {
					closeSync(fd);
				}
				renameSync(tmp, file);
			} catch {
				// the next run looks again
			}
		},
	};
}
