// The engine's watch: each trigger starts the right loop, and the fast loop starts no program.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { readFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { test } from "node:test";
import { MARKS, cpuSampler, createEngine, diskMeter, ownCpuMs, selfMeter, selfSampler, selfWatch, systemCpu } from "../src/engine.mjs";
import { platform } from "../src/platform/index.mjs";
import { probePath, startProbe } from "../src/probe.mjs";

const cool = { pressure: "normal", cpuPct: 10, freePct: 50 };

/** An engine on a fake clock; `run(seconds, reading)` ticks once a second and returns the loops started, in order. */
function rig({ ended = () => [], lastSlowAt, marks } = {}) {
	let t = 0;
	let reading = cool;
	const started = [];
	const verdicts = [];
	const engine = createEngine({ marks,
		now: () => t,
		sample: () => reading,
		processes: async () => [],
		endedSessions: ended,
		lastSlowAt,
		onFast: async ({ reason }) => started.push(`fast:${reason}`),
		onSlow: async ({ reason }) => started.push(`slow:${reason}`),
		onVerdict: (v) => verdicts.push(`${t / 1000}s:${v}`),
	});
	return {
		engine,
		started,
		verdicts,
		async run(seconds, r = reading) {
			reading = r;
			const before = started.length;
			for (let i = 0; i < seconds; i++) {
				t += MARKS.tickMs;
				engine.tick();
				await engine.settled();
			}
			return started.slice(before);
		},
	};
}

// The session-end gap these tests pin is 10 minutes: the default is longer (MARKS.sessionWalkGapMs).
const GAP10 = { ...MARKS, sessionWalkGapMs: 10 * 60_000 };

test("engine-memory: memory pressure at warn or critical starts the fast loop at once, not the slow loop", async () => {
	const r = rig();
	assert.deepEqual(await r.run(1), ["fast:every-30s"]);
	assert.deepEqual(await r.run(1, { ...cool, pressure: "warn" }), ["fast:memory"]);
	// Still hot: no new crossing, but the list is read every 5 seconds, not every 30.
	assert.deepEqual(await r.run(30), ["fast:memory-hot", "fast:memory-hot", "fast:memory-hot", "fast:memory-hot", "fast:memory-hot", "fast:memory-hot"]);
	await r.run(1, cool);
	assert.deepEqual(await r.run(1, { ...cool, pressure: "critical" }), ["fast:memory"]);
});

test("engine-cpu: CPU over 80 percent starts the fast loop only after 1 minute, and never the slow loop", async () => {
	const r = rig();
	await r.run(1);
	const hot = { ...cool, cpuPct: 95 };
	// The first hot reading starts the minute; the reading 60 seconds later crosses the mark.
	const first = await r.run(60, hot);
	assert.ok(!first.includes("fast:cpu"), first.join());
	assert.deepEqual(await r.run(1, hot), ["fast:cpu"]);
	// A dip under the mark starts the minute again.
	await r.run(1, cool);
	assert.ok(!(await r.run(60, hot)).includes("fast:cpu"));
	assert.deepEqual(await r.run(1, hot), ["fast:cpu"]);
	// Ten more minutes hot: only fast loops.
	const later = await r.run(10 * 60, hot);
	assert.ok(later.length > 0 && later.every((l) => l.startsWith("fast:")), later.join());
});

test("engine-lists: the fast loop reads one process list every 30 seconds while cool", async () => {
	const r = rig();
	const lists = await r.run(90);
	assert.deepEqual(lists, ["fast:every-30s", "fast:every-30s", "fast:every-30s"]);
});

test("engine-verdict: the fast loop gives hot or cool at its first tick, at each change and every 10 seconds", async () => {
	const r = rig();
	await r.run(10);
	assert.deepEqual(r.verdicts, ["1s:cool"]);
	await r.run(1);
	assert.deepEqual(r.verdicts.splice(0), ["1s:cool", "11s:cool"]);
	// Memory pressure at warn is hot at once; back to normal is cool at once.
	await r.run(1, { ...cool, pressure: "warn" });
	await r.run(1, cool);
	assert.deepEqual(r.verdicts.splice(0), ["12s:hot", "13s:cool"]);
	// CPU over 80 percent is hot only once it held for 1 minute, as the fast loop counts it.
	await r.run(61, { ...cool, cpuPct: 95 });
	assert.deepEqual(r.verdicts.splice(0), ["23s:cool", "33s:cool", "43s:cool", "53s:cool", "63s:cool", "73s:cool", "74s:hot"]);
});

test("engine-disk: free space under 20 percent starts the slow loop at once; every 15 minutes it runs again", async () => {
	const r = rig();
	await r.run(10);
	const low = { ...cool, freePct: 19.9 };
	assert.deepEqual((await r.run(1, low)).filter((l) => l.startsWith("slow")), ["slow:disk-low"]);
	// Staying low is no new crossing.
	assert.deepEqual((await r.run(60, low)).filter((l) => l.startsWith("slow")), []);
	const quarter = (await r.run(15 * 60, cool)).filter((l) => l.startsWith("slow"));
	assert.deepEqual(quarter, ["slow:every-15min"]);
	// At 20 percent exactly the disk is not low.
	assert.deepEqual((await r.run(1, { ...cool, freePct: 20 })).filter((l) => l.startsWith("slow")), []);
});

