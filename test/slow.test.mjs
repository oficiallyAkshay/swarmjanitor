// One slow-loop walk: open files are read only for candidates, and a kept verdict holds until its item changes.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { closeSync, mkdirSync, mkdtempSync, openSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { MARKS, createEngine } from "../src/engine.mjs";
import { folderFinders } from "../src/rules.mjs";
import { AGING_MS, FAILED_MAX_MS, GOING_MAX, HAND_EVERY_MS, agingUntil, lookPrint, slowPass, whileKeep } from "../src/slow.mjs";

const item = (path, state) => ({ path, print: () => state.print, check: async () => (state.checks++, state.keep) });

test("slow-open-files: no candidate means no open-file pass", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	let lists = 0;
	const r = await slowPass({ finders: [async () => []], cache, openFiles: async () => (lists++, []) });
	assert.equal(lists, 0);
	// A rule's own time is left out under 1 ms, so it is not pinned here.
	assert.deepEqual({ ...r, stages: { ...r.stages, rules: {} } }, { goes: [], candidates: 0, cached: 0, checked: 0, stages: { rules: {}, open: 0, act: 0, wait: 0 } });
});

test("slow-kept-cache: a kept verdict is reused for a while without a look at its item, then until its item changes; an open item is not cached", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const kept = { print: "a1", keep: "uncommitted files", checks: 0 };
	const open = { print: "b1", keep: null, checks: 0 };
	const free = { print: "c1", keep: null, checks: 0 };
	let lists = 0;
	const openFiles = async () => (lists++, ["/w/b/file"]);
	const finders = [async () => [item("/w/a", kept), item("/w/b", open)], async () => [item("/w/c", free)]];
	const now = 1_000_000;
	const one = await slowPass({ finders, cache, openFiles, now });
	assert.deepEqual(one.goes.map((i) => i.path), ["/w/c"]);
	// One list, read after /w/b and /w/c were found to go by their own checks: /w/b is open in it.
	assert.deepEqual([one.candidates, one.cached, one.checked, lists, kept.checks, open.checks], [3, 0, 3, 1, 1, 1]);

	// Same prints: /w/a is kept from the cache; /w/b is asked again, as being open ends on its own.
	const two = await slowPass({ finders, cache, openFiles, now });
	assert.deepEqual([two.cached, two.checked, kept.checks], [1, 2, 1]);

	// Only /w/a left, unchanged: no open-file pass at all.
	const three = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles, now });
	assert.deepEqual([three.cached, three.checked, lists], [1, 0, 2]);

	// /w/a changed: for a while its keep still holds, with no look at it; once that while is over it is checked again.
	kept.print = "a2";
	kept.keep = null;
	const soon = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles, now: agingUntil("/w/a", now) - 1 });
	assert.deepEqual([soon.cached, soon.goes.length, kept.checks], [1, 0, 1]);
	const four = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles, now: agingUntil("/w/a", now) });
	assert.deepEqual([four.cached, four.goes.length, kept.checks], [0, 1, 2]);
});

test("slow-fail-closed: an unreadable open-file list keeps every candidate", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const r = await slowPass({ finders: [async () => [item("/w/a", { print: "x", keep: null, checks: 0 })]], cache, openFiles: async () => null });
	assert.deepEqual(r.goes, []);
});

test("slow-open-through-link: a candidate reached through a link is kept when its real path is open", async () => {
	const base = realpathSync(mkdtempSync(join(tmpdir(), "l-")));
	const cache = openCache(base);
	mkdirSync(join(base, "real", "w"), { recursive: true });
	symlinkSync(join(base, "real"), join(base, "link"));
	const r = await slowPass({ finders: [async () => [item(join(base, "link", "w"), { print: "x", keep: null, checks: 0 })]], cache, openFiles: async () => [join(base, "real", "w", "f")] });
	assert.deepEqual(r.goes, []);
});

test("slow-opened-during-walk: a folder whose file is opened while the walk goes on is never in goes", async () => {
	const base = realpathSync(mkdtempSync(join(tmpdir(), "o-")));
	const cache = openCache(base);
	const early = join(base, "early");
	const late = join(base, "late");
	mkdirSync(early);
	mkdirSync(late);
	// The real system: the in-use folder's file is opened while the walk goes on, when the folder itself is asked.
	let held = null;
	let lists = 0;
	const openFiles = async () => (lists++, held ? [join(late, "held.txt")] : []);
	const free = { print: null, keep: null, checks: 0 };
	const opening = { path: late, print: () => null, check: async () => ((held = openSync(join(late, "held.txt"), "w")), null) };
	const seen = new Map();
	try {
		const r = await slowPass({ finders: [async () => [item(early, free)], async () => [opening]], cache, openFiles, onSeen: (i, v) => seen.set(i.path, v) });
		assert.deepEqual(r.goes.map((i) => i.path), [early]);
		// The one list is read after every item was found.
		assert.equal(lists, 1);
		assert.equal(seen.get(late).keep, "a process has a file open inside");
		assert.deepEqual(seen.get(early), {});
	} finally {
		if (held !== null) closeSync(held);
	}
});

test("slow-second-list-unread: when a later open-file list cannot be read, nothing of its hand-over goes", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	let lists = 0;
	const free = { print: "x", keep: null, checks: 0 };
	const handed = [];
	// Each rule hands over at its end: the first rule's list is read, the second rule's is not.
	const r = await slowPass({ finders: [async () => [item("/w/a", free)], async () => [item("/w/b", free)]], cache, openFiles: async () => (lists++ === 0 ? [] : null), onRule: async (batch) => handed.push(batch.map((i) => i.path)), handEveryMs: 0 });
	assert.deepEqual([handed, r.goes, lists], [[["/w/a"], []], [], 2]);
});

