// The one background process: one instance (a second start exits), a lock of a dead engine is taken, and a
// session's end becomes a slow-loop reason once its process has exited.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, readdirSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { MARKS } from "../src/engine.mjs";
import { statusFile } from "../src/status.mjs";
import { OVER_CODE, endedSessions, holdsLock, noteSessionEnd, runDaemon, takeLock, verdictFile } from "../src/daemon.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));

test("lock: one holder; a live holder refuses a second, a dead one's lock is taken", () => {
	const dir = mkdtempSync(join(tmpdir(), "lock-"));
	const alive = new Set([100]);
	const isAlive = (pid) => alive.has(pid);
	assert.equal(takeLock(dir, 100, isAlive), true);
	assert.equal(takeLock(dir, 200, isAlive), false);
	assert.equal(holdsLock(dir, 100), true);
	alive.delete(100);
	assert.equal(takeLock(dir, 200, isAlive), true);
	assert.equal(holdsLock(dir, 100), false);
	assert.equal(holdsLock(dir, 200), true);
});

test("session-end: a notice becomes an ended session only once its process has exited", () => {
	const dir = mkdtempSync(join(tmpdir(), "ended-"));
	const alive = new Set([11, 12]);
	noteSessionEnd(dir, 11);
	noteSessionEnd(dir, 12);
	const opts = { alive: (p) => alive.has(p) };
	assert.deepEqual(endedSessions(dir, opts), []);
	alive.delete(11);
	assert.deepEqual(endedSessions(dir, opts), [11]);
	assert.deepEqual(endedSessions(dir, opts), []);
	// A notice of a process still alive a day later is dropped (its id may be reused).
	const old = new Date(Date.now() - 25 * 60 * 60 * 1000);
	utimesSync(join(dir, "ended", "12"), old, old);
	assert.deepEqual(endedSessions(dir, opts), []);
	assert.deepEqual(readdirSync(join(dir, "ended")), []);
});

test("cli-session-end: the command leaves the notice for the given process", () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	const r = spawnSync(process.execPath, [BIN, "session-end", "--pid", "777"], { encoding: "utf8", env: { ...process.env, HOME: home } });
	assert.equal(r.status, 0, r.stderr);
	assert.ok(existsSync(join(home, ".swarmjanitor", "ended", "777")));
	assert.equal(spawnSync(process.execPath, [BIN, "session-end", "--pid", "x"], { env: { ...process.env, HOME: home } }).status, 64);
});

const waitFor = async (ok, ms = 20_000) => {
	const end = Date.now() + ms;
	while (!ok()) {
		if (Date.now() > end) throw new Error("timed out");
		await new Promise((r) => setTimeout(r, 50));
	}
};

test("one-instance: a second start exits while the first runs; the first stops on SIGTERM and frees the lock", async () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	// No probe: the engine still runs on CPU and disk.
	const env = { ...process.env, HOME: home, SWARMJANITOR_PROBE: join(home, "none") };
	const lock = join(home, ".swarmjanitor", "engine.pid");
	const first = spawn(process.execPath, [BIN, "run"], { env, stdio: ["ignore", "pipe", "pipe"] });
	let out = "";
	first.stdout.on("data", (d) => (out += d));
	const exited = new Promise((r) => first.on("exit", (code) => r(code)));
	await waitFor(() => existsSync(lock) && readFileSync(lock, "utf8") === String(first.pid));

	const second = spawnSync(process.execPath, [BIN, "run"], { env, encoding: "utf8", timeout: 30_000 });
	assert.equal(second.status, 0, second.stderr);
	assert.match(second.stdout, /"exit":"already running"/);
	assert.equal(readFileSync(lock, "utf8"), String(first.pid));

	await waitFor(() => /"loop":"fast"/.test(out));
	// The verdict file: one word, cool on a quiet test Mac or hot, rewritten while the engine runs.
	const verdict = join(home, ".swarmjanitor", "verdict");
	assert.equal(verdictFile(join(home, ".swarmjanitor")), verdict);
	assert.match(readFileSync(verdict, "utf8"), /^(hot|cool)\n$/);
	utimesSync(verdict, 0, 0);
	await waitFor(() => statSync(verdict).mtimeMs > 0);
	// The self line comes at the start and then each minute.
	const self = JSON.parse(out.split("\n").find((l) => l.includes('"self"'))).self;
	assert.ok(self.rssMb > 0 && self.rssMb <= MARKS.selfMaxMb && self.peakMb >= self.rssMb, JSON.stringify(self));
	first.kill("SIGTERM");
	assert.equal(await exited, 0);
	assert.equal(existsSync(lock), false);
});

