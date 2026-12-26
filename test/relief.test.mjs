// Each run removes all waste, largest first, hot or cool; under pressure it then removes rebuildable things, largest
// first, until the pressure has stayed under its mark for 1 minute; paused work resumes when cool; anything that comes
// back within 10 minutes of being ended (a folder grown back to half its size) is respawning and only named for a day.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { RELIEF, coolMark, createRelief } from "../src/relief.mjs";

const clock = (t = 1_000_000) => ({ now: () => t, add: (ms) => (t += ms) });
const folder = (path, mb, waste = true) => ({ path, verdict: { bytes: mb * 1048576, waste, act: "remove" } });
const proc = (pid, command, mb, extra = {}) => ({ pid, startKey: `k${pid}`, command, rssKb: mb * 1024, act: "end", waste: true, started: 0, ...extra });

/** A relief whose acts are recorded; every act succeeds. */
function rig({ c = clock(), pressed = () => false, dir } = {}) {
	const done = [];
	const relief = createRelief({
		now: c.now,
		dir,
		act: async (item) => {
			done.push(item.path ?? item.pid);
			if (item.act === "pause") return { paused: true };
			if (item.act === "resume") return { resumed: true };
			return item.path ? { removed: true } : { ended: "stopped" };
		},
	});
	return { c, done, relief, run: (goes, p = pressed) => relief.run(goes, { pressed: p }) };
}

test("waste removed when cool: every piece goes, largest first, with no per-run cap", async () => {
	const { done, run } = rig();
	const goes = Array.from({ length: 40 }, (_, i) => folder(`/t/w${i}`, i + 1));
	const r = await run(goes);
	assert.equal(done.length, 40);
	assert.deepEqual(done.slice(0, 3), ["/t/w39", "/t/w38", "/t/w37"]);
	assert.equal(r.acted, 40);
});

test("rebuildables kept when cool, removed largest first when hot, until 1 minute back under the cool mark", async () => {
	const cool = rig();
	const goes = [folder("/t/cache-small", 5, false), folder("/t/waste", 1), folder("/t/cache-big", 50, false)];
	const kept = await cool.run(goes);
	assert.deepEqual(cool.done, ["/t/waste"]);
	assert.deepEqual(kept.left, ["/t/cache-big", "/t/cache-small"]);

	// Hot: the pressure clears after the first rebuildable, but counts for 1 minute more.
	const c = clock();
	const mark = coolMark({ now: c.now });
	mark.update(true);
	const hot = rig({ c });
	const many = [folder("/t/r1", 10, false), folder("/t/r2", 30, false), folder("/t/r3", 20, false), folder("/t/w", 1)];
	let n = 0;
	const r = await hot.run(many, () => {
		if (n++ === 1) {
			mark.update(false);
			c.add(RELIEF.coolHoldMs - 1);
		}
		return mark.pressed();
	});
	assert.deepEqual(hot.done, ["/t/w", "/t/r2", "/t/r3", "/t/r1"]);
	assert.deepEqual(r.left, []);

	// Once 1 minute back under has passed, the rest stays.
	c.add(1);
	assert.equal(mark.pressed(), false);
	const after = rig({ c });
	assert.deepEqual((await after.run([folder("/t/r4", 9, false)], () => mark.pressed())).left, ["/t/r4"]);
});

test("cool mark: pressure counts until it has stayed under for 1 minute", () => {
	const c = clock();
	const mark = coolMark({ now: c.now });
	assert.equal(mark.pressed(), false);
	mark.update(true);
	assert.equal(mark.pressed(), true);
	mark.update(false);
	c.add(59_999);
	assert.equal(mark.pressed(), true);
	mark.update(false);
	c.add(1);
	assert.equal(mark.pressed(), false);
});

test("a respawning process is named only: back within 10 minutes of being ended, it is never ended again", async () => {
	const { c, done, relief, run } = rig();
	await run([proc(10, "/opt/tool/server --port 9", 100)]);
	assert.deepEqual(done, [10]);

	// It comes back 2 minutes later as a new process with the same command.
	c.add(2 * 60_000);
	relief.observe({ processes: [proc(11, "/opt/tool/server --port 9", 100, { started: c.now() })] });
	c.add(60 * 60_000);
	const r = await run([proc(11, "/opt/tool/server --port 9", 100, { started: c.now() - 60 * 60_000 })]);
	assert.deepEqual(done, [10]);
	assert.deepEqual(r.named, ["/opt/tool/server --port 9"]);

	// The same command is not ended a second time in the day, whenever it came back, and its memory is not counted again.
	const other = rig();
	await other.run([proc(20, "/opt/a", 1), proc(30, "/opt/b", 1)]);
	other.relief.observe({ processes: [proc(21, "/opt/a", 1, { started: 0 })] });
	other.c.add(RELIEF.respawnMs + 1000);
	other.relief.observe({ processes: [proc(31, "/opt/b", 1, { started: other.c.now() })] });
	await other.run([proc(21, "/opt/a", 1), proc(31, "/opt/b", 1)]);
	assert.deepEqual(other.done, [20, 30]);
	other.c.add(RELIEF.respawnHoldMs);
	await other.run([proc(22, "/opt/a", 1)]);
	assert.deepEqual(other.done, [20, 30, 22]);
});

