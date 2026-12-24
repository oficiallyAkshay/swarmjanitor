/**
 * src/slow.mjs — one walk of the slow loop. The finders (one per rule) name the candidates; a candidate whose kept
 * verdict is cached is kept at once, and only the rest are asked. A keep found by a candidate's own check is cached with
 * its print (what changes when the item changes) and the time its print is next read (agingUntil): until then the walk
 * reads nothing of the item, and after it the keep holds on while the print still matches. A live owner's keep is never
 * cached, since it ends without the item changing; a recent change, being open and a check that failed are cached only
 * for a while.
 * The open files are read only for what may go, after it was found: an item open in that list is kept. A walk that
 * lets nothing go reads no open-file list at all.
 * The walk gives the event loop back every 50 ms, so the fast loop's tick still runs during a walk of thousands of items,
 * and it holds one item at a time: a walk of 70,000 items stays under the engine's memory mark. A whole walk leaves in the
 * cache only the kept verdicts of the candidates it saw, so the cache never outgrows one walk's keeps.
 * A walk can take a while, so the open-file list is read after the items that may go were found, and only then do they
 * go. A walk that acts as it goes (`onRule`) hands over what may go every GOING_MAX items, each batch against its own
 * list, so it never holds a whole rule's finds: 43,000 idle folders in the temp folder are one rule's, and held together
 * they took the engine past its memory mark before one was removed. At the end of a rule it hands over only once
 * HAND_EVERY_MS have passed since the last hand-over (and at the walk's end): a walk of a few seconds reads one
 * open-file list for all its rules, and a walk of minutes still frees what it found as it goes.
 * A keep that says only that the walk's look could not read the owners (no session records, no process list) is the same
 * for every item while that lasts: on a Mac with tens of thousands of folders in its temp folder nearly every candidate
 * is kept so. It is cached with the look's print and the rule that asked, and reused while both hold, without reading the
 * item's print: a repeat walk reads no print of those items, and asks open files only of items that changed or may go.
 * A keep for a recent change (question 7) is the other common keep there: it is cached the same way, as the number of
 * its look keep with the time it is next asked (see agingUntil), so a repeat walk asks it only once that time passes.
 * A keep for being open is cached the same way for that while. So is a keep a check failed to give (git could not run
 * there, a folder could not be listed): its first hold is that while, and each failure in a row doubles it, up to a day.
 * Asked again on every walk, 5,000 temp folders git could not read cost a walk a minute.
 */

import { createHash } from "node:crypto";
import { realpathSync } from "node:fs";
import { setImmediate as nextTurn } from "node:timers/promises";
import { eachVerdict, putVerdicts, verdictTree } from "./cache.mjs";
import { BACKSTOP_KEEP, DEFAULT_IDLE_DAYS, LOW_SPACE_IDLE_DAYS } from "./judge.mjs";
import { openFilePaths } from "./probes.mjs";
import { holdsAny } from "./platform/index.mjs";

const HELD = "a process has a file open inside";
const OPEN_UNKNOWN = "the open-file list could not be read";
const IN_USE = Object.freeze({ keep: HELD, question: 3 });

// The most items that may go a walk with `onRule` holds before it hands them over.
export const GOING_MAX = 1000;

// How long a walk with `onRule` carries what may go past the end of its rule before it hands it over.
export const HAND_EVERY_MS = 5000;

// The longest stretch the walk runs without giving the event loop back.
const SLICE_MS = 50;

/**
 * A function that gives true once SLICE_MS has gone since the last true: the walk then waits for the next event-loop
 * turn. Asked at every item, so it makes no promise when the time is not up.
 */
