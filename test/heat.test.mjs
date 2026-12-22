// CPU heat: each CPU-hot spell logs one cpu-spell line, and ends within 5 minutes by slowing, then pausing, bulk work
// (never ending it), which resumes once cool; high CPU never starts the slow loop.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { test } from "node:test";
import { MARKS, createEngine } from "../src/engine.mjs";
import { HEAT, bulkPicker, cpuSpells } from "../src/heat.mjs";
import { probePath, startProbe } from "../src/probe.mjs";
import { coolMark, createRelief } from "../src/relief.mjs";
import { createReport } from "../src/report.mjs";

const UID = 501;
const p = (pid, ppid, command, extra = {}) => ({ pid, ppid, uid: UID, stat: "R", cpuMs: 0, rssKb: 1024, started: 0, startKey: `k${pid}`, command, ...extra });

test("cpu-spell: one line per spell, from the moment CPU went over 80 percent to the first reading back under", () => {
	let t = 0;
	const lines = [];
	const spells = cpuSpells({ now: () => t, log: (o) => lines.push(o) });
	spells.tick({ hot: false, since: null });
	t = 61_000;
	spells.tick({ hot: true, since: 1000 });
	spells.acted({ act: "slow", pid: 7, command: "/usr/local/bin/node build.mjs" });
	spells.acted({ act: "slow", pid: 7, command: "/usr/local/bin/node build.mjs" });
	spells.acted({ act: "pause", pid: 8, command: "/usr/bin/xcodebuild test" });
	spells.acted({ act: "end", pid: 9, command: "/usr/bin/other" });
	t = 181_000;
	spells.tick({ hot: true, since: 1000 });
	assert.deepEqual(lines, []);
	t = 182_000;
	spells.tick({ hot: false, since: null });
	assert.deepEqual(lines, [{ cpuSpell: { start: new Date(1000).toISOString(), end: new Date(182_000).toISOString(), lengthMs: 181_000, slowed: ["node build.mjs (7)"], paused: ["xcodebuild (8)"], handStep: null } }]);
	// Cool again: no line, and an act outside a spell is not counted.
	spells.acted({ act: "slow", pid: 7, command: "x" });
	spells.tick({ hot: false, since: null });
	assert.equal(lines.length, 1);
});

test("cpu-spell-hand-step: the stays-hot alert sent in a spell is its hand step", async () => {
	let t = 0;
	const lines = [];
	const spells = cpuSpells({ now: () => t, log: (o) => lines.push(o) });
	const report = createReport({ now: () => t, notify: async () => {}, onAlert: (state) => spells.handStep(`alert: ${state}`), sizes: async () => new Map() });
	spells.tick({ hot: true, since: 0 });
	report.tick({ diskLow: false, hot: true });
	t = 10 * 60_000;
	await report.tick({ diskLow: false, hot: true });
	t += 1000;
	spells.tick({ hot: false, since: null });
	assert.equal(lines[0].cpuSpell.handStep, "alert: the Mac stays hot");
});