test("slow-yields: a walk of many slow items gives the event loop back, so a 1-second tick still runs", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	// Each check busy-waits 5 ms with no real wait, so 400 of them are 2 seconds of one unbroken stretch without the yield.
	const busy = () => {
		const end = Date.now() + 5;
		while (Date.now() < end);
	};
	const items = Array.from({ length: 400 }, (_, i) => ({ path: `/w/${i}`, print: () => null, check: async () => (busy(), null) }));
	let ticks = 0;
	const timer = setInterval(() => ticks++, 100);
	try {
		const r = await slowPass({ finders: [async () => items], cache, openFiles: async () => [] });
		assert.equal(r.goes.length, 400);
	} finally {
		clearInterval(timer);
	}
	assert.ok(ticks >= 10, `the timer ran ${ticks} times in a 2-second walk`);
});

test("slow-stopped: a stop ends the walk at the next item, and the walk gives nothing that may go", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const state = { print: "x", keep: null, checks: 0 };
	const many = function* () {
		for (let i = 0; i < 1000; i++) yield item(`/w/${i}`, state);
	};
	const r = await slowPass({ finders: [async () => many()], cache, openFiles: async () => [], stopped: () => state.checks >= 10 });
	assert.deepEqual([r.stopped, r.goes.length, r.candidates], [true, 0, 10]);
});

test("slow-memory-hold: while memory is hot the walk waits before each item and each hand-over, and asks and removes nothing", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const state = { print: "a", keep: null, checks: 0 };
	let hot = true;
	let release;
	const cool = new Promise((r) => (release = r));
	const held = [];
	const handed = [];
	const hold = async () => {
		held.push(state.checks);
		if (hot) await cool;
	};
	const walk = slowPass({ finders: [async () => [item("/w/a", state), item("/w/b", state)]], cache, openFiles: async () => [], hold, onRule: async (batch) => (handed.push(batch.length), true) });
	for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r));
	assert.deepEqual([state.checks, handed.length], [0, 0], "nothing is asked or handed to relief while memory is hot");
	hot = false;
	release();
	const r = await walk;
	assert.deepEqual([r.candidates, state.checks, handed], [2, 2, [2]], "once cool the walk goes on where it waited");
	assert.deepEqual(held, [0, 1, 2], "it waits before each item and before the hand-over");
});

test("slow-goes-in-batches: a walk that acts as it goes hands over one rule's finds a batch at a time, each against its own open-file list, and a cut walk has handed over what it judged", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const state = { print: "x", keep: null, checks: 0 };
	const N = 2 * GOING_MAX + 500;
	const many = function* () {
		for (let i = 0; i < N; i++) yield item(`/w/${i}`, state);
	};
	// Two folders are open: the first batch's own list keeps the one judged in it, and is the list the items that follow
	// are asked against, so the other is kept at sight.
	const opened = [`/w/${GOING_MAX - 1}`, `/w/${2 * GOING_MAX}`];
	let lists = 0;
	const openFiles = async () => (lists++, opened.map((p) => `${p}/held.txt`));
	const batches = [];
	// What the walk had judged when each batch came: never more than the batch itself ahead of what was handed over.
	const onRule = async (batch, n, { checked }) => batches.push([batch.length, n, checked]);
	const r = await slowPass({ finders: [async () => many()], cache, openFiles, onRule });
	assert.deepEqual(batches, [[GOING_MAX - 1, 0, GOING_MAX], [GOING_MAX, 0, 2 * GOING_MAX], [N - 2 * GOING_MAX - 1, 0, N]]);
	// One list for each batch, and none before; the items handed over are not held for the walk's end.
	assert.deepEqual([lists, r.goes.length, r.stopped, r.candidates], [3, 0, undefined, N]);

	// Cut after 2,200 items: the two whole batches judged before the cut were handed over, and only they.
	const cut = [];
	state.checks = 0;
	const c = await slowPass({ finders: [async () => many()], cache, openFiles: async () => [], onRule: async (batch) => cut.push(batch.length), stopped: () => state.checks >= 2 * GOING_MAX + 200 });
	assert.deepEqual([c.stopped, cut], [true, [GOING_MAX, GOING_MAX]]);
});

test("slow-transient-keep: a keep that only says something could not be read is never cached; an item keep is", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const unread = { print: "a1", keep: "its owner cannot be read: session records unreadable", checks: 0 };
	const failed = { print: "b1", keep: "processes could not be checked", checks: 0 };
	const real = { print: "c1", keep: "uncommitted files", checks: 0 };
	const finders = [async () => [item("/w/a", unread), item("/w/b", failed), item("/w/c", real)]];
	await slowPass({ finders, cache, openFiles: async () => [] });
	assert.deepEqual(Object.keys(cache.data.verdicts), ["/w/c"]);
	const two = await slowPass({ finders, cache, openFiles: async () => [] });
	assert.deepEqual([two.cached, two.checked, unread.checks, failed.checks, real.checks], [1, 2, 2, 2, 1]);
});