test("a removed folder that grows back to half its size within 10 minutes is named only, until the owner clears it", async () => {
	const root = mkdtempSync(join(tmpdir(), "relief-"));
	const path = join(root, "build-out");
	const { c, done, relief, run } = rig();
	await run([folder(path, 3)]);
	mkdirSync(path);
	writeFileSync(join(path, "blob"), Buffer.alloc(2 * 1048576, 1));
	c.add(60_000);
	relief.observe({ processes: [] });
	const r = await run([folder(path, 3)]);
	assert.deepEqual(done, [path]);
	assert.deepEqual(r.named, [path]);

	// A day later it is still kept: a folder that came back is not removed again.
	c.add(RELIEF.respawnHoldMs * 3);
	const later = await run([folder(path, 3)]);
	assert.deepEqual(done, [path]);
	assert.deepEqual(later.named, [path]);
});

test("a folder removed, made again, and judged again on a second pass is kept; the owner clears it from the list", async () => {
	const dir = mkdtempSync(join(tmpdir(), "relief-kept-"));
	const path = join(dir, "runs", "finished-run");
	const { c, done, relief, run } = rig({ dir });
	await run([folder(path, 5)]);
	mkdirSync(path, { recursive: true });
	c.add(48_000);
	relief.observe({ processes: [] });
	// Second pass, and a pass after an engine restart: the folder stays.
	assert.deepEqual((await run([folder(path, 5)])).named, [path]);
	c.add(RELIEF.respawnHoldMs * 2);
	const restarted = rig({ dir });
	assert.deepEqual((await restarted.run([folder(path, 5)])).named, [path]);
	assert.deepEqual(done, [path]);
	assert.deepEqual(restarted.done, []);
	// Only the owner takes it out of the list.
	writeFileSync(join(dir, "respawning.json"), "[]");
	const cleared = rig({ dir });
	assert.deepEqual((await cleared.run([folder(path, 5)])).named, []);
	assert.deepEqual(cleared.done, [path]);
});

test("relief-respawn-small: a folder made again small within 10 minutes of its removal came back, and is kept", async () => {
	const dir = mkdtempSync(join(tmpdir(), "relief-small-"));
	const path = join(dir, "_cacache");
	const { c, done, relief, run } = rig({ dir });
	await run([folder(path, 800)]);
	// The next npm run makes the folder again with an index file in it.
	mkdirSync(path);
	writeFileSync(join(path, "index"), "x".repeat(4096));
	c.add(30_000);
	relief.observe({ processes: [] });
	const r = await run([folder(path, 800)]);
	assert.deepEqual(r.named, [path]);
	assert.deepEqual(done, [path]);
	c.add(RELIEF.respawnHoldMs * 3);
	await run([folder(path, 800)]);
	assert.deepEqual(done, [path]);

	// A list an older engine wrote, bare names only, marked such caches for good: it is dropped.
	writeFileSync(join(dir, "respawning.json"), JSON.stringify([path, "/opt/tool --serve"]));
	const fresh = rig({ dir });
	assert.deepEqual((await fresh.run([folder(path, 800)])).named, []);
	assert.deepEqual(fresh.done, [path]);
});

test("paused work resumes when cool, and the paused list outlives a restart", async () => {
	const dir = mkdtempSync(join(tmpdir(), "relief-paused-"));
	const { done, relief, run } = rig({ dir });
	await run([proc(40, "/opt/agent", 10, { act: "pause" })]);
	assert.deepEqual(JSON.parse(readFileSync(join(dir, "paused.json"), "utf8")).map((p) => p.pid), [40]);
	await relief.resume(() => true);
	assert.deepEqual(done, [40]);
	await relief.resume(() => false);
	assert.deepEqual(done, [40, 40]);
	assert.deepEqual(JSON.parse(readFileSync(join(dir, "paused.json"), "utf8")), []);

	// A start after a crash resumes what the last engine left paused.
	const before = rig({ dir });
	await before.run([proc(41, "/opt/agent", 10, { act: "pause" })]);
	const fresh = rig({ dir });
	await fresh.relief.resume(() => false);
	assert.deepEqual(fresh.done, [41]);
});