test("engine-restart-walk: a start with free disk already low walks at once only when no walk ran in the last 15 minutes", async () => {
	const low = { ...cool, freePct: 10 };
	// The last walk began 5 minutes before this start: none now, the next at 15 minutes after that walk.
	const recent = rig({ lastSlowAt: -5 * 60_000 });
	assert.deepEqual((await recent.run(60, low)).filter((l) => l.startsWith("slow")), []);
	assert.deepEqual((await recent.run(9 * 60, low)).filter((l) => l.startsWith("slow")), ["slow:every-15min"]);
	const old = rig({ lastSlowAt: -15 * 60_000 });
	assert.deepEqual((await old.run(1, low)).filter((l) => l.startsWith("slow")), ["slow:disk-low"]);
	// A first start, with no walk remembered, walks at once too.
	assert.deepEqual((await rig().run(1, low)).filter((l) => l.startsWith("slow")), ["slow:disk-low"]);
});

test("engine-start-waits: a start long after the last walk, with free disk, walks over every folder only 15 minutes later", async () => {
	const old = rig({ lastSlowAt: -60 * 60_000 });
	assert.deepEqual((await old.run(15 * 60 - 1)).filter((l) => l.startsWith("slow")), []);
	assert.deepEqual((await old.run(1)).filter((l) => l.startsWith("slow")), ["slow:every-15min"]);
});

test("engine-session-end: a session whose process exited starts the slow loop", async () => {
	let ended = [];
	const r = rig({ ended: () => ended.splice(0) });
	await r.run(5);
	ended = [4242];
	assert.deepEqual((await r.run(1)).filter((l) => l.startsWith("slow")), ["slow:session-end"]);
	assert.deepEqual((await r.run(5)).filter((l) => l.startsWith("slow")), []);
});

test("engine-one-at-a-time: a session end while the slow loop runs joins that walk; another reason starts it once more after", async () => {
	let t = 0;
	let release;
	const runs = [];
	let ended = [];
	const engine = createEngine({ marks: GAP10,
		now: () => t,
		sample: () => cool,
		processes: async () => [],
		endedSessions: () => ended.splice(0),
		onSlow: ({ reason }) => {
			runs.push(reason);
			return runs.length === 1 ? new Promise((r) => (release = r)) : Promise.resolve();
		},
	});
	ended = [1];
	engine.tick();
	ended = [2];
	t += 1000;
	engine.tick();
	ended = [3];
	t += 1000;
	engine.tick();
	assert.deepEqual(runs, ["session-end"]);
	release();
	await engine.settled();
	// The two sessions that ended during the walk joined it: no second walk.
	assert.deepEqual(runs, ["session-end"]);

	ended = [4];
	// Past the 10-minute gap since that walk began, so this session end starts a walk.
	t += 10 * 60_000;
	engine.tick();
	engine.runSlow("disk-low");
	engine.runSlow("every-15min");
	release();
	await engine.settled();
	assert.deepEqual(runs, ["session-end", "session-end", "disk-low"]);
});

test("engine-session-gap: sessions that end within 10 minutes of a walk's start wait for those 10 minutes, then start one walk", async () => {
	let t = 0;
	const runs = [];
	let ended = [];
	// The walk over every folder is out of this test: a session end's walk does not move its 15-minute clock.
	const marks = { ...MARKS, slowEveryMs: 60 * 60_000 };
	const engine = createEngine({ now: () => t, marks: { ...marks, sessionWalkGapMs: 10 * 60_000 }, sample: () => cool, processes: async () => [], endedSessions: () => ended.splice(0), onSlow: async ({ reason }) => runs.push(reason) });
	const tick = async (n = 1) => {
		for (let i = 0; i < n; i++) {
			t += 1000;
			engine.tick();
			await engine.settled();
		}
	};
	ended = [1];
	await tick();
	assert.deepEqual(runs, ["session-end"]);
	// Two more sessions end a minute and two minutes later: no walk yet.
	await tick(59);
	ended = [2];
	await tick(60);
	ended = [3];
	await tick(5 * 60);
	assert.deepEqual(runs, ["session-end"]);
	// Ten minutes after the first walk began, one walk sees both.
	await tick(4 * 60);
	assert.deepEqual(runs, ["session-end", "session-end"]);
	await tick(4 * 60);
	assert.deepEqual(runs, ["session-end", "session-end"]);
	// A canary walk judges only the canaries: a session that ended before it still gets the real walk, once the 10 minutes pass.
	ended = [4];
	await tick();
	engine.runSlow("canary");
	await engine.settled();
	await tick(15 * 60);
	assert.deepEqual(runs, ["session-end", "session-end", "canary", "session-end"]);
});