test("slow-ps-failed-judged-again: a copy kept for a failed process or open-file list is asked again on the next pass", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const ps = { print: "a1", keep: "ps failed", checks: 0 };
	const lsof = { print: "b1", keep: "lsof failed", checks: 0 };
	const finders = [async () => [item("/w/a", ps), item("/w/b", lsof)]];
	await slowPass({ finders, cache, openFiles: async () => [] });
	assert.deepEqual(Object.keys(cache.data.verdicts), []);
	const two = await slowPass({ finders, cache, openFiles: async () => [] });
	assert.deepEqual([two.cached, two.checked, ps.checks, lsof.checks], [0, 2, 2, 2]);
});

test("slow-transient-cached: a transient keep an older engine cached is asked again and dropped", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	cache.data.verdicts["/w/a"] = { print: "a1", keep: "session records unreadable", at: 1 };
	const state = { print: "a1", keep: "session records unreadable", checks: 0 };
	const r = await slowPass({ finders: [async () => [item("/w/a", state)]], cache, openFiles: async () => [] });
	assert.deepEqual([r.cached, r.checked, state.checks], [0, 1, 1]);
	assert.deepEqual(cache.data.verdicts, {});
});

test("cache-chunks: a cache of more verdicts than one written piece reads back whole, a gone item's verdict with it", () => {
	const dir = mkdtempSync(join(tmpdir(), "c-"));
	const cache = openCache(dir);
	for (let i = 0; i < 2500; i++) {
		const path = join(dir, `f${i}`);
		mkdirSync(path);
		cache.data.verdicts[path] = { print: `p${i}`, keep: 'a "quoted" reason', at: i };
	}
	cache.data.verdicts[join(dir, "gone")] = { print: "g", keep: "uncommitted files" };
	cache.data.seen = { s: { cwd: "/w" } };
	cache.save();
	const back = openCache(dir).data;
	// No path is looked up at save: a gone item's verdict goes at the next whole walk (slow-cache-bounded).
	assert.equal(Object.keys(back.verdicts).length, 2501);
	assert.deepEqual(back.verdicts[join(dir, "f1999")], { print: "p1999", keep: 'a "quoted" reason', at: 1999 });
	assert.deepEqual(back.seen, { s: { cwd: "/w" } });
});

test("verdict-in-a-walk: the verdict is written on time while a walk that never waits runs", async () => {
	const wrote = [];
	const items = Array.from({ length: 250 }, (_, i) => ({
		path: `/walk/${i}`,
		print: () => null,
		check: () => {
			for (const t = performance.now(); performance.now() - t < 5; );
			return "kept";
		},
	}));
	const engine = createEngine({
		sample: () => ({ pressure: "normal", cpuPct: 1, freePct: 5 }),
		processes: async () => null,
		onSlow: () => slowPass({ finders: [async () => items], cache: { data: { verdicts: {} } }, openFiles: async () => new Set() }),
		onVerdict: () => wrote.push(performance.now()),
		marks: { ...MARKS, verdictEveryMs: 100 },
	});
	const timer = setInterval(() => engine.tick(), 20);
	engine.tick();
	await engine.settled();
	clearInterval(timer);
	const gaps = wrote.slice(1).map((t, i) => t - wrote[i]);
	assert.ok(wrote.length >= 5, `${wrote.length} writes`);
	assert.ok(Math.max(...gaps) < 1000, `longest gap ${Math.max(...gaps)} ms`);
});

test("slow-cache-bounded: a whole walk keeps only the kept verdicts of the candidates it saw; a cut walk drops none", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	cache.data.verdicts["/w/old"] = { print: "o1", keep: "uncommitted files", at: 1 };
	const kept = { print: "a1", keep: "uncommitted files", checks: 0 };
	const cut = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles: async () => [], stopped: () => true });
	assert.equal(cut.stopped, true);
	assert.deepEqual(Object.keys(cache.data.verdicts), ["/w/old"]);
	await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles: async () => [] });
	assert.deepEqual(Object.keys(cache.data.verdicts), ["/w/a"]);
	// The kept verdict seen from the cache stays for the next walk.
	const again = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles: async () => [] });
	assert.deepEqual([again.cached, kept.checks, Object.keys(cache.data.verdicts).length], [1, 1, 1]);
});

test("slow-passing-keeps: a live owner's keep and, without a look, a recent change's keep are never cached", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const owner = { print: "o1", checks: 0 };
	const recent = { print: "r1", checks: 0 };
	const finders = [async () => [{ path: "/w/o", print: () => owner.print, check: async () => (owner.checks++, { keep: "its owner is alive: running", question: 2 }) }, { path: "/w/r", print: () => recent.print, check: async () => (recent.checks++, { keep: "changed too recently", question: 7 }) }]];
	await slowPass({ finders, cache, openFiles: async () => [] });
	const again = await slowPass({ finders, cache, openFiles: async () => [] });
	assert.deepEqual([again.cached, owner.checks, recent.checks], [0, 2, 2]);
	assert.deepEqual(cache.data.verdicts, {});
});