test("bulk-picker: while hot it slows busy work at once, pauses the unprotected part after 2 minutes over, and never ends", () => {
	let t = 0;
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [50] });
	const list = (cpu) => [
		p(10, 1, "/Users/bob/.local/bin/claude --resume x"),
		p(11, 10, "/opt/homebrew/bin/node --test test/a.test.mjs", { cpuMs: cpu * 4 }), // under a session: slowed only
		p(20, 1, "/opt/homebrew/bin/node scripts/batch.mjs", { cpuMs: cpu * 2 }), // no owner protected: slowed, then paused
		p(30, 1, "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus", { cpuMs: cpu * 4 }), // the owner's app
		p(40, 1, "/usr/bin/idle-thing", { cpuMs: cpu * 0.1 }), // not busy
		p(50, 1, "/usr/local/bin/node swarmjanitor run", { cpuMs: cpu * 4 }), // the engine
		p(60, 1, "/usr/bin/root-thing", { uid: 0, cpuMs: cpu * 4 }), // another user's
		p(70, 1, "/opt/homebrew/bin/node paused.mjs", { cpuMs: cpu * 4, stat: "T" }), // already paused
	];
	assert.deepEqual(pick(list(0), { hot: false }), []);
	t = 30_000;
	assert.deepEqual(pick(list(30_000), { hot: false }), [], "cool: nothing");
	t = 60_000;
	const first = pick(list(60_000), { hot: true, since: 0 });
	assert.deepEqual(first.map((a) => [a.pid, a.act]), [[11, "slow"], [20, "slow"]]);
	t = 90_000;
	assert.deepEqual(pick(list(90_000), { hot: true, since: 0 }), [], "each is slowed once");
	t = HEAT.pauseAfterMs;
	const later = pick(list(HEAT.pauseAfterMs), { hot: true, since: 0 });
	assert.deepEqual(later.map((a) => [a.pid, a.act]), [[20, "pause"]]);
	assert.ok(!later.concat(first).some((a) => a.act === "end"));
	t += 30_000;
	assert.deepEqual(pick(list(t), { hot: true, since: 0 }), [], "each is paused once");
	// Cool clears the marks: the next spell slows again.
	t += 30_000;
	pick(list(t), { hot: false });
	t += 30_000;
	assert.deepEqual(pick(list(t), { hot: true, since: t - 60_000 }).map((a) => a.act), ["slow", "slow"]);
});

/**
 * A Mac with 10 cores: base CPU plus each bulk process's share. A slowed process is held to the efficiency cores
 * (a quarter of its share), a paused one uses none. The engine, picker, relief and spell line run as the daemon
 * wires them, with real acts recorded in place of the would-acts.
 */
async function mac({ bulk, baseCores = 1 }) {
	const CORES = 10;
	let t = 0;
	const state = new Map(bulk.map((b) => [b.pid, { ...b, cpuMs: 0, how: new Set() }]));
	const procs = () => [p(10, 1, "/Users/bob/.local/bin/claude"), ...[...state.values()].map((b) => p(b.pid, b.ppid, b.command, { cpuMs: b.cpuMs, stat: b.how.has("pause") ? "T" : "R" }))];
	const share = (b) => (b.how.has("pause") ? 0 : b.how.has("slow") ? b.cores / 4 : b.cores);
	const cpuPct = () => Math.min(100, ((baseCores + [...state.values()].reduce((n, b) => n + share(b), 0)) / CORES) * 100);
	const lines = [];
	const acts = [];
	const slowStarts = [];
	const log = (o) => lines.push(o);
	const spells = cpuSpells({ now: () => t, log });
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [] });
	const memMark = coolMark({ now: () => t });
	const relief = createRelief({
		now: () => t,
		act: async (item) => {
			acts.push([t / 1000, item.act, item.pid, ...(item.was ? [item.was.join("+")] : [])]);
			const b = state.get(item.pid);
			if (item.act === "slow" || item.act === "pause") spells.acted(item);
			if (item.act === "slow") return b.how.add("slow") && { slowed: true };
			if (item.act === "pause") return b.how.add("pause") && { paused: true };
			if (item.act === "resume") return b.how.clear() || { resumed: true };
			assert.fail(`no ${item.act} in a CPU spell`);
		},
	});
	const engine = createEngine({
		now: () => t,
		sample: () => ({ pressure: "normal", cpuPct: cpuPct(), freePct: 50 }),
		processes: async () => procs(),
		onFast: async ({ processes }) => {
			await relief.run(pick(processes, { since: engine.state.cpuOverSince, hot: engine.state.cpuHot }), { pressed: memMark.pressed });
		},
		onSlow: async ({ reason }) => slowStarts.push(reason),
	});
	return {
		lines,
		acts,
		slowStarts,
		async run(seconds) {
			for (let i = 0; i < seconds; i++) {
				t += MARKS.tickMs;
				for (const b of state.values()) b.cpuMs += share(b) * MARKS.tickMs;
				engine.tick();
				spells.tick({ hot: engine.state.cpuHot, since: engine.state.cpuOverSince });
				memMark.update(engine.state.memHot || engine.state.cpuHot);
				await engine.settled();
				await relief.resume(memMark.pressed);
			}
		},
	};
}