test("slowed work is kept with paused work and resumed when cool, naming what each resume undoes", async () => {
	const dir = mkdtempSync(join(tmpdir(), "relief-slowed-"));
	const seen = [];
	const relief = createRelief({
		dir,
		act: async (item) => {
			seen.push([item.act, item.pid, ...(item.was ? [item.was] : [])]);
			return item.act === "slow" ? { slowed: true } : item.act === "pause" ? { paused: true } : { resumed: true };
		},
	});
	assert.equal((await relief.run([proc(50, "/opt/batch", 10, { act: "slow" }), proc(51, "/opt/other", 5, { act: "slow" })])).acted, 2);
	await relief.run([proc(50, "/opt/batch", 10, { act: "pause" })]);
	assert.deepEqual(JSON.parse(readFileSync(join(dir, "paused.json"), "utf8")).map((p) => [p.pid, p.was]), [[50, ["slow", "pause"]], [51, ["slow"]]]);
	await relief.resume(() => false);
	assert.deepEqual(seen.slice(3), [["resume", 50, ["slow", "pause"]], ["resume", 51, ["slow"]]]);

	// A paused list written before slows were kept resumes its entries as pauses.
	writeFileSync(join(dir, "paused.json"), JSON.stringify([{ pid: 60, startKey: "k60", command: "/opt/old" }]));
	const old = rig({ dir });
	await old.relief.resume(() => false);
	assert.deepEqual(old.done, [60]);
});

test("relief-denied: an act refused for want of permission is only named for a day, across a restart", async () => {
	const dir = mkdtempSync(join(tmpdir(), "denied-"));
	const c = clock();
	const tries = [];
	const lines = [];
	const make = () =>
		createRelief({
			now: c.now,
			dir,
			log: (o) => lines.push(o),
			act: async (item) => {
				tries.push(item.path);
				if (item.path === "/t/root-owned") throw Object.assign(new Error("EACCES: permission denied, unlink '/t/root-owned/f'"), { code: "EACCES" });
				return { removed: true };
			},
		});
	const goes = () => [folder("/t/root-owned", 9), folder("/t/fine", 1)];
	const first = await make().run(goes());
	assert.deepEqual([first.acted, first.named], [1, []]);
	assert.equal(lines[0].class, "relief:EACCES");

	// The next run, and a restarted engine, name it and do not try it again.
	const again = make();
	assert.deepEqual((await again.run(goes())).named, ["/t/root-owned"]);
	assert.deepEqual(tries, ["/t/root-owned", "/t/fine", "/t/fine"]);

	// A day later it is tried once more.
	c.add(RELIEF.deniedMs);
	await again.run(goes());
	assert.deepEqual(tries.slice(3), ["/t/root-owned", "/t/fine"]);
});

test("relief-spent: once the caller's time is up no further act starts, and the waste not acted on is counted", async () => {
	const r = rig();
	const goes = [folder("/t/a", 3), folder("/t/b", 2), folder("/t/c", 1), folder("/t/cache", 9, false)];
	// Time is up once two folders went.
	const out = await r.relief.run(goes, { pressed: () => true, spent: () => r.done.length >= 2 });
	assert.deepEqual(r.done, ["/t/a", "/t/b"]);
	assert.deepEqual(out, { acted: 2, named: [], left: ["/t/cache"], waiting: 1 });
	// With time, the same run acts on all of it, and counts nothing as waiting.
	assert.deepEqual(await r.relief.run(goes, { pressed: () => true }), { acted: 4, named: [], left: [] });
});

test("a command that comes back after it was ended is not ended again that day and frees nothing more", async () => {
	const { c, done, run } = rig();
	await run([proc(40, "/opt/tool/server --port 4", 100)]);
	assert.deepEqual(done, [40]);
	// It is back long after the 10 minutes, as launchd would start it again.
	c.add(RELIEF.respawnMs * 3);
	const r = await run([proc(41, "/opt/tool/server --port 4", 100)]);
	assert.deepEqual(done, [40]);
	assert.deepEqual(r.named, ["/opt/tool/server --port 4"]);
	assert.equal(r.acted, 0);
});

test("an entry found changed since it was judged is not tried again within the hour", async () => {
	const c = clock();
	const tried = [];
	const relief = createRelief({ now: c.now, act: async (item) => (tried.push(item.path), { changed: true }) });
	await relief.run([folder("/t/lock", 1)]);
	await relief.run([folder("/t/lock", 1)]);
	assert.equal(tried.length, 1);
	c.add(RELIEF.changedMs + 1);
	await relief.run([folder("/t/lock", 1)]);
	assert.equal(tried.length, 2);
});