test("engine-canary-own-run: a canary asked for while a walk runs gets its own walk after it, under reason canary", async () => {
	let release;
	const runs = [];
	let ended = [];
	const engine = createEngine({
		now: () => 0,
		sample: () => cool,
		processes: async () => [],
		endedSessions: () => ended.splice(0),
		onSlow: ({ reason }) => {
			runs.push(reason);
			return runs.length === 1 ? new Promise((r) => (release = r)) : Promise.resolve();
		},
	});
	ended = [1];
	engine.tick();
	// A second session ends while the first walk runs, then the canary is planted: the walk after is the canary's.
	ended = [2];
	engine.tick();
	engine.runSlow("canary");
	ended = [3];
	engine.tick();
	release();
	await engine.settled();
	assert.deepEqual(runs, ["session-end", "canary"]);
});

test("engine-session-join: session ends during a long walk join it, and the next session end waits 10 minutes from its end", async () => {
	let t = 0;
	let release = null;
	const runs = [];
	let ended = [];
	const engine = createEngine({ marks: GAP10,
		now: () => t,
		// The walk over every folder is out of this test: a session end's walk does not move its 15-minute clock.
		marks: { ...MARKS, sessionWalkGapMs: 10 * 60_000, slowEveryMs: 60 * 60_000, slowDeadlineMs: 60 * 60_000 },
		sample: () => cool,
		processes: async () => [],
		endedSessions: () => ended.splice(0),
		onSlow: ({ reason }) => {
			runs.push(`${t / 60_000}m:${reason}`);
			return new Promise((r) => (release = r));
		},
	});
	const tick = async (seconds) => {
		for (let i = 0; i < seconds; i++) {
			t += 1000;
			engine.tick();
			await new Promise(setImmediate);
		}
	};
	ended = [1];
	await tick(1);
	// The walk runs 11 minutes; a session ends each minute of it.
	for (let m = 0; m < 11; m++) {
		ended = [100 + m];
		await tick(60);
	}
	release();
	release = null;
	await new Promise(setImmediate);
	// None of the 11 starts a walk of its own when the walk ends: they were in it.
	await tick(60);
	assert.deepEqual(runs, ["0.016666666666666666m:session-end"]);
	// A session that ends after the walk ended waits 10 minutes from that end, not from its start.
	ended = [200];
	await tick(8 * 60);
	assert.deepEqual(runs, ["0.016666666666666666m:session-end"]);
	await tick(60);
	assert.equal(runs.length, 2, JSON.stringify(runs));
	assert.match(runs[1], /m:session-end$/);
	release?.();
});

test("engine-canary-clocks: a canary walk moves no walk clock, and a session that ends during it gets a walk after it", async () => {
	let t = 0;
	let release = null;
	const runs = [];
	let ended = [];
	const engine = createEngine({ marks: GAP10,
		now: () => t,
		sample: () => cool,
		processes: async () => [],
		endedSessions: () => ended.splice(0),
		onSlow: ({ reason }) => {
			runs.push(reason);
			return reason === "canary" ? new Promise((r) => (release = r)) : Promise.resolve();
		},
	});
	// A walk at 0, then a canary walk 11 minutes later; a session ends while the canary walk runs.
	ended = [1];
	engine.tick();
	await engine.settled();
	t = 11 * 60_000;
	engine.runSlow("canary");
	ended = [2];
	t += 1000;
	engine.tick();
	assert.deepEqual(runs, ["session-end", "canary"]);
	release();
	await engine.settled();
	t += 1000;
	engine.tick();
	await engine.settled();
	assert.deepEqual(runs, ["session-end", "canary", "session-end"]);
	// The 15-minute walk counts from the last real walk (11 minutes in), not from the canary's.
	t = 11 * 60_000 + 2000 + 15 * 60_000;
	engine.tick();
	await engine.settled();
	assert.deepEqual(runs, ["session-end", "canary", "session-end", "every-15min"]);
});

test("engine-stopped: after a stop no loop starts, and a slow loop waiting to run again is dropped", async () => {
	let t = 0;
	let release;
	let stopped = false;
	const runs = [];
	let ended = [];
	const engine = createEngine({
		now: () => t,
		sample: () => cool,
		processes: async () => [],
		endedSessions: () => ended.splice(0),
		stopped: () => stopped,
		onSlow: ({ reason }) => {
			runs.push(reason);
			return new Promise((r) => (release = r));
		},
	});
	ended = [1];
	engine.tick();
	engine.runSlow("canary");
	stopped = true;
	release();
	await engine.settled();
	t += 60_000;
	engine.tick();
	engine.runSlow("canary");
	await engine.settled();
	assert.deepEqual(runs, ["session-end"]);
});