test("cpu-heat-ends: a spell from busy work under a live session ends within 5 minutes by slowing it, and it resumes once cool", async () => {
	const m = await mac({ bulk: [{ pid: 11, ppid: 10, command: "/opt/homebrew/bin/node build.mjs", cores: 9 }] });
	await m.run(10 * 60);
	const spells = m.lines.filter((l) => l.cpuSpell).map((l) => l.cpuSpell);
	// Resumed work heats the Mac again: each spell it starts ends within 5 minutes too.
	assert.ok(spells.length >= 1, JSON.stringify(m.lines));
	for (const s of spells) assert.ok(s.lengthMs <= 5 * 60_000, `${s.lengthMs} ms`);
	assert.deepEqual(spells[0], { ...spells[0], slowed: ["node build.mjs (11)"], paused: [], handStep: null });
	// Slowed at the spell's start, resumed 1 minute after cool; never ended, never paused (a live session owns it).
	assert.deepEqual(m.acts.slice(0, 2).map((a) => a.slice(1)), [["slow", 11], ["resume", 11, "slow"]]);
	assert.deepEqual(m.slowStarts, [], "high CPU never starts the slow loop");
});

test("cpu-heat-ends-pause: work slowing does not cool is paused, and the spell still ends within 5 minutes", async () => {
	// 40 cores' worth of work with no protected owner: slowed, it still fills all 10 cores; paused, it uses none.
	const bulk = [
		{ pid: 21, ppid: 1, command: "/opt/homebrew/bin/node a.mjs", cores: 20 },
		{ pid: 22, ppid: 1, command: "/opt/homebrew/bin/node b.mjs", cores: 20 },
	];
	const m = await mac({ bulk });
	await m.run(10 * 60);
	const spells = m.lines.filter((l) => l.cpuSpell).map((l) => l.cpuSpell);
	assert.ok(spells.length >= 1);
	for (const s of spells) assert.ok(s.lengthMs <= 5 * 60_000, `${s.lengthMs} ms`);
	assert.deepEqual(spells[0].paused.sort(), ["node a.mjs (21)", "node b.mjs (22)"]);
	assert.ok(m.acts.some((a) => a[1] === "resume" && a[3] === "slow+pause"), JSON.stringify(m.acts));
	assert.ok(!m.acts.some((a) => a[1] === "end"));
	assert.deepEqual(m.slowStarts, []);
});

test("bulk-picker-live: a busy process in the probe's real list is picked as bulk work", async (t) => {
	const bin = probePath();
	if (!bin && !process.env.CI) return t.skip("swarmjanitor-probe is not built (swift build --package-path mac)");
	const probe = startProbe(bin);
	const busy = spawn(process.execPath, ["-e", "for(;;){}"], { stdio: "ignore" });
	t.after(() => {
		busy.kill("SIGKILL");
		probe.stop();
	});
	const pick = bulkPicker({ skip: () => [process.pid, probe.pid] });
	pick(await probe.processes(), { hot: true, since: Date.now() });
	await new Promise((r) => setTimeout(r, 1500));
	const acts = pick(await probe.processes(), { hot: true, since: Date.now() });
	const mine = acts.find((a) => a.pid === busy.pid);
	assert.ok(mine, `the busy child is picked: ${JSON.stringify(acts.map((a) => a.pid))}`);
	assert.equal(mine.act, "slow");
	assert.equal(typeof mine.startKey, "string");
});
