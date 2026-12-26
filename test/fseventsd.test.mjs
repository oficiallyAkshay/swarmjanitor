// The fseventsd guard (src/fseventsd.mjs), with Virama's tests carried over, and the guards beside the loops
// (src/guards.mjs): one `top` a minute, the restart past 200 MB, deletes paused while fseventsd is over it.

import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createFseventsd, LEGACY_RESTART, LOG_SHOW, RESTART_FLAG, restartCommand } from "../src/fseventsd.mjs";
import { createGuards, GUARD_MARKS } from "../src/guards.mjs";
import { memoryReading } from "../src/memreader.mjs";

// Captured from `top -l 1 -stats pid,command,mem` on a Mac.
const topOf = (mem) => `Processes: 600 total, 2 running, 598 sleeping, 2874 threads
PhysMem: 14G used (3301M wired, 2197M compressor), 1343M unused.

PID    COMMAND          MEM
99955  searchpartyusera 14M
14256  fseventsd        ${mem}
`;
const LOG_LINES = `Timestamp               Ty Process[PID:TID]
2026-12-02 21:12:10.964 A  fseventsd[14256:1123e1d0] (libsystem_info.dylib) Resolve user group list
2026-12-02 21:13:24.190 E  fseventsd[14256:1123efa7] failed to send message to client
2026-12-02 21:13:30.007 E  fseventsd[14256:11240534] SLOWDOWN: client is slow
`;

/** The guard's settings as Virama's tests had them (Virama's default limit, 500 MB), in a scratch settings folder. */
function config(extra = {}) {
	const dir = mkdtempSync(join(tmpdir(), "swarmjanitor-fsev-"));
	return { dir, cfg: { logPath: join(dir, "engine.log"), dryRun: false, fseventsdRestart: true, fseventsdRestartMb: 500, fseventsdLogMb: 100, fseventsdRestartMinGapSec: 3600, ...extra } };
}

const RESTART = Object.freeze(["/Applications/Swarm Janitor.app/Contents/MacOS/Swarm Janitor", RESTART_FLAG]);

function setup(extra = {}) {
	const { dir, cfg } = config(extra);
	const state = { mem: "600M", restartCode: 0, legacyCode: 1, t: 1_000_000, timers: [], runs: [], lines: [] };
	const sys = {
		run(argv, opts = {}) {
			state.runs.push(argv);
			if (argv === LOG_SHOW) writeFileSync(opts.outFile, LOG_LINES);
			if (state.startFails && argv === RESTART) return false;
			opts.onExit?.(argv === RESTART ? state.restartCode : argv === LEGACY_RESTART ? state.legacyCode : 0);
			return true;
		},
	};
	// The one `top` reader, counted: fseventsd runs no `top` of its own.
	const top = async () => (state.tops++, state.mem === null ? null : topOf(state.mem));
	const readMb = async () => {
		const text = await top();
		return text === null ? null : memoryReading(text).fseventsdMb;
	};
	state.tops = 0;
	const deps = { sys, top, readMb, judge: () => ({ remove: true }), restartCommand: () => (state.noApp ? null : RESTART), log: (l) => state.lines.push(l), now: () => state.t, later: (fn) => state.timers.push(fn) };
	const f = createFseventsd(cfg, deps);
	// The minute's reading, as the guard hands it over.
	f.read = () => f.sample(state.mem === null ? null : memoryReading(topOf(state.mem)).fseventsdMb);
	return { cfg, dir, state, deps, f };
}

const restarts = (s) => s.runs.filter((a) => a === RESTART).length;
const legacies = (s) => s.runs.filter((a) => a === LEGACY_RESTART).length;

test("top's MEM column, compressed memory included, reads as MB", () => {
	const mb = (text) => memoryReading(text).fseventsdMb;
	assert.equal(mb(topOf("9792K")), 10);
	assert.equal(mb(topOf("5087M+")), 5087);
	assert.equal(mb(topOf("1.5G-")), 1536);
	assert.equal(mb(topOf("2097152B")), 2);
	assert.equal(mb("PID COMMAND MEM\n1 launchd 20M\n"), null);
});