test("cpu-sampler: CPU use comes from the kernel's tick counters", () => {
	let times = { user: 0, nice: 0, sys: 0, idle: 0, irq: 0 };
	const read = cpuSampler(() => [{ times }, { times }]);
	times = { user: 30, nice: 0, sys: 10, idle: 60, irq: 0 };
	assert.equal(read(), 40);
	assert.equal(read(), null);
	const live = cpuSampler();
	for (let i = 0; i < 2e6; i++);
	const pct = live();
	assert.ok(pct === null || (pct >= 0 && pct <= 100), String(pct));
});

test("self-line: one self line a minute with the engine's own memory and CPU, and its peak in that minute", () => {
	let t = 0;
	let rss = 60;
	const lines = [];
	const watch = selfWatch({ now: () => t, rssMb: () => rss, line: () => ({ rssMb: rss, heapMb: 9, cpuPct: 0.4 }), log: (o) => lines.push(o) });
	watch.tick();
	assert.deepEqual(lines, [{ self: { rssMb: 60, heapMb: 9, cpuPct: 0.4, peakMb: 60 } }]);
	for (let i = 0; i < 59; i++) {
		t += 1000;
		rss = i === 30 ? 140 : 60;
		watch.tick();
	}
	assert.equal(lines.length, 1);
	t += 1000;
	watch.tick();
	// The peak is the highest reading since the last line, so a short walk between two lines is seen.
	assert.deepEqual(lines[1], { self: { rssMb: 60, heapMb: 9, cpuPct: 0.4, peakMb: 140 } });
});

test("self-peak-kept: the self line's peak is the highest since the last hour line, kept across a restart", () => {
	let t = 0;
	let rss = 60;
	let kept = null;
	const held = { load: () => kept, save: (o) => (kept = o) };
	const lines = [];
	const start = () => selfWatch({ now: () => t, rssMb: () => rss, line: () => ({ rssMb: rss }), log: (o) => lines.push(o.self), held });
	let watch = start();
	watch.tick();
	t += 1000;
	rss = 148;
	watch.tick();
	// The engine stops and starts again: the new one reads the peak the last one held.
	rss = 60;
	t += 60_000;
	watch = start();
	watch.tick();
	assert.deepEqual(lines.at(-1), { rssMb: 60, peakMb: 148 });
	t += 60_000;
	watch.tick();
	assert.deepEqual(lines.at(-1), { rssMb: 60, peakMb: 148 }, "a later line still names the peak");
	// The hour line starts the next window.
	watch.hour();
	t += 60_000;
	watch.tick();
	assert.deepEqual(lines.at(-1), { rssMb: 60, peakMb: 60 });
	// A peak held from over an hour ago is not this window's.
	kept = { peakMb: 149, since: t - MARKS.selfHourMs };
	start().tick();
	assert.deepEqual(lines.at(-1), { rssMb: 60, peakMb: 60 });
});

test("self-gc: the watch collects the heap once it is 20 MB over what the last collection left", () => {
	let heap = 30;
	let collected = 0;
	const watch = selfWatch({ now: () => 0, rssMb: () => 90, line: () => ({}), heapMb: () => heap, collect: () => ((collected += 1), (heap = 34)) });
	heap = 50;
	watch.tick();
	assert.equal(collected, 0);
	heap = 51;
	watch.tick();
	assert.equal(collected, 1);
	// The next mark is 20 MB over what that collection left (34 MB).
	heap = 54;
	watch.tick();
	assert.equal(collected, 1);
	heap = 55;
	watch.tick();
	assert.equal(collected, 2);
	assert.equal(MARKS.selfGcGrowMb, 20);
});

test("self-cap: memory over 150 MB stops the engine once, so launchd starts it again fresh", () => {
	let rss = 149;
	const over = [];
	const watch = selfWatch({ now: () => 0, rssMb: () => rss, line: () => ({}), onOver: (mb) => over.push(mb) });
	watch.tick();
	rss = 150;
	watch.tick();
	assert.deepEqual(over, []);
	rss = 151;
	watch.tick();
	watch.tick();
	assert.deepEqual(over, [151]);
	assert.equal(MARKS.selfMaxMb, 150);
});

test("self-sampler: the engine's own resident memory, heap and CPU since the last call", () => {
	let cpu = { user: 0, system: 0 };
	let t = 0;
	const read = selfSampler({ memoryUsage: () => ({ rss: 80 * 1048576, heapUsed: 12.34 * 1048576, external: 3.21 * 1048576, arrayBuffers: 0.52 * 1048576 }), cpuUsage: () => cpu, now: () => t });
	cpu = { user: 300_000, system: 300_000 };
	t = 60_000;
	assert.deepEqual(read(), { rssMb: 80, heapMb: 12.3, externalMb: 3.2, arrayBuffersMb: 0.5, cpuPct: 1, cpuMs: 600, cpuSec: 60, minutePct: 1, avgPct: 1, hourPct: 1 });
	const live = selfSampler()();
	assert.ok(live.rssMb > 10 && live.rssMb < 1000, String(live.rssMb));
});