function slicer(sliceMs = SLICE_MS) {
	let since = Date.now();
	return () => {
		const t = Date.now();
		if (t - since < sliceMs) return false;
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

// A keep that says the look could not read the owners: the same for every item while that lasts.
const OWNER_RE = /^(its owner cannot be read: )?(session records unreadable|the process list is unknown)$/;

/**
 * A keep that only the walk's look decides, never the item: a transient one (session records, the process list), or
 * the one a developer cache's first check gives while space is not low (asked again once space is low, see lowHolds).
 */
export const lookKeep = (keep) => OWNER_RE.test(keep) || keep === "space is not low";

/**
 * What a look keep holds on: which of the owner records and the process list the look could read, and the rules that
 * asked (`rules`: anything that changes when a rule's switch, owner or marks change), as a short hash. Low space is
 * not part of it: free disk crosses the low mark every few minutes on a full Mac, and each crossing would ask every
 * look keep again. The walk is told of low space apart (`lowSpace`), and asks again only the keeps it can lift.
 * `low` true gives the print an older engine made while space was low, so its keeps are read as judged under low space.
 */
export function lookPrint(look, rules = null, low = false) {
	const what = JSON.stringify([Array.isArray(look?.owners), Array.isArray(look?.procs), rules, ...(low ? ["low"] : [])]);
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
export function agingUntil(path, now, ms = AGING_MS) {
	let h = 0;
	for (let i = 0; i < path.length; i++) h = (h * 31 + path.charCodeAt(i)) | 0;
	return now + Math.round((ms / 2) * (1 + (h >>> 0) / 2 ** 32));
}

/** The longest a keep a failed check gave is held before the check runs again. */
export const FAILED_MAX_MS = 24 * 60 * 60_000;

/**
 * How long the keep of a check that failed is held, given the cached verdict it replaces: AGING_MS at first, so a
 * fault that passes (git timed out on a hot Mac) costs the item one while; twice the last hold when the check before
 * failed too (`[number, until, hold]`), up to FAILED_MAX_MS.
 */
const failedHold = (hit) => (Array.isArray(hit) && hit.length === 3 ? Math.min(FAILED_MAX_MS, hit[2] * 2) : AGING_MS);

/**
 * Why a failed check keeps, as it is cached: git's own last line when a program failed, else the error's first line,
 * with every path left out, so the thousands of folders that fail alike share one entry of the look keeps.
 */
function failedWhy(keep, error) {
	const stderr = String(error?.stderr ?? "").trim().split("\n").pop();
	const line = stderr || String(keep).split("\n")[0];
	return line.replace(/(?:\/[^\s'":,]+)+/g, "(a path)").slice(0, 200);
}

/** A kept verdict of the item's own (with its print), as against the number of a look keep or a keep held for a while. */
const isOwn = (hit) => typeof hit === "object" && hit !== null && !Array.isArray(hit);

// The reasons of the checks carried over from the older tools, which name no question, for a keep that ends while the
// item stays the same: a process ends (USE_RE), or time passes or space gets low (EASED_RE).
const USE_RE = /^(a live process names (it|an environment linked to it)|a process has (a file open inside|it open or works inside)|holds the folder of a running process|a lock is held inside|in use(, or an install runs in it)?|process \d+ is running|a Chrome started before it is running)$/;
const EASED_RE = /^(changed (too recently|in the last day)|its checkout changed since the last restart or within the idle days)$|space is not low$/;

/**
 * True for a keep low space cannot lift: the owners could not be read, or the item is in use (question 3). Low space
 * only shortens the backstop and lets rebuildable things go, and every check asked before those keeps too. Any other
 * keep found with room is taken as one low space may lift.
 */
const lowHolds = (verdict) => OWNER_RE.test(verdict.keep) || verdict.question === 3 || USE_RE.test(verdict.keep);

// How much sooner low space lifts the backstop keep of a folder no rule matches: such a folder has the judge's own idle
// days. An engine before `sooner` cached that keep without it.
const NO_RULE_SOONER = (DEFAULT_IDLE_DAYS - LOW_SPACE_IDLE_DAYS) * 24 * 60 * 60_000;

/**
 * The look keeps of a cache (`cache.data.keeps`: `[{ look, rule, verdict, low?, sooner? }]`): a look keep is cached as
 * the number of its entry there, not as a verdict of its own, so tens of thousands of them cost a number each in memory
 * and a few bytes each in the file. `of(n, rule)` gives the verdict of entry `n` when it holds for an item of `rule`
 * under this walk's look; `add(rule, verdict)` the number of that keep, added when new. Numbers never change within a walk.
 * Low space (`low`: this walk's) only lifts keeps. So a keep found under low space (`low` in its entry) holds with room
 * too, and when space turns low a keep found with room is asked again unless low space cannot lift it (lowHolds), or
 * its entry says how much sooner low space lifts it (`sooner`, ms: the backstop's keep, held until its time less that).
 * `lowLook` is the print an older engine gave a walk under low space: its entries are read as found under low space.
 */
function lookKeeps(cache, look, low = false, lowLook = null) {
	const list = Array.isArray(cache.data.keeps) ? cache.data.keeps : [];
	cache.data.keeps = list;
	for (const k of list) {
		if (lowLook !== null && k.look === lowLook) Object.assign(k, { look, low: true });
		else if (!k.low && k.sooner === undefined && k.rule === "no-rule-folder" && k.verdict?.keep === BACKSTOP_KEEP) k.sooner = NO_RULE_SOONER;
	}
	const key = (k) => JSON.stringify([k.rule, k.verdict, k.low ?? 0, k.sooner ?? 0]);
	const index = new Map(list.map((k, n) => [`${k.look}\0${key(k)}`, n]));
	return {
		// One rule's look keep never answers for another: a folder in the temp folder is found by temp-entries in one walk
		// and by no rule in the next.
		// A keep held for a while (a recent change, being open, a failed check) is cached as [number, until]: it holds before `until`.
		of: (n, rule, now) => {
			const held = Array.isArray(n) ? n : null;
			if (held) n = held[1] > now ? held[0] : undefined;
			const k = typeof n === "number" ? list[n] : undefined;
			if (!k || look === null || k.look !== look || k.rule !== (rule ?? null)) return null;
			// Space is low and the keep was found with room: a failed check ([number, until, hold]) fails the same, and a
			// keep low space lifts `sooner` holds until then; any other keep low space may lift is asked again.
			if (low && !k.low && held?.length !== 3 && !lowHolds(k.verdict) && !(held && k.sooner !== undefined && held[1] - k.sooner > now)) return null;
			return k.verdict;
		},
		add(rule, verdict, sooner = 0) {
			const k = { look, rule: rule ?? null, verdict, ...(low ? { low: true } : sooner > 0 ? { sooner } : {}) };
			const id = `${look}\0${key(k)}`;
			let n = index.get(id);
			if (n === undefined) index.set(id, (n = list.push(k) - 1));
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

/**
 * A keep that ends while the item stays the same: a process ends (question 3, in use), time passes (question 7, a
 * recent change) or space gets low (question 8, rebuildable). Cached with the item's print it would hold for as long as
 * the item does not change: a cache folder kept for "space is not low" stayed once space was low. A walk with a look
 * caches it for a while instead (agingUntil), then asks again.
 */
export const whileKeep = (verdict) => typeof verdict.keep === "string" && !lookKeep(verdict.keep) && (verdict.question === 3 || verdict.question === 7 || verdict.question === 8 || USE_RE.test(verdict.keep) || EASED_RE.test(verdict.keep));

/**
 * `finders`: async functions, each giving items `{ path, print(), check() }` (an array or any iterable, read one item
 * at a time): `print()` a string that changes when the item changes (null when it cannot be read: never cached),
 * `check()` the rule's own keep reason or null, or the judge's whole verdict (`{ keep?, question?, agent?, session? }`).
 * Each item is judged as it comes and then let go, so a walk holds one item at a time, never the whole list; the open
 * files are read only when an item may go, after it was found: an item open in that list, or with no list, is kept.
 * Gives the items that may go (none with `onRule`, which gets them as the walk goes), and counts for the log.
 * `onSeen(item, verdict)` gets every candidate's verdict, cached ones and open ones included (`{}` when it may go); the
 * verdict of an item that may go comes after the open-file list.
 * `stopped()` true ends the walk at the next item, with `stopped: true` and no item that may go; a cut walk drops no
 * cached verdict, a whole one keeps only those of the candidates it saw, and one of some rules only (`part`) keeps
 * every other verdict too. `look` is the walk's lookPrint(): without it no
 * look keep is cached or reused. `hold()` is asked before each item and each hand-over to `onRule`: while memory is
 * hot it gives a promise the walk waits for, so the walk adds nothing to the pressure (the clearing's, src/daemon.mjs);
 * with nothing to wait for it gives nothing. `lowSpace` says space is low, apart from the look: the keeps low space can lift are then
 * asked again (lookKeeps), the others reused; `lowLook` is an older engine's print for the look under low space.
 * `spent()` true says the walk's time is up: from then on it asks no candidate and hands nothing over, reuses what is
 * cached, and counts the rest in `left`, for a walk without that limit to judge. With `onRule` the items that may go are
 * `over()` gives a reason once the pass must end (its time is up for the cached walk too, or memory is hot): the walk
 * ends at the next item or rule, as a cut walk does, with that reason in `rest`: what it did not reach is the walk
 * after it's. `carry(sofar)` is asked the first time `spent()` or `over()` would make the walk leave anything, with the
 * walk's counts and stages so far (`rules` with the time of the rule it is in): when it gives true the walk leaves
 * nothing and goes on (its caller lifts the limits, src/daemon.mjs), so no walk after it reads every candidate again.
 * With `onRule` the items that may go are
 * handed to it, at most `batch` at a time, and not held: `goes` is then empty. Its last argument asks `carry` as the
 * walk does (true: go on), for an act of its own that meets the limit. It is called at the end of every rule,
 * with what may go only once `handEveryMs` have passed since the last hand-over, at the end of a finder marked `alone`
 * (the canary's: its verdicts are read before anything is removed) and at the end of the walk.
 * `pause()` (a paced walk) is waited for in place of the event loop's turn each time the walk has run `sliceMs` (50 ms): the
 * walk then rests after each slice, so its CPU spreads over minutes (src/daemon.mjs gives it a rest of 1 s).
 * `stages` in the result says where the walk's time went, in ms: each rule's finding and judging, the open-file reads
 * (`open`), `onRule` (`act`), and the time given to the event loop and to `hold` (`wait`).
 */
export async function slowPass({ finders, cache, openFiles = openFilePaths, now = Date.now(), onSeen = () => {}, stopped = () => false, look = null, onRule = null, hold = () => {}, batch = GOING_MAX, handEveryMs = HAND_EVERY_MS, lowSpace = false, lowLook = null, spent = () => false, over = () => false, carry = null, part = false, pause = null, sliceMs = SLICE_MS }) {
	const verdicts = cache.data.verdicts;
	const keeps = lookKeeps(cache, look, lowSpace, lowLook);
	// The kept verdicts of this walk's candidates: at the end of a whole walk they are the cache, held by folder. Each
	// verdict moves out of `verdicts` as its item is seen, so a walk holds each path once, not the cache's copy and the
	// walk's; a save during the walk writes both (cache.mjs `walking`), and a cut walk puts them back together.
	const fresh = verdictTree();
	cache.data.walking = fresh;
	const cut = (how = { stopped: true }) => {
		putVerdicts(verdicts, fresh);
		delete cache.data.walking;
		return { goes: [], ...done(how) };
	};
	// The items that may go by their own checks, with their verdicts, until the open-file list says.
	let going = [];
	const goes = [];
	const counts = { candidates: 0, cached: 0, checked: 0 };
	// The candidates a walk past its time (`spent`) left unasked, and what might go that it did not hand over. A finder
	// marked `alone` (the canary's) has no time limit: its verdicts are the self-test, read whole at the end of its rule.
	let left = 0;
	let exempt = false;
	const timeUp = () => !exempt && spent() && !goesOn();
	// The pass is over (`over`): the walk ends here. What might go that was not handed over is asked again after it.
	const rest = () => {
		const why = !exempt && over();
		if (!why || goesOn()) return false;
		left += going.length;
		return why;
	};
	// Where the walk's time went, in ms: each rule's finding and judging, the open-file reads, `onRule`'s acts, and the
	// time given away (the event loop's turns, and `hold`).
	const stages = { rules: {}, open: 0, act: 0, wait: 0 };
	const timed = async (stage, work) => {
		const t0 = performance.now();
		try {
			return await work();
		} finally {
			stages[stage] += performance.now() - t0;
		}
	};
	const readOpen = () => timed("open", openFiles);
	// The rule the walk is in, and its own time so far (`ruleMs`, set at its start; 0 between rules).
	let rule = null;
	let ruleMs = () => 0;
	// A limit was met: with `carry`, the walk says how far it is and may go on with nothing left.
	const goesOn = () => Boolean(carry?.({ ...counts, stages: rounded({ ...stages, rules: { ...stages.rules, ...(rule !== null && { [rule]: (stages.rules[rule] ?? 0) + ruleMs() }) } }) }));
	const done = (extra = {}) => ({ ...counts, ...(left ? { left } : {}), ...extra, stages: rounded(stages) });
	let open;
	const due = slicer(sliceMs);
	// A keep that holds for a while whatever the item does, cached as the number of its look keep and the time it is next asked.
	// `sooner`: how much sooner low space lifts it (lookKeeps).
	const heldFor = (item, verdict, until, hold, sooner) => (look === null ? undefined : [keeps.add(item.rule, verdict, sooner), until, ...(hold === undefined ? [] : [hold])]);
	// The open files now, read after the items that may go were found: a file opened during the walk keeps its folder.
	// Gives false when the walk was stopped meanwhile. That list is the newest, so the items after it are asked against it.
	let handedAt = performance.now();
	const settle = async () => {
		// A walk past its time hands nothing more over: what might go was not cached, so the walk after it asks again.
		if (going.length && timeUp()) {
			left += going.length;
			going = [];
		}
		const late = going.length ? await readOpen() : undefined;
		handedAt = performance.now();
		if (stopped()) return false;
		if (late !== undefined) open = late ?? undefined;
		const sure = [];
		for (const [item, verdict] of going) {
			if (late === null) onSeen(item, { keep: OPEN_UNKNOWN, question: 3 });
			else if (heldOpen(late, item.path)) {
				const held = heldFor(item, IN_USE, agingUntil(item.path, now));
				if (held) fresh[item.path] = held;
				onSeen(item, { ...IN_USE });
			} else {
				onSeen(item, verdict);
				sure.push(item);
			}
		}
		going = [];
		if (!onRule) goes.push(...sure);
		return sure;
	};
	// Hands what may go to `onRule`. Gives false when the walk ends here.
	const hand = async (n) => {
		const sure = await settle();
		return sure !== false && (await timed("act", () => onRule(sure, n, counts, goesOn))) !== false;
	};
	// The time the walk gives away: not a rule's own (`away`, taken off the rule that waited).
	let away = 0;
	const waited = (since) => {
		const ms = performance.now() - since;
		away += ms;
		stages.wait += ms;
	};
	for (const [n, find] of finders.entries()) {
		const name = find.rule ?? String(n);
		exempt = find.alone === true;
		let why = rest();
		if (why) return cut({ rest: why });
		const t0 = performance.now();
		// The open-file reads, the acts and what the walk gave away inside a rule are not its own time.
		const before = stages.open;
		const acted = stages.act;
		away = 0;
		ruleMs = () => performance.now() - t0 - away - (stages.open - before) - (stages.act - acted);
		rule = name;
		for (const item of await find()) {
			const y = performance.now();
			if (due()) await (pause ? pause() : nextTurn());
			// Nothing to wait for (memory is cool) is no promise: tens of thousands of items then cost no turn each.
			const held = hold();
			if (held) await held;
			waited(y);
			if (stopped()) return cut();
			if ((why = rest())) return cut({ rest: why });
			counts.candidates++;
			const hit = verdicts[item.path];
			// A look keep holds whatever the item did: every check the judge asks before the look's (protected, the rule's
			// switch, a plain folder) can only keep it too. So its print is not read. A keep held for a while is the same.
			const byLook = keeps.of(hit, item.rule, now);
			if (byLook) {
				cache.hit?.("verdicts");
				counts.cached++;
				fresh[item.path] = hit;
				delete verdicts[item.path];
				onSeen(item, byLook);
				continue;
			}
			// A kept verdict of its own holds without a look at the item until `until`; then its print is read, and while
			// that still matches it holds for another while. A change keeps the item that much longer, and removes nothing.
			// A transient or passing keep an older engine cached, or one that ends while the item stays the same, is asked again.
			if (isOwn(hit) && !transientKeep(hit.keep) && !passingKeep(hit) && !whileKeep(hit)) {
				let holds = hit.until > now;
				if (!holds) {
					const print = item.print();
					holds = print !== null && hit.print === print;
					if (holds) hit.until = agingUntil(item.path, now);
				}
				if (holds) {
					cache.hit?.("verdicts");
					counts.cached++;
					fresh[item.path] = hit;
					delete verdicts[item.path];
					const { print: _, at, until, ...verdict } = hit;
					onSeen(item, verdict);
					continue;
				}
			}
			// Past the walk's time, what is not cached is left to the walk after this one, with the verdict it had.
			if (timeUp()) {
				left++;
				if (hit !== undefined) fresh[item.path] = hit;
				delete verdicts[item.path];
				continue;
			}
			counts.checked++;
			delete verdicts[item.path];
			delete fresh[item.path];
			// An item open in the newest list a hand-over read is kept without being asked. A list that could not be read is
			// not held: the next hand-over reads again.
			if (open !== undefined && heldOpen(open, item.path)) {
				const held = heldFor(item, IN_USE, agingUntil(item.path, now));
				if (held) fresh[item.path] = held;
				onSeen(item, { ...IN_USE });
				continue;
			}
			const print = item.print();
			const said = await item.check();
			const { error, liftsAt, liftsAtLow, ...verdict } = typeof said === "string" ? { keep: said } : (said ?? {});
			const keep = verdict.keep ?? null;
			let kept;
			if (!keep) going.push([item, verdict]);
			// A check that failed: held for a while, longer each time it fails again.
			else if (error) kept = heldFor(item, { keep: failedWhy(keep, error), ...(verdict.question ? { question: verdict.question } : {}) }, agingUntil(item.path, now, failedHold(hit)), failedHold(hit));
			else if (look !== null && lookKeep(keep)) kept = keeps.add(item.rule, verdict);
			// (A keep for being in use that only says a list could not be read holds no longer than that fault.)
			else if (whileKeep(verdict)) kept = verdict.question !== 7 && transientKeep(keep) ? undefined : heldFor(item, verdict, Math.max(agingUntil(item.path, now), liftsAt ?? 0), undefined, liftsAt - liftsAtLow || 0);
			else if (!transientKeep(keep) && !passingKeep(verdict) && print !== null && item.print() === print) kept = { print, ...verdict, at: now, until: agingUntil(item.path, now) };
			if (kept !== undefined) fresh[item.path] = kept;
			if (keep) onSeen(item, verdict);
			// A rule that lets thousands go hands them over a thousand at a time, after their own open-file list:
			// held to the rule's end, 40,000 of them would lift the engine past its memory mark.
			if (onRule && going.length >= batch) {
				const h = performance.now();
				await hold();
				waited(h);
				if (!(await hand(n))) return cut();
			}
		}
		// With `onRule`, what may go is acted on as the walk goes: each `batch` of it, at the end of a rule once
		// `handEveryMs` have passed since the last hand-over, and at the walk's end. So a walk of minutes, or one cut
		// short, still frees what it has found, and a walk of seconds reads one open-file list. `false` from `onRule` ends
		// the walk. It is called at every rule's end, with nothing when nothing is handed over, and gets the walk's counts so
		// far: no cached verdict changed while `checked` stayed the same.
		// While memory is hot the hand-over waits (hold); that wait is not the rule's own time.
		const h = performance.now();
		if (onRule) await hold();
		waited(h);
		const handNow = going.length > 0 && (find.alone === true || n === finders.length - 1 || performance.now() - handedAt >= handEveryMs);
		const sure = onRule ? (handNow ? await settle() : []) : null;
		stages.rules[name] = (stages.rules[name] ?? 0) + ruleMs();
		rule = null;
		if (onRule && (sure === false || (await timed("act", () => onRule(sure, n, counts, goesOn))) === false)) return cut();
	}
	if (!onRule && (await settle()) === false) return cut();
	// A walk of some rules only (`part`) saw only their candidates: the cache keeps every other verdict, as a cut walk does.
	if (part) {
		putVerdicts(verdicts, fresh);
		delete cache.data.walking;
		return { goes, ...done() };
	}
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