test("slow-aging-keep: with a look, a recent change's keep is cached for a while; once its time is up it is asked again, and open files are read only when it may go", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const look = lookPrint({});
	const recent = { print: "r1", checks: 0, keep: { keep: "changed too recently", question: 7 } };
	const finders = [async () => [{ path: "/w/r", rule: "no-rule-folder", print: () => recent.print, check: async () => (recent.checks++, recent.keep) }]];
	let lists = 0;
	const openFiles = async () => (lists++, []);
	const now = 1_000_000;
	await slowPass({ finders, cache, openFiles, look, now });
	const until = agingUntil("/w/r", now);
	assert.ok(until >= now + AGING_MS / 2 && until <= now + AGING_MS, String(until - now));
	assert.deepEqual(cache.data.verdicts["/w/r"], [0, until]);
	// Before its time: kept from the cache, with no check and no open-file list, even once the item changed.
	recent.print = "r2";
	const seen = [];
	const two = await slowPass({ finders, cache, openFiles, look, now: until - 1, onSeen: (i, v) => seen.push(v) });
	assert.deepEqual([two.cached, two.checked, recent.checks, lists], [1, 0, 1, 0]);
	assert.deepEqual(seen, [{ keep: "changed too recently", question: 7 }]);
	// Its time is up and it is still recent: asked again with no open-file list, and cached for another while.
	const three = await slowPass({ finders, cache, openFiles, look, now: until });
	assert.deepEqual([three.cached, three.checked, recent.checks, lists], [0, 1, 2, 0]);
	assert.deepEqual(cache.data.verdicts["/w/r"], [0, agingUntil("/w/r", until)]);
	// Once it may go, the open files are read, after it was found.
	recent.keep = null;
	const four = await slowPass({ finders, cache, openFiles, look, now: until * 2 });
	assert.deepEqual([four.checked, recent.checks, lists, four.goes.map((i) => i.path)], [1, 3, 1, ["/w/r"]]);
	assert.deepEqual(cache.data.verdicts, {});
});

test("slow-aging-lift: a recent change's keep that names when it can lift is held until then, not asked again every while", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const look = lookPrint({});
	const now = 1_000_000;
	const liftsAt = now + 7 * 24 * 60 * 60 * 1000;
	const recent = { checks: 0 };
	const keep = (n) => ({ keep: "no owner is known, and it changed lately", question: 7, liftsAt: n });
	// Two folders that lift at different times share one look keep: the time is held beside it, not in it.
	const finders = [async () => ["/w/a", "/w/b"].map((path, i) => ({ path, rule: "no-rule-folder", print: () => "p", check: async () => (recent.checks++, keep(liftsAt + i)) }))];
	const seen = [];
	await slowPass({ finders, cache, openFiles: async () => [], look, now, onSeen: (i, v) => seen.push(v) });
	assert.deepEqual(cache.data.verdicts, { "/w/a": [0, liftsAt], "/w/b": [0, liftsAt + 1] });
	assert.deepEqual(cache.data.keeps.map((k) => k.verdict), [{ keep: "no owner is known, and it changed lately", question: 7 }]);
	assert.deepEqual(seen[0], { keep: "no owner is known, and it changed lately", question: 7 });
	// A day later, long past the while of AGING_MS: still kept from the cache, with no check.
	const later = await slowPass({ finders, cache, openFiles: async () => [], look, now: now + 24 * 60 * 60 * 1000 });
	assert.deepEqual([later.cached, recent.checks], [2, 2]);
	// At its time it is asked again.
	const lifted = await slowPass({ finders, cache, openFiles: async () => [], look, now: liftsAt });
	assert.deepEqual([lifted.cached, recent.checks], [1, 3]);
});

const UNREAD = "its owner cannot be read: session records unreadable";
// An item that counts how often its print is read.
const printed = (path, state, rule) => ({ path, rule, print: () => (state.prints = (state.prints ?? 0) + 1, state.print), check: async () => (state.checks++, state.keep) });

test("slow-look-keep: a keep only the look decides is cached with the look's print, and reused without the item's print while it holds", async () => {
	const dir = mkdtempSync(join(tmpdir(), "c-"));
	let cache = openCache(dir);
	const a = { print: "a1", keep: UNREAD, checks: 0 };
	const finders = [async () => [printed("/w/a", a, "no-rule-folder")]];
	const look = lookPrint({});
	let lists = 0;
	const openFiles = async () => (lists++, []);
	await slowPass({ finders, cache, openFiles, look });
	assert.equal(typeof cache.data.verdicts["/w/a"], "number");
	cache.save();
	// After a restart: the same look keeps it with no check, no print read and no open-file list, even once it changed.
	cache = openCache(dir);
	a.prints = 0;
	a.print = "a2";
	const seen = [];
	const two = await slowPass({ finders, cache, openFiles, look, onSeen: (i, v) => seen.push(v) });
	assert.deepEqual([two.cached, two.checked, a.checks, a.prints, lists], [1, 0, 1, 0, 0]);
	assert.deepEqual(seen, [{ keep: UNREAD }]);
	// The session records can be read now: the look's print changes and the item is asked again.
	const three = await slowPass({ finders, cache, openFiles, look: lookPrint({ owners: [] }) });
	assert.deepEqual([three.cached, three.checked, a.checks], [0, 1, 2]);
	// With no look given, no look keep is cached.
	const plain = openCache(mkdtempSync(join(tmpdir(), "c-")));
	await slowPass({ finders, cache: plain, openFiles });
	assert.deepEqual(plain.data.verdicts, {});
});

test("slow-look-keep-rule: one rule's look keep never answers for another rule that finds the same folder", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const look = lookPrint({});
	const backstop = { print: "t1", keep: UNREAD, checks: 0 };
	await slowPass({ finders: [async () => [printed("/t/x", backstop, "no-rule-folder")]], cache, openFiles: async () => [], look });
	// The next walk temp-entries finds the folder: its own check runs, and it may go.
	const temp = { print: "t1", keep: null, checks: 0 };
	const r = await slowPass({ finders: [async () => [printed("/t/x", temp, "temp-entries")]], cache, openFiles: async () => [], look });
	assert.deepEqual([r.cached, temp.checks, r.goes.map((i) => i.path)], [0, 1, ["/t/x"]]);
});