test("self-sampler-short-window: a reading under one second after the start gives no CPU share, a full window gives numbers", () => {
	let us = 0;
	let t = 0;
	const read = selfSampler({ memoryUsage: () => ({ rss: 80 * 1048576, heapUsed: 0 }), cpuUsage: () => ({ user: us, system: 0 }), now: () => t });
	us = 130_000; // 130 ms of CPU in 10 ms of wall time: 1300 percent if it were counted
	t = 10;
	const first = read();
	assert.equal(first.cpuPct, null);
	assert.equal(first.cpuMs, null);
	assert.equal(first.cpuSec, null);
	assert.equal(first.minutePct, null);
	assert.equal(first.avgPct, null);
	assert.equal(first.hourPct, null);
	assert.equal(first.rssMb, 80, "the memory stays");
	us = 730_000;
	t = 60_000;
	const full = read();
	assert.equal(full.cpuPct, 1.2);
	// The short reading kept the baseline, so this line covers all 730 ms over the 60 s
	assert.equal(full.cpuMs, 730);
	assert.equal(full.cpuSec, 60);
	assert.equal(full.avgPct, 1.22);
	assert.ok(full.hourPct <= 100);
});

test("self-average: the self line gives the CPU average since the start and over the last hour", () => {
	let us = 0;
	let t = 0;
	const read = selfSampler({ memoryUsage: () => ({ rss: 0, heapUsed: 0 }), cpuUsage: () => ({ user: us, system: 0 }), now: () => t });
	// A walk: 30 s of CPU in the first minute, then 0.3 s a minute for 89 minutes.
	us = 30e6;
	t = 60_000;
	assert.deepEqual(read(), { rssMb: 0, heapMb: 0, externalMb: 0, arrayBuffersMb: 0, cpuPct: 50, cpuMs: 30000, cpuSec: 60, minutePct: 50, avgPct: 50, hourPct: 50 });
	let line;
	for (let m = 2; m <= 90; m++) {
		us += 0.3e6;
		t = m * 60_000;
		line = read();
	}
	assert.equal(line.cpuPct, 0.5);
	assert.equal(line.cpuMs, 300);
	assert.equal(line.cpuSec, 60);
	// Since the start: 56.7 s in 90 minutes. The last hour (minutes 30 to 90): 18 s, the walk no longer in it.
	assert.equal(line.avgPct, 1.05);
	assert.equal(line.hourPct, 0.5);
});

test("self-meter: the self line is Swarm Janitor's own CPU over the window, as a percent of one core", async () => {
	let t = 0;
	let cpuMs = 1000;
	const self = selfMeter(() => cpuMs, { now: () => t });
	assert.equal(await self(), null, "the first call only sets the start");
	t += MARKS.selfHourMs;
	cpuMs += 18_000; // 18 s of CPU in one hour: 0.5 percent of one core
	assert.deepEqual(await self(), { cpuMs: 19_000, windowMs: MARKS.selfHourMs, pct: 0.5, over: false });
	t += MARKS.selfHourMs;
	cpuMs += 72_000; // 72 s in the next hour: 2 percent, over the 1 percent mark
	assert.deepEqual(await self(), { cpuMs: 91_000, windowMs: MARKS.selfHourMs, pct: 2, over: true });
	cpuMs = null; // unknown: no line, and the start stays
	t += MARKS.selfHourMs;
	assert.equal(await self(), null);
	assert.equal(MARKS.selfMaxPct, 1);
});

test("disk-meter: the disk hour line gives free disk now, its lowest in the hour and the seconds under the low mark", () => {
	let t = 0;
	const disk = diskMeter({ now: () => t });
	assert.equal(disk.line(), null, "no reading yet: no line");
	disk.tick(null);
	assert.equal(disk.line(), null, "an unknown reading gives no line");
	for (const pct of [34, 19.5, 18, 21, 33.2]) {
		disk.tick(pct);
		t += 60_000;
	}
	// Two minutes were read under 20 percent (19.5 and 18), each held for a minute.
	assert.deepEqual(disk.line(), { freePct: 33.2, minPct: 18, lowSec: 120, lowMarkPct: 20 });
	disk.tick(40);
	assert.deepEqual(disk.line(), { freePct: 40, minPct: 33.2, lowSec: 0, lowMarkPct: 20 }, "the next hour starts from the last reading");
});

test("probe-self: the probe answers the CPU time of its parent and itself in milliseconds, with no program", async (t) => {
	const bin = probePath();
	if (!bin && !process.env.CI) return t.skip("swarmjanitor-probe is not built (swift build --package-path mac)");
	const probe = startProbe(bin);
	t.after(() => probe.stop());
	for (let i = 0; i < 3e7; i++);
	const { user, system } = process.cpuUsage();
	const own = (user + system) / 1000;
	const [cpuMs, procs] = await Promise.all([probe.cpuMs(), probe.processes()]);
	// This process's time is in it, and it is milliseconds: not microseconds, not mach ticks.
	assert.ok(cpuMs >= own - 50 && cpuMs < own + 60_000, `${cpuMs} vs ${own}`);
	assert.ok(procs.some((p) => p.pid === process.pid), "requests of both kinds are answered in order");
});

