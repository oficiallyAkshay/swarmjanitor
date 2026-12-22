// One slow-loop walk: open files are read only for candidates, and a kept verdict holds until its item changes.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { slowPass } from "../src/slow.mjs";

const item = (path, state) => ({ path, print: () => state.print, check: async () => (state.checks++, state.keep) });

test("slow-open-files: no candidate means no open-file pass", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	let lists = 0;
	const r = await slowPass({ finders: [async () => []], cache, openFiles: async () => (lists++, []) });
	assert.equal(lists, 0);
	assert.deepEqual(r, { goes: [], candidates: 0, cached: 0, checked: 0 });
});

test("slow-kept-cache: a kept verdict is reused until its item changes; an open item is not cached", async () => {
	const cache = openCache(mkdtempSync(join(tmpdir(), "c-")));
	const kept = { print: "a1", keep: "uncommitted files", checks: 0 };
	const open = { print: "b1", keep: null, checks: 0 };
	const free = { print: "c1", keep: null, checks: 0 };
	let lists = 0;
	const openFiles = async () => (lists++, ["/w/b/file"]);
	const finders = [async () => [item("/w/a", kept), item("/w/b", open)], async () => [item("/w/c", free)]];
	const one = await slowPass({ finders, cache, openFiles });
	assert.deepEqual(one.goes.map((i) => i.path), ["/w/c"]);
	assert.deepEqual([one.candidates, one.cached, one.checked, lists, kept.checks, open.checks], [3, 0, 3, 1, 1, 0]);

	// Same prints: /w/a is kept from the cache; /w/b is asked again, as being open ends on its own.
	const two = await slowPass({ finders, cache, openFiles });
	assert.deepEqual([two.cached, two.checked, kept.checks], [1, 2, 1]);

	// Only /w/a left, unchanged: no open-file pass at all.
	const three = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles });
	assert.deepEqual([three.cached, three.checked, lists], [1, 0, 2]);

	// /w/a changed: checked again.
	kept.print = "a2";
	kept.keep = null;
	const four = await slowPass({ finders: [async () => [item("/w/a", kept)]], cache, openFiles });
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