test("self-over: the engine stops with code 75 when its own memory goes over the mark, and frees the lock", async () => {
	const dir = mkdtempSync(join(tmpdir(), "over-"));
	const lines = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	try {
		// Stand-in guards: the test never reads top or walks the real home folder.
		const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
		const code = await runDaemon({ dir, marks: { ...MARKS, selfMaxMb: 1 }, log: (o) => lines.push(o), guards });
		assert.equal(code, OVER_CODE);
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	assert.ok(lines.some((l) => /^memory \d+ MB is over 1 MB$/.test(l.stop ?? "")), JSON.stringify(lines));
	assert.equal(existsSync(join(dir, "engine.pid")), false);
});

test("hour-line: the engine writes its own CPU as a percent of one core once per window", async () => {
	const dir = mkdtempSync(join(tmpdir(), "self-"));
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const running = runDaemon({ dir, marks: { ...MARKS, selfHourMs: 300 }, log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => lines.filter((l) => l.selfHour).length >= 2 || lines.some((l) => l.stop));
	} finally {
		process.emit("SIGTERM");
	}
	assert.equal(await running, 0, JSON.stringify(lines));
	const selves = lines.filter((l) => l.selfHour).map((l) => l.selfHour);
	for (const s of selves) {
		assert.ok(s.windowMs >= 250 && s.windowMs < 5000, String(s.windowMs));
		assert.ok(Number.isFinite(s.pct) && s.pct >= 0, String(s.pct));
		assert.equal(s.over, s.pct > 1);
	}
	assert.ok(selves[1].cpuMs >= selves[0].cpuMs);
});

test("canary-daemon: the plant runs the slow loop at once and one canary line follows; a halt pauses the slow loop", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const run = async (canary, done) => {
		const dir = mkdtempSync(join(tmpdir(), "canary-daemon-"));
		const lines = [];
		process.env.SWARMJANITOR_PROBE = join(dir, "none");
		// No rule: the walk is the canary's alone, never this Mac's real temp folders.
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), log: (o) => lines.push(o), guards, ...(canary ? { canary: canary(dir) } : {}) });
		try {
			await waitFor(() => done(lines));
		} finally {
			process.emit("SIGTERM");
			await running;
		}
		return { dir, lines };
	};
	try {
		const { dir, lines } = await run(null, (l) => l.some((o) => o.canary));
		assert.ok(lines.some((o) => o.loop === "slow" && o.reason === "canary"), JSON.stringify(lines));
		assert.deepEqual(lines.find((o) => o.canary).canary, { planted: 3, survived: 3, lost: [] });
		assert.equal(existsSync(join(dir, "canary")), false);
		// The walk wrote the status file for the Mac app, and the canary's folders are no one's row.
		const status = JSON.parse(readFileSync(statusFile(dir), "utf8"));
		assert.ok(Array.isArray(status.rows) && !Number.isNaN(Date.parse(status.at)), JSON.stringify(status));
		assert.ok(!JSON.stringify(status.rows).includes(join(dir, "canary")));

		const halted = () => {
			let once = true;
			return { halted: () => true, tick: () => once && !(once = false), finder: async () => [], afterRun: async () => {}, stop() {} };
		};
		const paused = await run(halted, (l) => l.some((o) => o.paused));
		assert.equal(paused.lines.find((o) => o.paused).paused, "canary lost; run swarmjanitor resume");
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
});

test("memory-spell: the engine logs one memory-spell line when the kernel's pressure goes to warn and back", async () => {
	const dir = mkdtempSync(join(tmpdir(), "spell-daemon-"));
	// A stand-in probe: warn at once, normal after 2.5 seconds; an empty process list and its own CPU on request.
	const probe = join(dir, "probe.mjs");
	writeFileSync(
		probe,
		`#!${process.execPath}
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
say({ pressure: 2 });
setTimeout(() => say({ pressure: 1 }), 2500);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { for (const l of d.split("\\n")) if (l === "procs") say({ procs: [] }); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
`,
	);
	chmodSync(probe, 0o755);
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = probe;
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	// No rule: no slow walk of this Mac's real temp folders holds up the tick that ends the spell.
	const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => lines.some((l) => l.memorySpell || l.stop));
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const spell = lines.find((l) => l.memorySpell)?.memorySpell;
	assert.ok(spell, JSON.stringify(lines));
	assert.equal(spell.peak, "warn");
	assert.ok(spell.sec >= 1 && spell.sec <= 5, String(spell.sec));
	assert.deepEqual([spell.freedMb, spell.handSteps], [0, []]);
	assert.equal(existsSync(join(dir, "spell.json")), false);
});

test("board-apps: with a board set in settings.json, the daemon ends an app left by a finished board job and keeps a live job's app", async () => {
	const dir = mkdtempSync(join(tmpdir(), "board-daemon-"));
	const worktrees = join(dir, "wt");
	const db = join(dir, "board.db");
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE runs (id TEXT, state TEXT)");
	d.exec("INSERT INTO runs VALUES ('run-over', 'done'), ('run-live', 'running')");
	d.close();
	writeFileSync(join(dir, "settings.json"), JSON.stringify({ boards: [{ db, worktrees }] }));
	const app = (run) => join(worktrees, "demo-repo", run, ".proof", "Proof.app", "Contents", "MacOS", "Proof");
	const old = Date.now() - 60 * 60_000;
	const procs = [
		{ pid: 91700, ppid: 1, uid: process.getuid(), startMs: old, rssKb: 10_240, cpuMs: 5, command: `${app("run-over")} --serve` },
		{ pid: 91710, ppid: 1, uid: process.getuid(), startMs: old, rssKb: 10_240, cpuMs: 5, command: `${app("run-live")} --serve` },
	];
	// A stand-in probe: normal pressure, the two apps on each process-list request.
	const probe = join(dir, "probe.mjs");
	writeFileSync(
		probe,
		`#!${process.execPath}
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
say({ pressure: 1 });
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { for (const l of d.split("\\n")) if (l === "procs") say({ procs: ${JSON.stringify(procs)} }); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
`,
	);
	chmodSync(probe, 0o755);
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = probe;
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const running = runDaemon({ dir, log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => lines.some((l) => (l.loop === "fast" && l.rules) || l.stop));
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const fast = lines.find((l) => l.loop === "fast" && l.rules);
	assert.ok(fast, JSON.stringify(lines));
	assert.deepEqual(fast.rules["gone-job-app"], { candidates: 2, goes: 1 }, JSON.stringify(fast));
	const ends = lines.filter((l) => l.would === "end").map((l) => l.name);
	assert.ok(ends.includes(91700), JSON.stringify(lines));
	assert.ok(!ends.includes(91710), JSON.stringify(lines));
});