const SPAWNERS = ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork"];

test("engine-no-program: the fast loop reads pressure, CPU, disk and the process list and starts no program", async (t) => {
	const bin = probePath();
	if (!bin && !process.env.CI) return t.skip("swarmjanitor-probe is not built (swift build --package-path mac)");
	assert.ok(bin, "CI builds swarmjanitor-probe before the Node tests");
	// The probe is started once, before the engine runs.
	const probe = startProbe(bin);
	t.after(() => probe.stop());
	const cpu = cpuSampler();
	const sample = () => ({ pressure: probe.pressure(), cpuPct: cpu(), freePct: platform.diskSpace().freePct });
	const lists = [];
	let clock = 0;
	const engine = createEngine({
		now: () => clock,
		sample,
		processes: () => probe.processes(),
		onFast: async ({ processes }) => lists.push(processes),
		onSlow: async () => assert.fail("the slow loop must not start"),
	});
	// Wait for the probe's first level.
	for (let i = 0; i < 50 && probe.pressure() === null; i++) await new Promise((r) => setTimeout(r, 100));

	const calls = [];
	const saved = Object.fromEntries(SPAWNERS.map((n) => [n, childProcess[n]]));
	for (const n of SPAWNERS)
		childProcess[n] = (...a) => {
			calls.push(n);
			return saved[n](...a);
		};
	syncBuiltinESMExports();
	try {
		for (let i = 0; i < 61; i++) {
			clock += MARKS.tickMs;
			engine.tick();
			await engine.settled();
		}
	} finally {
		Object.assign(childProcess, saved);
		syncBuiltinESMExports();
	}
	assert.deepEqual(calls, []);
	const reading = engine.state.reading;
	assert.ok(["normal", "warn", "critical"].includes(reading.pressure), String(reading.pressure));
	assert.ok(reading.freePct > 0 && reading.freePct <= 100);
	assert.equal(lists.length, 3);
	for (const procs of lists) assert.ok(procs.some((p) => p.pid === process.pid && p.ppid === process.ppid && p.rssKb > 0), "the list holds this test");
});

test("engine-start-after-walk: a start within 10 minutes of the last walk walks for no session end until those 10 minutes pass", async () => {
	// The engine before a restart began its walk at 0; this one starts 5 minutes later with a session ended.
	let t = 5 * 60_000;
	const runs = [];
	let ended = [1];
	const engine = createEngine({ now: () => t, lastSlowAt: 0, marks: GAP10, sample: () => cool, processes: async () => [], endedSessions: () => ended.splice(0), onSlow: async ({ reason }) => runs.push(reason) });
	for (; t < 10 * 60_000; t += 1000) {
		engine.tick();
		await engine.settled();
	}
	assert.deepEqual(runs, [], "no walk in the 10 minutes after the last one began");
	engine.tick();
	await engine.settled();
	assert.deepEqual(runs, ["session-end"]);
});

test("engine-first-canary: with no walk known the canary walk is a real walk, and with one known it moves no walk clock", async () => {
	// A session ends a minute after the canary walk; each run is named with its minute.
	const walks = async (lastSlowAt) => {
		let t = 0;
		const runs = [];
		let ended = [];
		// The walk over every folder is out of this test: a session end's walk does not move its 15-minute clock.
		const marks = { ...MARKS, sessionWalkGapMs: 10 * 60_000, slowEveryMs: 60 * 60_000 };
		const engine = createEngine({ now: () => t, lastSlowAt, marks, sample: () => cool, processes: async () => [], endedSessions: () => ended.splice(0), onSlow: async ({ reason }) => runs.push(`${reason}@${t / 60_000}`) });
		engine.runSlow("canary");
		await engine.settled();
		for (t = 1000; t <= 15 * 60_000; t += 1000) {
			if (t === 60_000) ended = [1];
			engine.tick();
			await engine.settled();
		}
		return runs;
	};
	// A first start: the canary walk was the full walk, and no session end has had a walk yet, so it walks at once.
	assert.deepEqual(await walks(null), ["canary@0", "session-end@1"]);
	// A walk 10 minutes before the start: the canary walk moves no clock, so the session end walks at once.
	assert.deepEqual(await walks(-10 * 60_000), ["canary@0", "session-end@1"]);
});