test("slow-look-keep-rules-change: a change to the rules changes the look's print", () => {
	assert.equal(lookPrint({}, [["no-rule-folder", true, "session"]]), lookPrint({}, [["no-rule-folder", true, "session"]]));
	assert.notEqual(lookPrint({}, [["no-rule-folder", true, "session"]]), lookPrint({}, [["no-rule-folder", false, "session"]]));
	assert.notEqual(lookPrint({ procs: [] }), lookPrint({ procs: null }));
});

test("slow-look-keep-cut: a cut walk keeps the look keeps it found; the next whole walk numbers them again", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const look = lookPrint({});
	const old = lookPrint({ owners: [] });
	const a = { print: "a1", keep: UNREAD, checks: 0 };
	const b = { print: "b1", keep: "its owner cannot be read: the process list is unknown", checks: 0 };
	// An entry of an older look is first in the list, so the next keeps get numbers after it.
	await slowPass({ finders: [async () => [printed("/w/old", { print: "o", keep: UNREAD, checks: 0 }, "r")]], cache, openFiles: async () => [], look: old });
	let n = 0;
	const cut = await slowPass({ finders: [async () => [printed("/w/a", a, "r"), printed("/w/b", b, "r")]], cache, openFiles: async () => [], look, stopped: () => n++ >= 1 });
	assert.equal(cut.stopped, true);
	assert.deepEqual(Object.keys(cache.data.verdicts).sort(), ["/w/a", "/w/old"]);
	const whole = await slowPass({ finders: [async () => [printed("/w/a", a, "r"), printed("/w/b", b, "r")]], cache, openFiles: async () => [], look });
	assert.deepEqual([whole.cached, whole.checked, a.checks, b.checks], [1, 1, 1, 1]);
	assert.deepEqual(cache.data.verdicts, { "/w/a": 0, "/w/b": 1 });
	assert.deepEqual(cache.data.keeps.map((k) => k.verdict.keep), [UNREAD, b.keep]);
});

// The engine's memory over such walks is test/engine-memory.test.mjs's: it runs with the engine's node options.
test("slow-75000: a repeat walk of 75,000 unchanged folders takes under 5 seconds and asks open files only of what changed or may go", async (t) => {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "walk-")));
	const COUNT = 75_000;
	for (let i = 0; i < COUNT; i++) mkdirSync(join(root, `of-test-${i.toString(36)}`));
	const dir = mkdtempSync(join(tmpdir(), "c-"));
	try {
		// The engine's walk: no rule matches these folders, so the judge's backstop sees them, and the look has no session records.
		const walk = async (cache, extra = []) => {
			const finders = [...folderFinders({ rules: new Map() }, { ctx: { backstopRoots: [root] }, look: () => ({ procs: [] }) }), async () => extra];
			const t0 = performance.now();
			const r = await slowPass({ finders, cache, openFiles: async () => [], look: lookPrint({ procs: [] }) });
			cache.save();
			return { ...r, ms: performance.now() - t0 };
		};
		const one = await walk(openCache(dir));
		assert.deepEqual([one.candidates, one.checked, one.goes.length], [COUNT, COUNT, 0]);
		// After a restart, with one folder changed inside, one item of a rule that changed and one that may go.
		mkdirSync(join(root, "of-test-0", "new"));
		const changed = { print: "c2", keep: "uncommitted files", checks: 0 };
		const free = { print: null, keep: null, checks: 0 };
		const two = await walk(openCache(dir), [item("/w/changed", changed), item("/w/free", free)]);
		assert.deepEqual([two.candidates, two.cached, two.checked], [COUNT + 2, COUNT, 2]);
		assert.deepEqual(two.goes.map((i) => i.path), ["/w/free"]);
		t.diagnostic(`walks: ${Math.round(one.ms)} ms, then ${Math.round(two.ms)} ms`);
		assert.ok(two.ms < 5000, `the second walk took ${Math.round(two.ms)} ms`);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});

test("slow-look-low-space: low space is no part of the look's print, and an older engine's print for low space can still be made", () => {
	assert.equal(lookPrint({ owners: [] }), lookPrint({ owners: [], lowSpace: true }));
	assert.notEqual(lookPrint({ owners: [] }), lookPrint({ owners: [] }, null, true));
});

