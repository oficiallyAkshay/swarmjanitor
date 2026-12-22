/**
 * src/slow.mjs — one walk of the slow loop. The finders (one per rule) name the candidates; a candidate whose kept
 * verdict is cached and whose print (what changes when the item changes) still matches is kept at once; only the
 * rest are asked for open files, in one pass, and that pass runs only when any are left. A keep found by a
 * candidate's own check is cached with its print; being open, a live owner and a recent change are never cached so, since
 * they end without the item changing.
 * The walk gives the event loop back every 50 ms, so the fast loop's tick still runs during a walk of thousands of items,
 * and it holds one item at a time: a walk of 70,000 items stays under the engine's memory mark. A whole walk leaves in the
 * cache only the kept verdicts of the candidates it saw, so the cache never outgrows one walk's keeps.
 * A walk can take a while, so a file opened during it is not in its first open-file list: what may go is asked once more
 * against a second list, read after every item was found, and only then goes. A walk that acts as it goes (`onRule`)
 * hands over what may go every GOING_MAX items, each batch against its own second list, so it never holds a whole
 * rule's finds: 43,000 idle folders in the temp folder are one rule's, and held together they took the engine past its
 * memory mark before one was removed.
 * A keep that says only that the walk's look could not read the owners (no session records, no process list) is the same
 * for every item while that lasts: on a Mac with tens of thousands of folders in its temp folder nearly every candidate
 * is kept so. It is cached with the look's print and the rule that asked, and reused while both hold, without reading the
 * item's print: a repeat walk reads no print of those items, and asks open files only of items that changed or may go.
 * A keep for a recent change (question 7) is the other common keep there: it is cached the same way, as the number of
 * its look keep with the time it is next asked (see agingUntil), so a repeat walk asks it only once that time passes.
 */

import { createHash } from "node:crypto";
import { realpathSync } from "node:fs";
import { setImmediate as nextTurn } from "node:timers/promises";
import { eachVerdict, putVerdicts, verdictTree } from "./cache.mjs";
import { openFilePaths } from "./probes.mjs";
import { holdsAny } from "./platform/index.mjs";

const HELD = "a process has a file open inside";
const OPEN_UNKNOWN = "the open-file list could not be read";

// The most items that may go a walk with `onRule` holds before it hands them over.
export const GOING_MAX = 1000;

// The longest stretch the walk runs without giving the event loop back.
const SLICE_MS = 50;

/**
 * A function that gives true once SLICE_MS has gone since the last true: the walk then waits for the next event-loop
 * turn. Asked at every item, so it makes no promise when the time is not up.
 */
