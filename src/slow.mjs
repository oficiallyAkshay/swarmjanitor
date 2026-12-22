/**
 * src/slow.mjs — one walk of the slow loop. The finders (one per rule) name the candidates; a candidate whose kept
 * verdict is cached and whose print (what changes when the item changes) still matches is kept at once; only the
 * rest are asked for open files, in one pass, and that pass runs only when any are left. A keep found by a
 * candidate's own check is cached with its print; being open is never cached, since it ends without the item changing.
 * The walk gives the event loop back every 50 ms, so the fast loop's tick still runs during a walk of thousands of items.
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
 * `finders`: async functions, each giving items `{ path, print(), check() }`: `print()` a string that changes when
 * the item changes (null when it cannot be read: never cached), `check()` the rule's own keep reason or null, or the
 * judge's whole verdict (`{ keep?, question?, agent?, session? }`). Gives the items that may go, and counts for the
 * log. `onSeen(item, verdict)` gets every candidate's verdict, cached ones and open ones included (`{}` when it may go).
 */
export async function slowPass({ finders, cache, openFiles = openFilePaths, now = Date.now(), onSeen = () => {} }) {
	const verdicts = cache.data.verdicts;
	const fresh = [];
	let candidates = 0;
	let cached = 0;
	const yieldTurn = slicer();
	for (const find of finders) {
		for (const item of await find()) {
			await yieldTurn();
			candidates++;
			const print = item.print();
			const hit = verdicts[item.path];
			if (print !== null && hit?.print === print) {
				cache.hit?.("verdicts");
				cached++;
				const { print: _, at, ...verdict } = hit;
				onSeen(item, verdict);
			} else fresh.push({ item, print });
		}
	}
	const counts = { candidates, cached, checked: fresh.length };
	if (!fresh.length) return { goes: [], ...counts };
	const open = await openFiles();
	const goes = [];
	for (const { item, print } of fresh) {
		await yieldTurn();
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
		if (keep && print !== null && item.print() === print) verdicts[item.path] = { print, ...verdict, at: now };
		onSeen(item, verdict);
		if (!keep) goes.push(item);
	}
	return { goes, ...counts };
}