test("slow-low-crossing: when free disk crosses the low mark, only the keeps low space can lift are asked again; the others are reused", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const look = lookPrint({});
	const DAY = 24 * 60 * 60 * 1000;
	const now = 100 * DAY;
	const BACKSTOP = { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 };
	const asked = {};
	const folder = (name, rule, verdict) => ({ path: `/w/${name}`, rule, print: () => "p", check: async () => ((asked[name] = (asked[name] ?? 0) + 1), verdict(name)) });
	// The judge names when a backstop keep lifts, and when low space would lift it: a change `age` old, 7 idle days, 1 under low space.
	const backstop = (age, low) => () => ({ ...BACKSTOP, liftsAt: now - age + (low ? 1 : 7) * DAY, liftsAtLow: now - age + DAY });
	let low = false;
	const finders = [
		async () => [
			// Changed an hour ago: low space lifts it only in 23 hours, so it holds through the crossing.
			...Array.from({ length: 500 }, (_, i) => folder(`young-${i}`, "no-rule-folder", backstop(60 * 60_000, low))),
			// Changed 2 days ago: low space lifts it now, so it is asked again when space turns low.
			folder("old", "no-rule-folder", backstop(2 * DAY, low)),
			folder("cache", "dev-caches", () => (low ? { keep: "uncommitted files", question: 4 } : "space is not low")),
			folder("build", "builds", () => (low ? {} : { keep: "it can be rebuilt, and space is not low", question: 8 })),
			folder("temp", "temp-entries", () => "changed too recently"),
			folder("unread", "scratch", () => "its owner cannot be read: session records unreadable"),
			folder("open", "scratch", () => ({ keep: "a lock is held inside", question: 3 })),
			folder("own", "worktrees", () => ({ keep: "uncommitted files", question: 4 })),
		],
	];
	const walk = (at) => slowPass({ finders, cache, openFiles: async () => [], look, now: at, lowSpace: low });
	const room = await walk(now);
	assert.deepEqual([room.candidates, room.checked, room.goes.length], [507, 507, 0]);
	const warm = await walk(now + 1000);
	assert.deepEqual([warm.cached, warm.checked], [507, 0]);
	// Space turns low: the keeps low space can lift are asked again, and one of them lets its folder go.
	low = true;
	const turned = await walk(now + 2000);
	assert.deepEqual([turned.cached, turned.checked, turned.goes.map((i) => i.path)], [503, 4, ["/w/build"]]);
	assert.deepEqual([asked.old, asked.cache, asked.build, asked.temp, asked["young-0"], asked.unread, asked.open, asked.own], [2, 2, 2, 2, 1, 1, 1, 1]);
	// A young folder is asked again once low space can lift its keep: a day after its change, not 7.
	const day = await walk(now + DAY);
	assert.equal(asked["young-0"], 2);
	assert.ok(day.checked >= 500, String(day.checked));
	// Space has room again: every keep found under low space holds, and nothing is asked for the crossing.
	low = false;
	const before = { ...asked };
	const back = await walk(now + DAY + 1000);
	assert.deepEqual([back.checked - 1, asked.old, asked.temp, asked["young-0"]], [0, before.old, before.temp, before["young-0"]]);
	assert.equal(asked.build, before.build + 1, "what may go is never cached");
});

test("slow-low-crossing-older: keeps an older engine cached under its low-space print, and its backstop keeps of unruled folders, hold through a crossing", async () => {
	const DAY = 24 * 60 * 60 * 1000;
	const now = 100 * DAY;
	const BACKSTOP = { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 };
	const state = { checks: 0 };
	const finders = [async () => [{ path: "/w/a", rule: "no-rule-folder", print: () => "p", check: async () => (state.checks++, { ...BACKSTOP }) }, { path: "/w/b", rule: "temp-entries", print: () => "p", check: async () => (state.checks++, "changed too recently") }]];
	const look = lookPrint({});
	const lowLook = lookPrint({}, null, true);
	// Found with room by an engine that noted no low-space time: a 7-day hold from a change an hour ago.
	const roomy = openCache(mkdtempSync(join(tmpdir(), "c-")));
	roomy.data.keeps = [{ look, rule: "no-rule-folder", verdict: BACKSTOP }];
	roomy.data.verdicts["/w/a"] = [0, now - 60 * 60_000 + 7 * DAY];
	const one = await slowPass({ finders, cache: roomy, openFiles: async () => [], look, lowLook, now, lowSpace: true });
	assert.deepEqual([one.cached, one.checked], [1, 1]);
	// Found under low space by that engine: the same keeps hold whether space is low or not.
	for (const lowSpace of [true, false]) {
		const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
		cache.data.keeps = [{ look: lowLook, rule: "no-rule-folder", verdict: BACKSTOP }, { look: lowLook, rule: "temp-entries", verdict: { keep: "changed too recently" } }];
		cache.data.verdicts["/w/a"] = [0, now + 60_000];
		cache.data.verdicts["/w/b"] = [1, now + 60_000];
		const r = await slowPass({ finders, cache, openFiles: async () => [], look, lowLook, now, lowSpace });
		assert.deepEqual([r.cached, r.checked], [2, 0]);
	}
});

test("slow-spent: a walk whose time is up asks no further candidate and hands nothing more over; it reuses what is cached and counts the rest", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const kept = { print: "k", keep: "uncommitted files", checks: 0 };
	const free = Array.from({ length: 6 }, () => ({ print: "f", keep: null, checks: 0 }));
	const finders = [async () => [item("/w/kept", kept), ...free.map((f, i) => item(`/w/free-${i}`, f))]];
	await slowPass({ finders: [async () => [item("/w/kept", kept)]], cache, openFiles: async () => [] });
	// Time is up once 3 folders that may go were asked: they wait with the 3 not asked.
	const handed = [];
	const r = await slowPass({ finders, cache, openFiles: async () => [], spent: () => free.filter((f) => f.checks).length >= 3, onRule: (batch) => void handed.push(...batch) });
	assert.deepEqual([r.candidates, r.cached, r.checked, r.left, handed.length], [7, 1, 3, 6, 0]);
	assert.deepEqual(free.map((f) => f.checks), [1, 1, 1, 0, 0, 0]);
	// The walk after it, with no limit, asks them all and lets them go.
	const all = await slowPass({ finders, cache, openFiles: async () => [], onRule: (batch) => void handed.push(...batch) });
	assert.deepEqual([all.cached, all.checked, all.left, handed.length], [1, 6, undefined, 6]);
	// The canary's rule (`alone`) has no time limit: its folders are judged and handed over though the time is up.
	const canaries = Object.assign(async () => [item("/w/canary", { print: "c", keep: null, checks: 0 })], { rule: "canary", alone: true });
	const got = [];
	const late = await slowPass({ finders: [canaries, ...finders], cache, openFiles: async () => [], spent: () => true, onRule: (batch) => void got.push(...batch.map((i) => i.path)) });
	assert.deepEqual([late.checked, late.left, got], [1, 6, ["/w/canary"]]);
});

