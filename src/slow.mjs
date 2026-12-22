/**
 * src/slow.mjs — one walk of the slow loop. The finders (one per rule) name the candidates; a candidate whose kept
 * verdict is cached and whose print (what changes when the item changes) still matches is kept at once; only the
 * rest are asked for open files, in one pass, and that pass runs only when any are left. A keep found by a
 * candidate's own check is cached with its print; being open is never cached, since it ends without the item changing.
 * The walk gives the event loop back every 50 ms, so the fast loop's tick still runs during a walk of thousands of items,
 * and it holds one item at a time: a walk of 70,000 items stays under the engine's memory mark. A whole walk leaves in the
 * cache only the kept verdicts of the candidates it saw, so the cache never outgrows one walk's keeps.
 */

import { realpathSync } from "node:fs";
import { setImmediate as nextTurn } from "node:timers/promises";
import { openFilePaths } from "./probes.mjs";
import { holdsAny } from "./platform/index.mjs";

const HELD = "a process has a file open inside";
const OPEN_UNKNOWN = "the open-file list could not be read";

// The longest stretch the walk runs without giving the event loop back.
const SLICE_MS = 50;

/** A function that waits for the next event-loop turn once SLICE_MS has gone since the last one. */
function slicer() {
	let since = Date.now();
	return async () => {
		if (Date.now() - since < SLICE_MS) return;
		await nextTurn();
		since = Date.now();
	};
}

function heldOpen(open, path) {
	let real = path;
	try {
		real = realpathSync(path);
	} catch {}
	return holdsAny(open, path) || holdsAny(open, real);
}

/**
 * A keep that says only that something could not be read (session records, open files, the process list) is not about the
 * item: it holds no longer than the fault, so it is never cached. Cached, it would outlive the fault, and on a Mac with tens of
 * thousands of such items it fills the cache past the engine's memory mark.
 */
export const transientKeep = (keep) => /unreadable|could not be (read|checked)|cannot be read|is unknown/.test(keep);

/**
 * `finders`: async functions, each giving items `{ path, print(), check() }` (an array or any iterable, read one item
 * at a time): `print()` a string that changes when the item changes (null when it cannot be read: never cached),
 * `check()` the rule's own keep reason or null, or the judge's whole verdict (`{ keep?, question?, agent?, session? }`).
 * Each item is judged as it comes and then let go, so a walk holds one item at a time, never the whole list; the open
 * files are read once, at the first item the cache does not keep. Gives the items that may go, and counts for the log.
 * `onSeen(item, verdict)` gets every candidate's verdict, cached ones and open ones included (`{}` when it may go).
 * `stopped()` true ends the walk at the next item, with `stopped: true` and no item that may go; a cut walk drops no
 * cached verdict, a whole one keeps only those of the candidates it saw.
 */
export async function slowPass({ finders, cache, openFiles = openFilePaths, now = Date.now(), onSeen = () => {}, stopped = () => false }) {
	const verdicts = cache.data.verdicts;
	// The kept verdicts of this walk's candidates: at the end of a whole walk they are the cache.
	const fresh = {};
	const goes = [];
	const counts = { candidates: 0, cached: 0, checked: 0 };
	let open;
	const yieldTurn = slicer();
	for (const find of finders) {
		for (const item of await find()) {
			await yieldTurn();
			if (stopped()) return { goes: [], ...counts, stopped: true };
			counts.candidates++;
			const print = item.print();
			const hit = verdicts[item.path];
			// A transient keep an older engine cached is asked again (and so dropped), never reused.
			if (print !== null && hit?.print === print && !transientKeep(hit.keep)) {
				cache.hit?.("verdicts");
				counts.cached++;
				fresh[item.path] = hit;
				const { print: _, at, ...verdict } = hit;
				onSeen(item, verdict);
				continue;
			}
			counts.checked++;
			if (open === undefined) open = await openFiles();
			// The open-file list could not be read: everything is treated as in use.
			// The open-file list names real paths: a candidate reached through a link (/var is /private/var) is checked by both.
			if (open === null || heldOpen(open, item.path)) {
				onSeen(item, { keep: open === null ? OPEN_UNKNOWN : HELD, question: 3 });
				continue;
			}
			const said = await item.check();
			const { error, ...verdict } = typeof said === "string" ? { keep: said } : (said ?? {});
			const keep = verdict.keep ?? null;
			delete verdicts[item.path];
			if (keep && !error && !transientKeep(keep) && print !== null && item.print() === print) verdicts[item.path] = fresh[item.path] = { print, ...verdict, at: now };
			onSeen(item, verdict);
			if (!keep) goes.push(item);
		}
	}
	cache.data.verdicts = fresh;
	return { goes, ...counts };
}