test("a reading above fseventsdRestartMb restarts fseventsd once", async () => {
	const { f, state } = setup();
	f.read();
	assert.equal(restarts(state), 1);
	assert.ok(state.runs.indexOf(LOG_SHOW) < state.runs.indexOf(RESTART), "the cause is saved before the restart");
	state.mem = "12M";
	await state.timers.shift()();
	const done = state.lines.find((l) => l.action === "fseventsd-restart");
	assert.deepEqual([done.result, done.beforeMb, done.afterMb], ["restarted", 600, 12]);
	assert.equal(f.state().mb, 12);
	assert.equal(f.state().lastRestartAt, new Date(state.t).toISOString());
});

test("a second restart within fseventsdRestartMinGapSec does not run", () => {
	const { f, state, cfg, deps } = setup();
	f.read();
	state.t += 3599_000;
	f.read();
	assert.equal(restarts(state), 1);
	// An engine restart reads the last attempt back, so it cannot shorten the gap.
	const again = createFseventsd(cfg, deps);
	again.sample(memoryReading(topOf(state.mem)).fseventsdMb);
	assert.equal(restarts(state), 1);
	state.t += 1000;
	f.read();
	assert.equal(restarts(state), 2, "after the gap it may run again");
});

test("a failed restart is logged once and waits for the gap", () => {
	const { f, state } = setup();
	state.restartCode = 1;
	f.read();
	f.read();
	assert.equal(restarts(state), 1);
	assert.deepEqual(state.lines.filter((l) => l.action === "fseventsd-restart").map((l) => l.result), ["failed: 1"]);
	const s2 = setup();
	s2.state.startFails = true;
	s2.f.read();
	assert.deepEqual(s2.state.lines.filter((l) => l.action === "fseventsd-restart").map((l) => l.result), ["failed to start"]);
});

test("a reading above fseventsdLogMb saves the fseventsd log lines", () => {
	const { f, state, dir } = setup();
	state.mem = "150M";
	f.read();
	f.read();
	assert.equal(state.runs.filter((a) => a === LOG_SHOW).length, 1, "once per crossing");
	assert.equal(restarts(state), 0);
	const saved = readFileSync(join(dir, "fseventsd-clients.log"), "utf8");
	assert.match(saved, /fseventsd 150 MB/);
	assert.match(saved, /failed to send/);
	assert.match(saved, /SLOWDOWN/);
	assert.doesNotMatch(saved, /Resolve user group list/);
	assert.ok(!existsSync(join(dir, "fseventsd-log.txt")), "the raw lines are not kept");
	assert.deepEqual(state.lines.map((l) => [l.action, l.lines]), [["fseventsd-log", 2]]);
	state.mem = "50M";
	f.read();
	state.mem = "150M";
	f.read();
	assert.equal(state.runs.filter((a) => a === LOG_SHOW).length, 2, "a new crossing saves again");
});

test("a dry run and fseventsdRestart: false restart nothing", () => {
	const dry = setup({ dryRun: true });
	dry.f.read();
	assert.equal(restarts(dry.state), 0);
	assert.ok(dry.state.lines.some((l) => l.action === "fseventsd-restart" && l.result === "dry-run"));
	assert.equal(dry.f.state().lastRestartAt, null);
	const off = setup({ fseventsdRestart: false });
	off.f.read();
	assert.equal(restarts(off.state), 0);
	assert.equal(off.f.state().limitMb, null);
	const gone = setup();
	for (const mem of [null, "x"]) {
		gone.state.mem = mem;
		gone.f.read();
		assert.deepEqual([gone.f.state().mb, restarts(gone.state)], [null, 0], "no reading, no action");
	}
});