test("slow-over: a pass that is over ends at the next item, cached or not, and the walk after it judges every candidate", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const kept = Array.from({ length: 50_000 }, () => ({ print: "k", keep: "uncommitted files", checks: 0 }));
	const free = { print: "f", keep: null, checks: 0 };
	const all = async () => [...kept.map((k, i) => item(`/w/kept-${i}`, k)), item("/w/free", free)];
	await slowPass({ finders: [all], cache, openFiles: async () => null });
	assert.equal(kept.filter((k) => k.checks === 1).length, 50_000);
	// The pass is over after 1,000 cached candidates: it reads no further item and starts no further rule.
	let seen = 0;
	let later = 0;
	const handed = [];
	const onRule = (batch) => void handed.push(...batch.map((i) => i.path));
	const next = Object.assign(async () => (later++, []), { rule: "later" });
	const pass = await slowPass({ finders: [all, next], cache, openFiles: async () => [], onSeen: () => seen++, over: () => seen >= 1000 && "time", onRule });
	assert.deepEqual([pass.candidates, pass.cached, pass.checked, pass.rest, pass.stopped, later, handed], [1000, 1000, 0, "time", undefined, 0, []]);
	// Nothing is lost: the walk after it reuses every kept verdict, the 49,000 not reached among them, and lets the last go.
	const clear = await slowPass({ finders: [all, next], cache, openFiles: async () => [], onRule });
	assert.deepEqual([clear.candidates, clear.cached, clear.checked, clear.rest, later, handed], [50_001, 50_000, 1, undefined, 1, ["/w/free"]]);
	// The canary's rule (`alone`) is judged though the pass is over; the rules after it are not started.
	const canaries = Object.assign(async () => [item("/w/canary", { print: "c", keep: null, checks: 0 })], { rule: "canary", alone: true });
	const got = [];
	const hot = await slowPass({ finders: [canaries, all], cache, openFiles: async () => [], over: () => "memory hot", onRule: (batch) => void got.push(...batch.map((i) => i.path)) });
	assert.deepEqual([hot.candidates, hot.rest, got], [1, "memory hot", ["/w/canary"]]);
});

test("slow-carry: a walk whose time is up asks to go on, once, with its counts and stages so far; told yes it leaves nothing and reads each candidate once", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const kept = { print: "k", keep: "uncommitted files", checks: 0 };
	const free = Array.from({ length: 6 }, () => ({ print: "f", keep: null, checks: 0 }));
	let finds = 0;
	const finders = [Object.assign(async () => (finds++, [item("/w/kept", kept), ...free.map((f, i) => item(`/w/free-${i}`, f))]), { rule: "frees" })];
	// Time is up once 3 folders that may go were asked, until the walk is told to go on.
	const sofar = [];
	const handed = [];
	const spent = () => sofar.length === 0 && free.filter((f) => f.checks).length >= 3;
	const r = await slowPass({ finders, cache, openFiles: async () => [], spent, carry: (o) => sofar.push(o) > 0, onRule: (batch) => void handed.push(...batch) });
	assert.equal(sofar.length, 1);
	const { stages, ...counts } = sofar[0];
	assert.deepEqual(counts, { candidates: 5, cached: 0, checked: 4 });
	assert.deepEqual(Object.keys(stages).sort(), ["act", "open", "rules", "wait"]);
	assert.deepEqual([r.candidates, r.checked, r.left, r.rest, handed.length, finds], [7, 7, undefined, undefined, 6, 1]);
	assert.deepEqual(free.map((f) => f.checks), [1, 1, 1, 1, 1, 1]);
	// A pass that is over (`over`) asks the same way, and a no ends it as before.
	const again = [];
	let seen = 0;
	const over = () => again.length === 0 && seen >= 1 && "time";
	const later = Object.assign(async () => [item("/w/later", { print: "l", keep: "uncommitted files", checks: 0 })], { rule: "later" });
	const on = await slowPass({ finders: [...finders, later], cache, openFiles: async () => [], onSeen: () => seen++, over, carry: (o) => again.push(o) > 0, onRule: () => {} });
	assert.deepEqual([again.length, again[0].candidates, on.candidates, on.rest], [1, 1, 8, undefined]);
	const no = await slowPass({ finders, cache, openFiles: async () => [], over: () => "time", carry: () => false, onRule: () => {} });
	assert.deepEqual([no.candidates, no.rest], [0, "time"]);
});

test("slow-going-max: a rule that lets thousands go hands them over a thousand at a time, each after a fresh open-file list", async () => {
	// `handEveryMs` 0: each rule hands over at its end, as a walk of minutes does.
	const cache = { data: { verdicts: {} }, save() {} };
	const free = { print: "x", keep: null, checks: 0 };
	const many = Array.from({ length: 2500 }, (_, i) => item(`/w/many-${i}`, free));
	let lists = 0;
	const batches = [];
	const r = await slowPass({ finders: [async () => many, async () => [item("/w/last", free)]], cache, openFiles: async () => (lists++, []), onRule: async (batch, n) => batches.push([n, batch.length]), handEveryMs: 0 });
	assert.deepEqual(batches, [[0, GOING_MAX], [0, GOING_MAX], [0, 500], [1, 1]]);
	assert.equal(GOING_MAX, 1000);
	// With `onRule` the walk keeps none of what went: each batch was handed over.
	assert.deepEqual(r.goes, []);
	assert.equal(r.candidates, 2501);
	// One list for each batch, read after its items were found, and none before.
	assert.equal(lists, 4);
});

