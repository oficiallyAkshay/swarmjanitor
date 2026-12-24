// CPU heat: each CPU-hot spell logs one cpu-spell line, and ends within 5 minutes by slowing, then pausing, bulk work
// (never ending it), which resumes once cool; high CPU never starts the slow loop.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { MARKS, createEngine } from "../src/engine.mjs";
import { HEAT, bulkPicker, cpuSpells, listenerPids, serves, sightKind } from "../src/heat.mjs";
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
		p(11, 10, "/opt/homebrew/bin/node scripts/build.mjs", { cpuMs: cpu * 4 }), // under a session: slowed only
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
				await relief.resume(memMark.pressed, { cpuHot: engine.state.cpuHot });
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
	// The picker reads the probe's real record of the child alone: the runner's other processes, and the test run
	// above the child (which would lower it at sight), are not this test's to depend on.
	const child = async () => (await probe.processes())?.filter((q) => q.pid === busy.pid) ?? [];
	let first = [];
	for (let i = 0; i < 50 && !first.length; i++) {
		first = await child();
		if (!first.length) await new Promise((r) => setTimeout(r, 100));
	}
	assert.equal(first.length, 1, "the probe lists the busy child");
	// The real list's shape is under test, not how long work must stay busy: one reading is enough here.
	const pick = bulkPicker({ skip: () => [process.pid, probe.pid], marks: { ...HEAT, busyForMs: 0 } });
	assert.deepEqual(pick(first, { hot: true, since: Date.now() }), []);
	await new Promise((r) => setTimeout(r, 1500));
	const acts = pick(await child(), { hot: true, since: Date.now() });
	const mine = acts.find((a) => a.pid === busy.pid);
	assert.ok(mine, `the busy child is picked: ${JSON.stringify(acts.map((a) => a.pid))}`);
	assert.equal(mine.act, "slow");
	assert.match(mine.pause, /^bulk work at \d+ percent of one core while CPU is hot/);
	assert.equal(typeof mine.startKey, "string");
});

/**
 * A Mac that runs as the daemon wires it (engine, picker, relief), cool or hot, where a test run and a headless
 * browser start partway through, beside the owner's apps, a call and his sessions, all busy.
 */