test("engine-clear: what a slow pass left for after it runs before any other walk, and has a line of its own", async () => {
	let t = 0;
	const lines = [];
	const order = [];
	const onSlow = async ({ reason }) => {
		order.push(`pass:${reason}`);
		// The first pass left work; a canary asks for a walk while that work runs.
		if (order.length > 1) return { candidates: 3 };
		const after = async () => {
			engine.runSlow("canary");
			order.push("clear");
			return { candidates: 3, goes: 2 };
		};
		return { candidates: 3, left: 2, after };
	};
	const engine = createEngine({ now: () => t++, sample: () => cool, processes: async () => [], onSlow, log: (o) => lines.push(o) });
	engine.runSlow("disk-low");
	await engine.settled();
	await engine.settled();
	assert.deepEqual(order, ["pass:disk-low", "clear", "pass:canary"]);
	const slow = lines.filter((o) => o.loop === "slow" || o.loop === "clear").map(({ ms, cpuMs, ...o }) => o);
	assert.deepEqual(slow, [{ loop: "slow", reason: "disk-low", candidates: 3, left: 2 }, { loop: "clear", reason: "disk-low", candidates: 3, goes: 2 }, { loop: "slow", reason: "canary", candidates: 3 }]);
});

test("engine-walk-cpu: the slow loop line gives the engine's own CPU time the walk cost, read before and after it, and so does the clearing's line", async () => {
	// The engine's own CPU time so far, in ms: 40 before the pass; the pass costs 1200.4, the time between the pass
	// and the clearing 7 (not the clearing's), the clearing 300.2, and a pass that fails 90.
	let cpu = 40;
	let t = 0;
	const lines = [];
	const onSlow = async ({ reason }) => {
		if (reason === "every-15min") {
			cpu += 90;
			throw new Error("the walk failed");
		}
		cpu += 1200.4;
		const after = async () => {
			cpu += 300.2;
			return { candidates: 5 };
		};
		return { candidates: 5, left: 1, after };
	};
	const log = (o) => {
		lines.push(o);
		// What the engine uses after a pass's line is not that pass's cost.
		if (o.loop === "slow") cpu += 7;
	};
	const engine = createEngine({ now: () => t++, cpuMs: () => cpu, sample: () => cool, processes: async () => [], onSlow, log });
	engine.runSlow("session-end");
	await engine.settled();
	engine.runSlow("every-15min");
	await engine.settled();
	const cost = lines.filter((o) => o.loop === "slow" || o.loop === "clear").map(({ loop, reason, cpuMs }) => ({ loop, reason, cpuMs }));
	assert.deepEqual(cost, [{ loop: "slow", reason: "session-end", cpuMs: 1200 }, { loop: "clear", reason: "session-end", cpuMs: 300 }, { loop: "slow", reason: "every-15min", cpuMs: 90 }]);
	assert.match(lines.at(-1).error, /the walk failed/);
});

test("engine-own-cpu: the engine's own CPU time is its user and system time in ms, and a real walk's line carries it", async () => {
	const before = ownCpuMs();
	assert.ok(Number.isFinite(before) && before > 0);
	const lines = [];
	// A pass that uses 20 ms of CPU, however long that takes: its line names a whole number of ms of the engine's own CPU.
	const onSlow = async () => {
		for (const from = ownCpuMs(); ownCpuMs() - from < 20; ) Math.sqrt(from);
		return { candidates: 0 };
	};
	const engine = createEngine({ sample: () => cool, processes: async () => [], onSlow, log: (o) => lines.push(o) });
	engine.runSlow("session-end");
	await engine.settled();
	const [{ cpuMs }] = lines.filter((o) => o.loop === "slow");
	assert.ok(Number.isInteger(cpuMs) && cpuMs >= 20 && cpuMs <= ownCpuMs() - before + 1, `cpuMs ${cpuMs}`);
});

test("engine-session-scope: a session end's walk does not move the 15-minute walk over every folder", async () => {
	let ended = [];
	// The last whole walk began just before this start.
	const r = rig({ ended: () => ended.splice(0), lastSlowAt: 0, marks: GAP10 });
	const walks = [];
	for (let minute = 1; minute <= 16; minute++) {
		// A session ends each minute; its walks come at most once in 10 minutes.
		ended = [4000 + minute];
		walks.push(...(await r.run(60)).filter((l) => l.startsWith("slow")));
	}
	assert.deepEqual(walks, ["slow:session-end", "slow:every-15min"]);
});

test("self-line-system-cpu: the self line reads the system's count of the process, after a fresh read, not node's count of itself", async () => {
	let t = 0;
	let systemUs = 0;
	const lines = [];
	const line = selfSampler({ memoryUsage: () => ({ rss: 0, heapUsed: 0 }), cpuUsage: () => ({ user: systemUs, system: 0 }), now: () => t });
	let reads = 0;
	const fresh = async () => {
		reads++;
		// The system counts the programs the engine ran too: 0.6 s in the minute, where node's own count says 0.
		systemUs = 600_000;
	};
	const watch = selfWatch({ now: () => t, rssMb: () => 1, line, fresh, collect: null, log: (o) => lines.push(o.self) });
	t = 60_000;
	watch.tick();
	await new Promise((r) => setImmediate(r));
	assert.equal(reads, 1);
	assert.equal(lines.length, 1);
	assert.equal(lines[0].cpuPct, 1);
	assert.equal(lines[0].avgPct, 1);
});