test("slow-restart-keeps-cache: a walk cut by a stop and saved keeps every verdict it had, and the next engine's walk reuses them", async () => {
	const dir = mkdtempSync(join(tmpdir(), "c-"));
	const states = Array.from({ length: 3000 }, (_, i) => ({ print: `p${i}`, keep: "uncommitted files", checks: 0 }));
	const finders = [async () => states.map((s, i) => item(`/w/${i}`, s))];
	const first = openCache(dir);
	await slowPass({ finders, cache: first, openFiles: async () => [] });
	// The second walk is stopped two thirds of the way, and the stop saves the cache (src/daemon.mjs).
	let seen = 0;
	const cut = await slowPass({ finders, cache: first, openFiles: async () => [], onSeen: () => seen++, stopped: () => seen >= 2000 });
	assert.equal(cut.stopped, true);
	first.save();
	const after = await slowPass({ finders, cache: openCache(dir), openFiles: async () => [] });
	assert.deepEqual([after.cached, after.checked], [3000, 0]);
	assert.ok(states.every((s) => s.checks === 1), "each item was judged once, by the first walk");
});

test("cache-walking: a save during a walk writes the verdicts the walk holds apart with the rest, in the verdict lines", async () => {
	const { readFileSync } = await import("node:fs");
	const dir = mkdtempSync(join(tmpdir(), "c-"));
	const cache = openCache(dir);
	for (let i = 0; i < 2500; i++) cache.data.verdicts[`/w/${i}`] = [0, i];
	cache.data.walking = { "/w/seen": [1, 2] };
	cache.data.walkedAt = 5;
	cache.save();
	const [head, ...parts] = readFileSync(join(dir, "cache.json"), "utf8").split("\n").map((l) => JSON.parse(l));
	assert.equal(head.walking, undefined);
	assert.equal(parts.reduce((n, part) => n + Object.values(part).reduce((m, names) => m + Object.keys(names).length, 0), 0), 2501);
	const again = openCache(dir).data;
	assert.deepEqual([again.walkedAt, again.verdicts["/w/2499"], again.verdicts["/w/seen"]], [5, [0, 2499], [1, 2]]);
});

test("slow-part-walk: a walk of some rules only keeps the cached verdicts of every other rule's candidates", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const a = { print: "a1", keep: "uncommitted files", checks: 0 };
	const b = { print: "b1", keep: "uncommitted files", checks: 0 };
	const now = 1_000_000;
	await slowPass({ finders: [async () => [item("/w/a", a)], async () => [item("/w/b", b)]], cache, now });
	// A session end's walk asks only the first rule: /w/b's verdict stays, so the next whole walk reads nothing of it.
	const part = await slowPass({ finders: [async () => [item("/w/a", a)]], cache, now, part: true });
	assert.deepEqual([part.candidates, part.cached], [1, 1]);
	const whole = await slowPass({ finders: [async () => [item("/w/a", a)], async () => [item("/w/b", b)]], cache, now });
	assert.deepEqual([whole.cached, whole.checked, b.checks], [2, 0, 1]);
});

test("slow-paced-cpu: one burst before and after: the longest stretch of CPU between rests falls from the whole walk to one slice", async () => {
	const finder = async () => Array.from({ length: 20000 }, (_, i) => item(`/w/${i}`, { print: "p", keep: "uncommitted files", checks: 0 }));
	const burst = async (rest) => {
		// Main-thread CPU only: process.cpuUsage() also counts GC and libuv worker threads.
		// process.threadCpuUsage() needs Node 23.9+; engines allows 22, so fall back to the process-wide count there.
		const cpu = typeof process.threadCpuUsage === "function" ? (prev) => process.threadCpuUsage(prev) : (prev) => process.cpuUsage(prev);
		let from = cpu();
		let longest = 0;
		const spent = () => {
			const c = cpu(from);
			return (c.user + c.system) / 1000;
		};
		const pause = rest && (async () => {
			longest = Math.max(longest, spent());
			await new Promise((r) => setTimeout(r, 1));
			from = process.cpuUsage();
		});
		await slowPass({ finders: [finder], cache: openCache(mkdtempSync(join(tmpdir(), "c-"))), sliceMs: 5, pause });
		longest = Math.max(longest, spent());
		return longest;
	};
	// One throwaway walk first, so the code is warm for both measured walks.
	await burst(false);
	const before = await burst(false);
	const after = await burst(true);
	console.log(`burst before: ${Math.round(before)} ms of CPU in one stretch; after: ${Math.round(after)} ms in the longest stretch between rests`);
	// A walk with no pause given never rests: its one stretch is the whole walk, far over the bound below.
	// A paced walk rests each slice: its longest stretch stays within a small multiple of the slice plus one item's cost.
	const bound = 4 * 5 + 10;
	assert.ok(before > bound, `the unpaced walk is one stretch of ${before} ms, too short to tell pacing from none`);
	assert.ok(after < bound, `the paced walk's longest stretch was ${after} ms, over ${bound} ms`);
});