async function sightMac({ cpuPct }) {
	let t = 0;
	const owner = [
		p(10, 1, "/Users/bob/.local/bin/claude --resume x"), // his interactive session
		p(12, 1, "/Users/bob/.local/bin/claude please run npm test"), // a session whose prompt names a test run
		p(30, 1, "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus"), // his app
		p(31, 1, "/Applications/zoom.us.app/Contents/MacOS/zoom.us"), // a call
		p(32, 1, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"), // his own browser
		p(33, 32, "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer) --type=renderer"),
		p(34, 1, "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"),
		p(35, 34, "-zsh"), // his shell
	];
	const later = [
		{ at: 100_500, ...p(11, 10, "/opt/homebrew/bin/node --test test/a.test.mjs") },
		{ at: 101_000, ...p(13, 11, "/opt/homebrew/bin/node /w/test/a.test.mjs") }, // a test file the runner started
		{ at: 200_250, ...p(40, 35, "/Users/bob/Library/Caches/ms-playwright/chromium_headless_shell-1200/chrome-mac/headless_shell --remote-debugging-pipe") },
		{ at: 200_700, ...p(41, 40, "/Users/bob/Library/Caches/ms-playwright/chromium-1200/chrome-mac/Chromium.app/Contents/Frameworks/Chromium Helper.app/Contents/MacOS/Chromium Helper --type=gpu-process") },
		{ at: 300_000, ...p(42, 10, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --no-startup-window") },
		{ at: 300_000, ...p(43, 35, "/opt/homebrew/bin/npm test") }, // a test run he started by hand
	];
	const busy = new Map();
	const procs = () => [...owner, ...later.filter((l) => l.at <= t)].map((q) => ({ ...q, cpuMs: (busy.get(q.pid) ?? 0) }));
	const acts = [];
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [] });
	const memMark = coolMark({ now: () => t });
	const relief = createRelief({
		now: () => t,
		act: async (item) => {
			acts.push({ at: t, act: item.act, pid: item.pid });
			return item.act === "slow" ? { slowed: true } : item.act === "pause" ? { paused: true } : item.act === "resume" ? { resumed: true } : {};
		},
	});
	const engine = createEngine({
		now: () => t,
		sample: () => ({ pressure: "normal", cpuPct, freePct: 50 }),
		processes: async () => procs(),
		onFast: async ({ processes }) => {
			await relief.run(pick(processes, { since: engine.state.cpuOverSince, hot: engine.state.cpuHot }), { pressed: memMark.pressed });
		},
	});
	for (let i = 0; i < 10 * 60; i++) {
		t += MARKS.tickMs;
		// Every process uses a whole core: the owner's ones too, so heat alone would pick them.
		for (const q of procs()) busy.set(q.pid, (busy.get(q.pid) ?? 0) + MARKS.tickMs);
		engine.tick();
		memMark.update(engine.state.memHot || engine.state.cpuHot);
		await engine.settled();
		await relief.resume(memMark.pressed, { cpuHot: engine.state.cpuHot });
	}
	return { acts, later };
}

for (const [name, cpuPct] of [["cool", 10], ["hot", 95]]) {
	test(`lowered-at-sight-${name}: a test run or a headless browser is on the low-power cores within 30 seconds of starting, and stays there`, async () => {
		const { acts, later } = await sightMac({ cpuPct });
		for (const l of later) {
			const slow = acts.find((a) => a.pid === l.pid && a.act === "slow");
			assert.ok(slow, `${l.command} is slowed: ${JSON.stringify(acts)}`);
			assert.ok(slow.at - l.at <= 30_000, `${l.command} slowed ${slow.at - l.at} ms after it started`);
			assert.equal(acts.filter((a) => a.pid === l.pid && a.act === "slow").length, 1, "slowed once");
			assert.ok(!acts.some((a) => a.pid === l.pid && a.act === "resume"), "never resumed when cool: it stays slowed until it exits");
		}
	});

	test(`owner-never-lowered-${name}: the owner's apps, calls, sessions and shell are never slowed or paused`, async () => {
		const { acts } = await sightMac({ cpuPct });
		const touched = new Set(acts.map((a) => a.pid));
		for (const pid of [10, 12, 30, 31, 32, 33, 34]) assert.ok(!touched.has(pid), `pid ${pid} untouched: ${JSON.stringify(acts.filter((a) => a.pid === pid))}`);
	});
}

test("sight-kind: test runs and headless browsers by their command line, and nothing else", () => {
	const yes = {
		"a test run": ["node --test", "/opt/homebrew/bin/node --test test/x.test.mjs", "/w/node_modules/.bin/vitest run", "node /w/node_modules/jest/bin/jest.js", "pnpm test", "npm run test", "swift test --package-path mac", "/usr/bin/xcodebuild -scheme App test", "python3 -m pytest -q", "cargo test", "node /w/node_modules/@playwright/test/cli.js test"],
		"a headless browser": ["/x/Google Chrome --headless=new", "/x/chrome-headless-shell --remote-debugging-pipe", "/x/headless_shell --no-sandbox"],
	};
	for (const [kind, cmds] of Object.entries(yes)) for (const c of cmds) assert.equal(sightKind(c), kind, c);
	for (const c of ["node build.mjs", "node --test-reporter=spec x.mjs", "npm run build", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "zsh", "/usr/bin/latest-tests-report"]) assert.equal(sightKind(c), null, c);
});

test("serving-never-slowed: a busy process that listens on a port is not slowed or paused while CPU is hot, and its busy test child is", () => {
	let t = 0;
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [], listening: () => new Set([20]) });
	const list = (cpu) => [
		p(20, 1, "/opt/homebrew/bin/node serve.mjs", { cpuMs: cpu * 4 }), // listens: serves others
		p(21, 20, "/opt/homebrew/bin/node --test suite.test.mjs", { cpuMs: cpu * 4 }), // its own busy test child
		p(22, 20, "/opt/homebrew/bin/node batch.mjs", { cpuMs: cpu * 4 }), // its own busy child
	];
	pick(list(0), { hot: false });
	for (const at of [30_000, 60_000, 90_000, HEAT.pauseAfterMs + 30_000]) {
		t = at;
		const acts = pick(list(at), { hot: true, since: 0 });
		assert.ok(!acts.some((a) => a.pid === 20), "the listener is left alone");
	}
	t = 0;
	const again = bulkPicker({ now: () => t, uid: UID, skip: () => [], listening: () => new Set([20]) });
	const first = again(list(0), { hot: false });
	t = 60_000;
	const later = again(list(60_000), { hot: true, since: 0 });
	assert.deepEqual([...first, ...later].map((a) => [a.pid, a.act]), [[21, "slow"], [22, "slow"]]);
});

test("serving-app-child: a direct child of an open app is never slowed", () => {
	let t = 0;
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [] });
	const list = (cpu) => [p(30, 1, "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus"), p(31, 30, "/usr/local/bin/helper-thing", { cpuMs: cpu * 4 }), p(32, 31, "/usr/local/bin/grandchild", { cpuMs: cpu * 4 })];
	pick(list(0), { hot: false });
	t = 60_000;
	assert.deepEqual(pick(list(60_000), { hot: true, since: 0 }).map((a) => a.pid), [32]);
});