test("the only sudo command is the old one-command restart, tried without a password, and no rule is written", () => {
	// Every command the code runs with sudo, read from the source.
	const root = new URL("..", import.meta.url).pathname;
	const files = [...readdirSync(join(root, "src"), { recursive: true }).map((f) => join("src", f)), ...readdirSync(join(root, "bin")).map((f) => join("bin", f))].filter((f) => f.endsWith(".mjs"));
	const found = [];
	const admin = [];
	for (const f of files) {
		readFileSync(join(root, f), "utf8").split("\n").forEach((line) => {
			if (/["'`](\/usr\/bin\/)?sudo["'` ]/.test(line)) found.push(f);
			if (/with administrator privileges/.test(line)) admin.push(f);
		});
	}
	assert.deepEqual([...new Set(found)], ["src/fseventsd.mjs"], "sudo appears only in the old restart command");
	assert.deepEqual(LEGACY_RESTART, ["sudo", "-n", "/usr/bin/killall", "fseventsd"]);
	// Nothing asks for administrator rights through a script: the Spotlight helper is the Mac app's signed launch daemon.
	assert.deepEqual(admin, []);
	assert.deepEqual(RESTART, ["/Applications/Swarm Janitor.app/Contents/MacOS/Swarm Janitor", "--fseventsd-restart"]);
});

/** The guards on a fake clock, with fseventsd at `mem` and a counted Spotlight check. */
function guardSetup(mem) {
	const s = setup();
	s.state.mem = mem;
	s.state.checks = 0;
	const g = createGuards({ dir: s.dir, home: "/nowhere", restartCommand: s.deps.restartCommand, sys: s.deps.sys, top: s.deps.top, spotlight: async () => s.state.checks++, now: () => s.state.t, later: s.deps.later, log: s.deps.log });
	const tick = async (ms = 1000) => {
		g.tick();
		await g.settled();
		s.state.t += ms;
	};
	return { ...s, g, tick };
}

test("the guards read top once a minute, restart fseventsd past 200 MB, and check Spotlight at start and every 6 hours", async () => {
	assert.equal(GUARD_MARKS.fseventsdRestartMb, 200, "the live mark on the dev Mac");
	const { g, state, tick } = guardSetup("150M");
	for (let i = 0; i < 120; i++) await tick();
	assert.equal(state.tops, 2, "one reading in each of the two minutes");
	assert.equal(restarts(state), 0, "150 MB is under the mark");
	assert.equal(g.fseventsd().mb, 150);
	assert.equal(state.checks, 1, "the Spotlight check runs at start");
	state.mem = "201M";
	for (let i = 0; i < 3600; i++) await tick();
	assert.equal(restarts(state), 1, "past 200 MB it restarts once");
	assert.equal(state.checks, 1, "and no second check within the hour");
	for (let i = 0; i < GUARD_MARKS.spotlightEveryMs / 1000; i++) await tick();
	assert.equal(state.checks, 2, "and one more once its interval is out");
	assert.equal(state.runs.filter((a) => a[0] === "top").length, 0, "top runs only through the one reader");
});

test("a restart within the hour of the last Spotlight check waits out its interval, and each check's time is handed on", async () => {
	const s = setup();
	s.state.mem = "150M";
	const start = s.state.t;
	const run = async (spotlightAt, seconds) => {
		let checks = 0;
		const kept = [];
		const g = createGuards({ dir: s.dir, home: "/nowhere", restartCommand: s.deps.restartCommand, sys: s.deps.sys, top: s.deps.top, spotlight: async () => checks++, spotlightAt, onSpotlight: (at) => kept.push(at), now: () => s.state.t, later: s.deps.later, log: s.deps.log });
		for (let i = 0; i < seconds; i++) {
			g.tick();
			await g.settled();
			s.state.t += 1000;
		}
		return { checks, kept };
	};
	// The last engine checked 20 minutes before this start: none in the first 39 minutes, one when the interval is out.
	const at = start - 20 * 60_000;
	assert.deepEqual(await run(at, 39 * 60), { checks: 0, kept: [] });
	s.state.t = start;
	assert.deepEqual(await run(at, (GUARD_MARKS.spotlightEveryMs - 19 * 60_000) / 1000), { checks: 1, kept: [at + GUARD_MARKS.spotlightEveryMs] });
	// A check over two intervals ago, none on record, or a time ahead of the clock: a minute after the start, as before.
	for (const last of [start - 2 * GUARD_MARKS.spotlightEveryMs, null, undefined, start + 5 * 60_000, "soon"]) {
		s.state.t = start;
		assert.deepEqual(await run(last, 120), { checks: 1, kept: [start + GUARD_MARKS.spotlightFirstMs] }, String(last));
	}
});

test("the Spotlight search, about 10 s of CPU, runs at most once in 6 hours", () => {
	assert.ok(GUARD_MARKS.spotlightEveryMs >= 6 * 60 * 60_000);
});

test("deletes pause while fseventsd is over 200 MB, and go on once it is back under", async () => {
	const { g, state, tick } = guardSetup("120M");
	assert.equal(g.deletesPaused(), false, "no reading yet: nothing to pause for");
	await tick(60_000);
	assert.equal(g.deletesPaused(), false);
	state.restartCode = 1; // the restart fails: fseventsd stays big
	state.mem = "450M";
	await tick(60_000);
	assert.equal(g.deletesPaused(), true);
	state.mem = "180M";
	await tick(60_000);
	assert.equal(g.deletesPaused(), false);
});

test("with no app, or the helper off, and the old rule present, the guard restarts fseventsd with the old command", async () => {
	const none = setup();
	none.state.noApp = true;
	none.state.legacyCode = 0;
	none.f.read();
	assert.equal(restarts(none.state), 0);
	assert.equal(legacies(none.state), 1);
	none.state.mem = "12M";
	await none.state.timers.shift()();
	assert.deepEqual(none.state.lines.filter((l) => l.action === "fseventsd-restart").map((l) => [l.result, l.afterMb]), [["restarted", 12]]);
	const off = setup();
	off.state.restartCode = 69;
	off.state.legacyCode = 0;
	off.f.read();
	assert.equal(restarts(off.state), 1, "the helper is asked first");
	assert.equal(legacies(off.state), 1, "then the old command, once");
	assert.equal(off.state.timers.length, 1);
});

test("with neither the helper nor the old rule, the fault is named once and the old command is not retried inside the gap", () => {
	assert.equal(restartCommand("/nowhere"), null);
	const none = setup();
	none.state.noApp = true;
	none.f.read();
	none.state.t += 3600_000;
	none.f.read();
	assert.equal(restarts(none.state), 0);
	assert.equal(legacies(none.state), 2, "once for each restart try, the gap between them");
	assert.deepEqual(none.state.lines.filter((l) => l.action === "fseventsd-restart").map((l) => l.result.slice(0, 9)), ["no helper"], "named once while the crossing lasts");
	const off = setup();
	off.state.restartCode = 69;
	off.f.read();
	off.state.t += 60_000;
	off.f.read();
	assert.equal(legacies(off.state), 1, "the gap holds the next try");
	assert.match(off.state.lines.find((l) => l.action === "fseventsd-restart").result, /^no helper/);
});

test("with the helper on, only the helper is used", async () => {
	const on = setup();
	on.f.read();
	assert.equal(restarts(on.state), 1);
	assert.equal(legacies(on.state), 0);
	const failing = setup();
	failing.state.restartCode = 1;
	failing.f.read();
	assert.equal(legacies(failing.state), 0, "a helper that fails is not followed by sudo");
	assert.equal(failing.state.lines.find((l) => l.action === "fseventsd-restart").result, "failed: 1");
});

test("deletes never stay paused past the bound when fseventsd stays over its mark", async () => {
	const { g, state, tick } = guardSetup("600M");
	state.noApp = true;
	await tick();
	assert.equal(g.deletesPaused(), true, "paused at first");
	state.t += GUARD_MARKS.fseventsdPauseMaxMs;
	assert.equal(g.deletesPaused(), false, "released after the bound");
	assert.equal(state.lines.filter((l) => l.result?.startsWith("deletes resume")).length, 1);
	g.deletesPaused();
	assert.equal(state.lines.filter((l) => l.result?.startsWith("deletes resume")).length, 1, "named once");
	state.mem = "10M";
	for (let i = 0; i < 61; i++) await tick();
	assert.equal(g.deletesPaused(), false);
});

test("the guards read top every 5 minutes while fseventsd is under 50 MB, and every minute from 50 MB up", async () => {
	const calm = guardSetup("30M");
	for (let i = 0; i < 900; i++) await calm.tick();
	assert.equal(calm.state.tops, 3, "readings at 0, 5 and 10 minutes");
	const warm = guardSetup("60M");
	for (let i = 0; i < 300; i++) await warm.tick();
	assert.equal(warm.state.tops, 5, "one reading a minute");
	calm.state.mem = "60M";
	for (let i = 0; i < 300; i++) await calm.tick();
	assert.ok(calm.state.tops >= 6, "a reading at 50 MB or more brings back the minute");
});