function slicer() {
	let since = Date.now();
	return () => {
		const t = Date.now();
		if (t - since < SLICE_MS) return false;
		since = t;
		return true;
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

/** A transient keep that only the walk's look decides (session records, the process list), never the item. */
export const lookKeep = (keep) => /^(its owner cannot be read: )?(session records unreadable|the process list is unknown)$/.test(keep);

/**
 * What a look keep holds on: which of the owner records and the process list the look could read, whether space is low
 * (it shortens the backstop), and the rules that asked (`rules`: anything that changes when a rule's switch, owner or
 * marks change), as a short hash.
 */
export function lookPrint(look, rules = null) {
	const what = JSON.stringify([Array.isArray(look?.owners), Array.isArray(look?.procs), rules, ...(look?.lowSpace ? ["low"] : [])]);
	return createHash("sha256").update(what).digest("base64url").slice(0, 12);
}

/** The longest a cached keep for a recent change is reused before its item is asked again: half of it, and up to all of it more. */
export const AGING_MS = 15 * 60_000;

/**
 * When a keep for a recent change, found at `now`, is next asked: a change only makes an item newer, so the keep holds
 * until time moves the judge's backstop past the change, which takes the idle days or a restart. Reused a while, it can
 * only keep an item a little longer, never remove one. The time is spread over the paths, so the walks after a restart
 * do not all ask again at once. A keep that names the time it can lift (`liftsAt`: the backstop's, its change plus the
 * idle days) is held until then instead; a restart of the Mac lifts it sooner, so the walk's look holds the boot time.
 */
export function agingUntil(path, now) {
	let h = 0;
	for (let i = 0; i < path.length; i++) h = (h * 31 + path.charCodeAt(i)) | 0;
	return now + Math.round((AGING_MS / 2) * (1 + (h >>> 0) / 2 ** 32));
}

/** True when the cached keep `hit` still holds: its item still prints `print`. A transient or passing keep an older engine cached is asked again. */
const reusable = (hit, print) => !transientKeep(hit.keep) && !passingKeep(hit) && print !== null && hit.print === print;

/**
 * The look keeps of a cache (`cache.data.keeps`: `[{ look, rule, verdict }]`): a look keep is cached as the number of
 * its entry there, not as a verdict of its own, so tens of thousands of them cost a number each in memory and a few bytes
 * each in the file. `of(n, rule)` gives the verdict of entry `n` when it holds for an item of `rule` under this walk's
 * look; `add(rule, verdict)` the number of that keep, added when new. Numbers never change within a walk.
 */
function lookKeeps(cache, look) {
	const list = Array.isArray(cache.data.keeps) ? cache.data.keeps : [];
	cache.data.keeps = list;
	const key = (rule, verdict) => JSON.stringify([rule ?? null, verdict]);
	const index = new Map(list.map((k, n) => [`${k.look}\0${key(k.rule, k.verdict)}`, n]));
	return {
		// One rule's look keep never answers for another: a folder in the temp folder is found by temp-entries in one walk
		// and by no rule in the next.
		// A keep for a recent change is cached as [number, until]: it holds before `until`.
		of: (n, rule, now) => {
			if (Array.isArray(n)) n = n[1] > now ? n[0] : undefined;
			const k = typeof n === "number" ? list[n] : undefined;
			return k && look !== null && k.look === look && k.rule === (rule ?? null) ? k.verdict : null;
		},
		add(rule, verdict) {
			const id = `${look}\0${key(rule, verdict)}`;
			let n = index.get(id);
			if (n === undefined) index.set(id, (n = list.push({ look, rule: rule ?? null, verdict }) - 1));
			return n;
		},
		// After a whole walk: only the entries its verdicts name, numbered again.
		compact(verdicts) {
			const kept = new Map();
			for (const [names, key] of eachVerdict(verdicts)) {
				const v = names[key];
				const n = Array.isArray(v) ? v[0] : v;
				if (typeof n !== "number") continue;
				if (!kept.has(n)) kept.set(n, kept.size);
				if (Array.isArray(v)) v[0] = kept.get(n);
				else names[key] = kept.get(n);
			}
			cache.data.keeps = [...kept.keys()].map((n) => list[n]);
		},
	};
}

/**
 * A keep that a session's end (question 2, its owner is alive) or the passing of time (question 7, it changed too
 * recently) lifts while the item stays the same is never cached with the item's print: cached so, it would hold the item
 * for as long as the item does not change, and the tens of thousands of recent temp folders would carry the cache past the
 * engine's memory mark. A walk with a look caches a recent change's keep as a look keep number with a time instead.
 */
export const passingKeep = (verdict) => verdict.question === 2 || verdict.question === 7;

/** A keep for a recent change that a walk with a look caches for a while (agingUntil); not one a check failed to give. */
const agingKeep = (verdict, error) => verdict.question === 7 && !error && typeof verdict.keep === "string" && !lookKeep(verdict.keep);

/**
 * `finders`: async functions, each giving items `{ path, print(), check() }` (an array or any iterable, read one item
 * at a time): `print()` a string that changes when the item changes (null when it cannot be read: never cached),
 * `check()` the rule's own keep reason or null, or the judge's whole verdict (`{ keep?, question?, agent?, session? }`).
 * Each item is judged as it comes and then let go, so a walk holds one item at a time, never the whole list; the open
 * files are read once, at the first item the cache does not keep, and once more at the end of the walk when any item may
 * go: an item open in that second list, or with no second list, is kept. Gives the items that may go (none with
 * `onRule`, which gets them rule by rule), and counts for the log.
 * `onSeen(item, verdict)` gets every candidate's verdict, cached ones and open ones included (`{}` when it may go); the
 * verdict of an item that may go comes after the second list.
 * `stopped()` true ends the walk at the next item, with `stopped: true` and no item that may go; a cut walk drops no
 * cached verdict, a whole one keeps only those of the candidates it saw. `look` is the walk's lookPrint(): without it no
 * look keep is cached or reused. `hold()` is awaited before each item and each hand-over to `onRule`: while memory is
 * hot it waits, so the walk adds nothing to the pressure (src/daemon.mjs). With `onRule` the items that may go are
 * handed to it, at most `batch` at a time, and not held: `goes` is then empty.
 */
export async function slowPass({ finders, cache, openFiles = openFilePaths, now = Date.now(), onSeen = () => {}, stopped = () => false, look = null, onRule = null, hold = async () => {}, batch = GOING_MAX }) {
	const verdicts = cache.data.verdicts;
	const keeps = lookKeeps(cache, look);
	// The kept verdicts of this walk's candidates: at the end of a whole walk they are the cache, held by folder. Each
	// verdict moves out of `verdicts` as its item is seen, so a walk holds each path once, not the cache's copy and the
	// walk's; a save during the walk writes both (cache.mjs `walking`), and a cut walk puts them back together.
	const fresh = verdictTree();
	cache.data.walking = fresh;
	const cut = () => {
		putVerdicts(verdicts, fresh);
		delete cache.data.walking;
		return { goes: [], ...done(), stopped: true };
	};
	// The items that may go by the first open-file list, with their verdicts, until the second list says.
	let going = [];
	const goes = [];
	const counts = { candidates: 0, cached: 0, checked: 0 };
	// Where the walk's time went, in ms: each rule's finding and judging, the open-file reads, and `onRule`'s acts.
	const stages = { rules: {}, open: 0, act: 0 };
	const timed = async (stage, work) => {
		const t0 = performance.now();
		try {
			return await work();
		} finally {
			stages[stage] += performance.now() - t0;
		}
	};
	const readOpen = () => timed("open", openFiles);
	const done = (extra = {}) => ({ ...counts, ...extra, stages: rounded(stages) });
	let open;
	const due = slicer();
	// The open files now, read after the items that may go were found: a file opened during the walk keeps its folder.
	// Gives false when the walk was stopped meanwhile. That list is the newest, so the next rule's items are asked against it.
	const settle = async () => {
		const late = going.length ? await readOpen() : undefined;
		if (stopped()) return false;
		if (late !== undefined) open = late ?? undefined;
		const sure = [];
		for (const [item, verdict] of going) {
			if (late === null || heldOpen(late, item.path)) {
				onSeen(item, { keep: late === null ? OPEN_UNKNOWN : HELD, question: 3 });
				continue;
			}
			onSeen(item, verdict);
			sure.push(item);
		}
		going = [];
		if (!onRule) goes.push(...sure);
		return sure;
	};
	// Hands what may go to `onRule`. Gives false when the walk ends here.
	const hand = async (n) => {
		const sure = await settle();
		return sure !== false && (await timed("act", () => onRule(sure, n, counts))) !== false;
	};
	for (const [n, find] of finders.entries()) {
		const name = find.rule ?? String(n);
		const t0 = performance.now();
		// The open-file reads and the yields to the event loop inside a rule are not its own time.
		const before = stages.open;
		const acted = stages.act;
		let away = 0;
		for (const item of await find()) {
			const y = performance.now();
			if (due()) await nextTurn();
			await hold();
			away += performance.now() - y;
			if (stopped()) return cut();
			counts.candidates++;
			const hit = verdicts[item.path];
			// A look keep holds whatever the item did: every check the judge asks before the look's (protected, the rule's
			// switch, a plain folder) can only keep it too. So its print is not read.
			const byLook = keeps.of(hit, item.rule, now);
			// The item's print, read once: only a kept verdict of its own (an object) is checked against it before the check.
			let printed;
			const printOf = () => (printed === undefined ? (printed = item.print()) : printed);
			if (byLook) {
				cache.hit?.("verdicts");
				counts.cached++;
				fresh[item.path] = hit;
				delete verdicts[item.path];
				onSeen(item, byLook);
				continue;
			}
			if (typeof hit === "object" && hit !== null && !Array.isArray(hit) && reusable(hit, printOf())) {
				cache.hit?.("verdicts");
				counts.cached++;
				fresh[item.path] = hit;
				delete verdicts[item.path];
				const { print: _, at, ...verdict } = hit;
				onSeen(item, verdict);
				continue;
			}
			counts.checked++;
			// A keep for a recent change whose time is up is asked first: when it still holds no open-file list is read.
			let said;
			if (look !== null && Array.isArray(hit)) {
				said = await item.check();
				const { error, liftsAt, ...verdict } = typeof said === "string" ? { keep: said } : (said ?? {});
				if (agingKeep(verdict, error)) {
					delete verdicts[item.path];
					fresh[item.path] = [keeps.add(item.rule, verdict), Math.max(agingUntil(item.path, now), liftsAt ?? 0)];
					onSeen(item, verdict);
					continue;
				}
			}
			const print = printOf();
			if (open === undefined) open = await readOpen();
			// The open-file list could not be read: everything is treated as in use.
			// The open-file list names real paths: a candidate reached through a link (/var is /private/var) is checked by both.
			if (open === null || heldOpen(open, item.path)) {
				onSeen(item, { keep: open === null ? OPEN_UNKNOWN : HELD, question: 3 });
				continue;
			}
			if (said === undefined) said = await item.check();
			const { error, liftsAt, ...verdict } = typeof said === "string" ? { keep: said } : (said ?? {});
			const keep = verdict.keep ?? null;
			delete verdicts[item.path];
			delete fresh[item.path];
			if (keep && !error && look !== null && lookKeep(keep)) fresh[item.path] = keeps.add(item.rule, verdict);
			else if (look !== null && agingKeep(verdict, error)) fresh[item.path] = [keeps.add(item.rule, verdict), Math.max(agingUntil(item.path, now), liftsAt ?? 0)];
			else if (keep && !error && !transientKeep(keep) && !passingKeep(verdict) && print !== null && item.print() === print) fresh[item.path] = { print, ...verdict, at: now };
			if (keep) onSeen(item, verdict);
			else going.push([item, verdict]);
			// A rule that lets thousands go hands them over a thousand at a time, after their own second open-file list:
			// held to the rule's end, 40,000 of them would lift the engine past its memory mark.
			if (onRule && going.length >= batch) {
				const h = performance.now();
				await hold();
				away += performance.now() - h;
				if (!(await hand(n))) return cut();
			}
		}
		// With `onRule`, what may go is acted on as soon as its rule is judged (and each `batch` of it): a walk of minutes,
		// or one cut short, still frees what it has found. `false` from it ends the walk. The open-file list is read once a
		// walk, and again by each rule that has items that may go (settle): a file opened since the last list keeps its
		// folder there. It also gets the walk's counts so far: no cached verdict changed while `checked` stayed the same.
		// While memory is hot the hand-over waits (hold); that wait is not the rule's own time.
		const h = performance.now();
		if (onRule) await hold();
		away += performance.now() - h;
		const sure = onRule ? await settle() : null;
		stages.rules[name] = (stages.rules[name] ?? 0) + performance.now() - t0 - away - (stages.open - before) - (stages.act - acted);
		if (onRule && (sure === false || (await timed("act", () => onRule(sure, n, counts))) === false)) return cut();
	}
	if (!onRule && (await settle()) === false) return cut();
	cache.data.verdicts = fresh;
	delete cache.data.walking;
	keeps.compact(fresh);
	return { goes, ...done() };
}

/** Stage times to whole ms, rules under 1 ms left out. */
function rounded({ rules, ...rest }) {
	const out = { rules: {} };
	for (const [k, ms] of Object.entries(rules)) if (ms >= 1) out.rules[k] = Math.round(ms);
	for (const [k, ms] of Object.entries(rest)) out[k] = Math.round(ms);
	return out;
}