test("busy-for-a-while: a process busy in one reading only is not slowed", () => {
	let t = 0;
	const pick = bulkPicker({ now: () => t, uid: UID, skip: () => [] });
	let cpu = 0;
	const list = (burst) => [p(20, 1, "/opt/homebrew/bin/node burst.mjs", { cpuMs: (cpu += burst ? 30_000 : 0) })];
	pick(list(false), { hot: true, since: 0 });
	t = 30_000;
	assert.deepEqual(pick(list(true), { hot: true, since: 0 }), [], "one busy reading");
	t = 60_000;
	assert.deepEqual(pick(list(false), { hot: true, since: 0 }), [], "idle again");
	t = 90_000;
	assert.deepEqual(pick(list(true), { hot: true, since: 0 }), [], "busy once more: the count began again");
	t = 120_000;
	assert.deepEqual(pick(list(true), { hot: true, since: 100_000 }).map((a) => a.act), ["slow"], "busy for 60 seconds");
});

test("cpu-slow-ends-with-spell: a slow made for CPU heat is undone when the CPU spell ends while memory is still hot", async () => {
	const acts = [];
	const relief = createRelief({ act: async (item) => (acts.push([item.act, item.pid]), item.act === "slow" ? { slowed: true } : item.act === "pause" ? { paused: true } : { resumed: true }) });
	await relief.run([{ ...p(20, 1, "/x/node a.mjs"), act: "slow", waste: true, cpu: true }, { ...p(21, 1, "/x/node b.mjs"), act: "pause", waste: true }], {});
	await relief.resume(() => true, { cpuHot: true });
	assert.deepEqual(acts, [["slow", 20], ["pause", 21]], "still hot: nothing resumed");
	await relief.resume(() => true, { cpuHot: false });
	assert.deepEqual(acts.slice(2), [["resume", 20]], "memory still hot: the CPU slow ends, the other hold stays");
	await relief.resume(() => false, { cpuHot: false });
	assert.deepEqual(acts.slice(3), [["resume", 21]]);
});

test("restart-releases-protected: a slowed process the rule now protects is back at normal speed after a restart", async () => {
	const dir = mkdtempSync(join(tmpdir(), "heat-"));
	const first = createRelief({ dir, act: async () => ({ slowed: true }) });
	await first.run([{ ...p(20, 1, "/x/node serve.mjs"), act: "slow", waste: true, cpu: true }, { ...p(21, 1, "/x/node batch.mjs"), act: "slow", waste: true, cpu: true }], {});
	const acts = [];
	const second = createRelief({ dir, act: async (item) => (acts.push([item.act, item.pid, item.was]), { resumed: true }) });
	const byPid = new Map([p(20, 1, "/x/node serve.mjs"), p(21, 1, "/x/node batch.mjs")].map((q) => [q.pid, q]));
	await second.release((held) => serves(byPid.get(held.pid), byPid, new Set([20])));
	assert.deepEqual(acts, [["resume", 20, ["slow"]]]);
	const third = createRelief({ dir, act: async () => ({}) });
	await third.release(() => false);
	rmSync(dir, { recursive: true, force: true });
});

test("listener-pids: the pids with a listening port or a bound local socket, never a connected end", async () => {
	const out = { "-iTCP": "p100\np101\n", "-U": "p200\nn/tmp/s.sock\np201\nn->0xabc\np202\nn\n" };
	const execImpl = (bin, args, opts, cb) => cb(null, args.includes("-iTCP") ? out["-iTCP"] : out["-U"]);
	assert.deepEqual([...(await listenerPids({ execImpl }))].sort(), [100, 101, 200]);
	assert.deepEqual([...(await listenerPids({ execImpl: (b, a, o, cb) => cb(Object.assign(new Error("x"), { code: 2 }), "") }))], []);
});

test("bulkPicker: over 400 processes, a test run and what runs under it are lowered at sight once, the same as by a picker that remembers nothing", () => {
	const list = Array.from({ length: 400 }, (_, i) => p(1000 + i, i % 3 ? 1 : 1000, `/usr/libexec/daemon-${i % 9} --arg ${i}`, { startKey: `s${i}` }));
	list.push(p(2000, 1, "/usr/local/bin/node --test test/a.test.mjs"), p(2001, 2000, "/usr/local/bin/node worker.mjs"), p(2002, 1, "/Applications/Foo.app/Contents/MacOS/Foo"));
	const shape = (acts) => acts.map((a) => [a.pid, a.act, a.pause]).sort((x, y) => x[0] - y[0]);
	const kept = bulkPicker({ uid: UID, skip: () => [] });
	const first = shape(kept(list, { hot: false }));
	assert.deepEqual(first.map((a) => a[0]), [2000, 2001]);
	// A later pass, on the same commands, finds the same and acts on nothing twice.
	assert.deepEqual(kept(list.map((q) => ({ ...q })), { hot: false }), []);
	// Another picker, whose memory starts empty, gives the same acts for the same list.
	assert.deepEqual(shape(bulkPicker({ uid: UID, skip: () => [] })(list, { hot: false })), first);
	// A command that now names a test run is read anew, not taken from what it was.
	const changed = list.map((q) => (q.pid === 1005 ? { ...q, command: "/usr/local/bin/node --test x.test.mjs" } : q));
	assert.deepEqual(shape(kept(changed, { hot: false })).map((a) => a[0]), [1005]);
});