test("system-cpu: the self line counts the system's CPU time of the engine, its programs and the probe, not the node process alone", async () => {
	let t = 0;
	let system = 0;
	const feed = systemCpu(async () => system);
	await feed.fresh();
	const read = selfSampler({ memoryUsage: () => ({ rss: 0, heapUsed: 0 }), cpuUsage: feed.usage, now: () => t });
	// The node process used 0.3 s in the minute; the system counts 1.2 s with the programs it ran.
	system = 1200;
	await feed.fresh();
	t = 60_000;
	assert.equal(read().cpuPct, 2);
});

test("system-cpu: with no reading it gives the node process's own CPU time, and a failing read keeps the last one", async () => {
	const none = systemCpu(async () => null);
	await none.fresh();
	const u = none.usage();
	assert.ok(u.user + u.system > 0);
	let fail = false;
	const feed = systemCpu(async () => {
		if (fail) throw new Error("probe gone");
		return 7;
	});
	await feed.fresh();
	fail = true;
	await feed.fresh();
	assert.deepEqual(feed.usage(), { user: 7000, system: 0 });
});

test("self-helper: the self line and its peak hold the memory of the engine and of its helper", () => {
	let helper = 7;
	const lines = [];
	const watch = selfWatch({ now: () => 0, rssMb: () => 60, line: () => ({ rssMb: 60, heapMb: 9 }), helperMb: () => helper, log: (o) => lines.push(o.self) });
	watch.tick();
	assert.deepEqual(lines[0], { rssMb: 67, engineMb: 60, helperMb: 7, heapMb: 9, peakMb: 67 });
});

test("engine-verdict-flicker: a hot time that ends and returns within a minute is one hot line in the log", async () => {
	let t = 0;
	let reading = cool;
	const lines = [];
	const engine = createEngine({ now: () => t, sample: () => reading, processes: async () => [], onFast: async () => {}, onSlow: async () => {}, log: (l) => l.verdict && l.was !== undefined && lines.push(`${t / 1000}s:${l.verdict}`) });
	const run = async (seconds, r) => {
		reading = r;
		for (let i = 0; i < seconds; i++) {
			t += MARKS.tickMs;
			engine.tick();
			await engine.settled();
		}
	};
	const warn = { ...cool, pressure: "warn" };
	await run(1, cool);
	await run(5, warn);
	await run(10, cool);
	await run(5, warn);
	await run(5, cool);
	await run(20, warn);
	// Cool for a whole minute: the one cool line comes, after the hold.
	await run(70, cool);
	assert.deepEqual(lines, ["1s:cool", "2s:hot", "107s:cool"]);
});

test("walk-gap: a session end's walk waits 30 minutes after the last walk, so a busy Mac does not walk every ten", () => {
	assert.equal(MARKS.sessionWalkGapMs, 30 * 60_000);
});

test("walk-gap-six-hours: with sessions ending every minute, the walk every 15 minutes does not hold off a session end's walk", async () => {
	let ended = [];
	const r = rig({ ended: () => ended.splice(0), lastSlowAt: 0 });
	const at = { "slow:session-end": [], "slow:every-15min": [] };
	for (let minute = 1; minute <= 6 * 60; minute++) {
		ended = [1];
		for (const walk of await r.run(60)) at[walk]?.push(minute);
	}
	const gaps = at["slow:session-end"].map((m, i, all) => m - (all[i - 1] ?? 0));
	assert.ok(gaps.length >= 11, `session-end walks at minutes ${at["slow:session-end"]}`);
	assert.ok(gaps.every((g) => g >= 30 && g <= 31), `gaps ${gaps}`);
	// The walk over every folder keeps its own 15 minutes.
	assert.ok(at["slow:every-15min"].length >= 23, `whole walks at minutes ${at["slow:every-15min"]}`);
});

test("self-minute-share: each self line logs minutePct, equal to cpuMs over cpuSec, so a restart or one burst does not skew a mean of lines", () => {
	let us = 0;
	let t = 0;
	const read = selfSampler({ memoryUsage: () => ({ rss: 0, heapUsed: 0 }), cpuUsage: () => ({ user: us, system: 0 }), now: () => t });
	for (const [ms, sec] of [[30_000, 60], [450, 60], [730, 61.3]]) {
		us += ms * 1000;
		t += sec * 1000;
		const line = read();
		assert.equal(line.minutePct, Math.round((line.cpuMs / (line.cpuSec * 10)) * 1000) / 1000);
	}
});

test("probe-ask-rate: the compare reading asks the probe, which walks the process table, at most once a minute", () => {
	assert.ok(MARKS.probeAskEveryMs >= 60_000, String(MARKS.probeAskEveryMs));
	const daemon = readFileSync(new URL("../src/daemon.mjs", import.meta.url), "utf8");
	assert.match(daemon, /sampleNode\(\)\.catch\(\(\) => \{\}\), marks\.probeAskEveryMs \?\? MARKS\.probeAskEveryMs\)/);
});
