// The one background process: one instance (a second start exits), a lock of a dead engine is taken, and a
// session's end becomes a slow-loop reason once its process has exited.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { haltFile, isHalted, resume } from "../src/canary.mjs";
import { ENGINE_NODE_FLAGS, MARKS } from "../src/engine.mjs";
import { JUDGE_KINDS } from "../src/judge.mjs";
import { RULES_DIR, loadRules, rulesFile } from "../src/rules.mjs";
import { statusFile } from "../src/status.mjs";
import { historyFile, readHistory } from "../src/history.mjs";
import { OVER_CODE, endedSessions, engineLook, heldRoots, holdsLock, noteSessionEnd, runDaemon, takeLock, verdictFile } from "../src/daemon.mjs";
import { openCache } from "../src/cache.mjs";
import { get } from "./_lib/openapi.mjs";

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
	// Every rule off: the engine acts for real, and no walk may reach this Mac's real temp folders.
	const { rules } = await loadRules(RULES_DIR, JUDGE_KINDS);
	mkdirSync(join(home, ".swarmjanitor"));
	writeFileSync(rulesFile(join(home, ".swarmjanitor")), JSON.stringify(Object.fromEntries(rules.map((r) => [r.name, { on: false }]))));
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
	// `run` started again in place under the engine's node options: the same process id holds the lock.
	const start = JSON.parse(out.split("\n").find((l) => l.includes('"start"')));
	assert.equal(start.start, first.pid);
	for (const flag of ENGINE_NODE_FLAGS) assert.ok(start.node.includes(flag), JSON.stringify(start));
	// What the start cost, in ms of the engine's own CPU: a real process has used some before its start line.
	assert.ok(Number.isInteger(start.cpuMs) && start.cpuMs > 0, JSON.stringify(start));
	// Beside its lock, the code it started from, which `swarmjanitor update` compares with the installed copy.
	assert.deepEqual(JSON.parse(readFileSync(join(home, ".swarmjanitor", "engine.json"), "utf8")), { pid: first.pid, code: start.commit });
	assert.match(start.commit, /^[0-9a-f]{40}$/);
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

test("stop-in-time: work that never ends does not hold up a stop, is named in the log, and the lock is freed", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hang-"));
	const lines = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const never = new Promise(() => {});
	let restored = false;
	const t0 = Date.now();
	try {
		const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {}, stop: async () => (restored = true) };
		const report = { act() {}, sawFast() {}, sawSlow() {}, tick() {}, stop: () => never, settled: () => never };
		const code = await runDaemon({ dir, marks: { ...MARKS, selfMaxMb: 1, stopWaitMs: 200 }, log: (o) => lines.push(o), guards, report });
		assert.equal(code, OVER_CODE);
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	assert.ok(Date.now() - t0 < 10_000);
	assert.ok(lines.some((l) => l.stop === "not waited for" && l.what === "report"), JSON.stringify(lines));
	assert.equal(restored, true, "the paused services still come back");
	assert.equal(existsSync(join(dir, "engine.pid")), false);
});

test("hour-line: the engine writes its own CPU as a percent of one core once per window", async () => {
	const dir = mkdtempSync(join(tmpdir(), "self-"));
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	// No rule: the engine acts for real, and no walk may reach this Mac's real temp folders.
	const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), marks: { ...MARKS, selfHourMs: 300 }, log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => (lines.filter((l) => l.selfHour).length >= 2 && lines.some((l) => l.diskHour)) || lines.some((l) => l.stop));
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
	const disks = lines.filter((l) => l.diskHour).map((l) => l.diskHour);
	assert.ok(disks.length >= 1, JSON.stringify(lines));
	for (const d of disks) {
		assert.ok(d.freePct > 0 && d.freePct <= 100 && d.minPct <= d.freePct, JSON.stringify(d));
		assert.equal(d.lowMarkPct, MARKS.diskLowPct);
	}
});

test("hour-restart: a restart keeps the hour mark, and the compare line comes once an hour has passed since the saved time", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hour-restart-"));
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const marks = { ...MARKS, selfHourMs: 1500 };
	const start = async (until) => {
		const lines = [];
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), marks, log: (o) => lines.push(o), guards });
		try {
			await waitFor(until(lines));
		} finally {
			process.emit("SIGTERM");
		}
		assert.equal(await running, 0, JSON.stringify(lines));
		return lines;
	};
	const t0 = Date.now();
	// First engine: stopped within the hour, so no compare line.
	const first = await start((lines) => () => (lines.some((l) => l.start) && Date.now() - t0 > 700) || lines.some((l) => l.stop));
	assert.equal(first.some((l) => l.compare), false);
	const mark = readFileSync(join(dir, "cache.json"), "utf8").match(/"hourAt":(\d+)/)?.[1];
	assert.ok(mark, "the hour mark is kept");
	// Second engine: starts within the hour; its mark is the first one, and its hour line comes before a full hour of its own.
	const t1 = Date.now();
	const second = await start((lines) => () => lines.some((l) => l.compare) || lines.some((l) => l.stop));
	assert.ok(second.some((l) => l.compare), JSON.stringify(second));
	assert.ok(Date.now() - t1 < 1500, "less than an hour of the second engine's own");
	assert.ok(Number(mark) <= t1);
	assert.ok(Number(readFileSync(join(dir, "cache.json"), "utf8").match(/"hourAt":(\d+)/)[1]) > Number(mark));
});

test("canary-after-plant: a canary planted while a walk runs is judged only by a walk that starts after the plant", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const dir = mkdtempSync(join(tmpdir(), "canary-late-"));
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	// A session that has ended: the first tick starts a session-end walk, and the canary is planted in the same tick, after it began.
	noteSessionEnd(dir, spawnSync("/usr/bin/true").pid);
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const lines = [];
	// Each walk notes whether a canary was planted when it began, and the canary line names the walk it came in.
	const walks = [];
	const look = async () => {
		walks.push(existsSync(join(dir, "canary")));
		return { cwds: [], openPaths: [], procs: [] };
	};
	// No disk mark: a host disk under 20 percent free must not start a disk-low walk before the session-end one.
	const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), look, marks: { ...MARKS, diskLowPct: 0, walkRestMs: 0 }, log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => lines.some((o) => o.canary));
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const order = lines.filter((o) => o.loop === "slow" || o.canary).map((o) => (o.canary ? "canary-line" : `slow:${o.reason}`));
	assert.deepEqual(order.slice(0, 3), ["slow:session-end", "canary-line", "slow:canary"], JSON.stringify(lines));
	assert.deepEqual(walks.slice(0, 2), [false, true]);
	assert.deepEqual(lines.find((o) => o.canary).canary, { planted: 3, survived: 3, lost: [] });
});

test("canary-alone: the canary walk judges the canaries alone, and the real folders' cached verdicts and status stay", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const dir = mkdtempSync(join(tmpdir(), "canary-alone-"));
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	// The last real walk began a minute ago and kept one folder: a restart on new code runs only the canary walk.
	const cache = openCache(dir);
	cache.data.verdicts["/nowhere/kept-folder"] = { print: "1:2:3", keep: "a git checkout with no remote", question: 4, at: 1 };
	cache.data.walkedAt = Date.now() - 60_000;
	cache.save();
	writeFileSync(statusFile(dir), '{"at":"2026-01-01T00:00:00.000Z","rows":[]}\n');
	const rulesDir = mkdtempSync(join(tmpdir(), "rules-"));
	globalThis.canaryAloneFinds = 0;
	writeFileSync(join(rulesDir, "counted.mjs"), `export default { name: "counted", about: "a rule that counts its finds", subject: "folder", owner: "session", rebuildable: false, act: "remove", on: true, marks: {}, async find() { globalThis.canaryAloneFinds++; return []; }, idle: () => null };\n`);
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const lines = [];
	const running = runDaemon({ dir, rulesDir, marks: { ...MARKS, diskLowPct: 0, walkRestMs: 0 }, log: (o) => lines.push(o), guards });
	try {
		await waitFor(() => lines.some((o) => o.loop === "slow" && o.reason === "canary"));
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	assert.deepEqual(lines.find((o) => o.canary).canary, { planted: 3, survived: 3, lost: [] });
	const walk = lines.find((o) => o.loop === "slow" && o.reason === "canary");
	assert.equal(globalThis.canaryAloneFinds, 0, "no real rule found anything for the canary walk");
	assert.equal(walk.candidates, 2, JSON.stringify(walk));
	assert.ok(openCache(dir).data.verdicts["/nowhere/kept-folder"], "the real folder's kept verdict is still cached");
	assert.equal(JSON.parse(readFileSync(statusFile(dir), "utf8")).at, "2026-01-01T00:00:00.000Z");
});

test("canary-daemon: the plant runs the slow loop at once and one canary line follows; a halt pauses the slow loop", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const run = async (canary, done, dir = mkdtempSync(join(tmpdir(), "canary-daemon-"))) => {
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
		// The canary line comes as soon as the canary is judged, so wait for the walk to end too.
		const { dir, lines } = await run(null, (l) => l.some((o) => o.canary) && l.some((o) => o.loop === "slow" && o.reason === "canary"));
		assert.ok(lines.some((o) => o.loop === "slow" && o.reason === "canary"), JSON.stringify(lines));
		assert.deepEqual(lines.find((o) => o.canary).canary, { planted: 3, survived: 3, lost: [] });
		assert.equal(existsSync(join(dir, "canary")), false);
		// A restart within the hour remembers the plant: it plants no canary and starts no canary walk.
		const again = await run(null, (l) => l.some((o) => o.loop === "fast"), dir);
		assert.deepEqual(again.lines.filter((o) => o.canary || (o.loop === "slow" && o.reason === "canary")), []);

		const halted = () => {
			let once = true;
			return { halted: () => true, tick: () => once && !(once = false), planted: () => [], finder: async () => [], afterRun: async () => {}, stop() {} };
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

/**
 * A board scene for the engine: a finished board job's app (91700) and a live job's app (91710) in a stand-in probe's
 * process list, listed while their file `alive-<pid>` is there, and a folder rule (`old-stamp`) that lets go an old
 * folder under `root` beside the real gone-job-app rule. Gives `{ dir, root, rulesDir, probe }`.
 */
function boardScene() {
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
	for (const p of procs) writeFileSync(join(dir, `alive-${p.pid}`), "");
	// A stand-in probe: normal pressure, and on each process-list request the apps whose file is still there.
	const probe = join(dir, "probe.mjs");
	writeFileSync(
		probe,
		`#!${process.execPath}
import { existsSync } from "node:fs";
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
say({ pressure: 1 });
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { for (const l of d.split("\\n")) if (l === "procs") say({ procs: ${JSON.stringify(procs)}.filter((p) => existsSync(${JSON.stringify(dir)} + "/alive-" + p.pid)) }); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
`,
	);
	chmodSync(probe, 0o755);
	const root = join(dir, "folders");
	for (const name of ["finished", "fresh"]) {
		mkdirSync(join(root, name), { recursive: true });
		writeFileSync(join(root, name, "build.stamp"), "x".repeat(4096));
	}
	const past = new Date(old);
	utimesSync(join(root, "finished"), past, past);
	const rulesDir = join(dir, "rules");
	mkdirSync(rulesDir);
	writeFileSync(join(rulesDir, "gone-job-app.mjs"), `export { default } from ${JSON.stringify(new URL("../src/rules/gone-job-app.mjs", import.meta.url).href)};\n`);
	writeFileSync(
		join(rulesDir, "old-stamp.mjs"),
		`import { lstatSync, readdirSync } from "node:fs";
import { join } from "node:path";
export default {
	name: "old-stamp",
	about: "a folder with a build stamp, unchanged for 30 minutes",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find: () => readdirSync(${JSON.stringify(root)}).map((n) => ({ path: join(${JSON.stringify(root)}, n) })),
	idle: ({ path, now }) => (now - lstatSync(path).mtimeMs >= 30 * 60000 ? null : "changed in the last 30 minutes"),
};
`,
	);
	return { dir, root, rulesDir, probe };
}

/** Runs the engine on `scene` until `done(lines)`, and gives its log lines. */
async function runScene(scene, done, opts = {}) {
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = scene.probe;
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const running = runDaemon({ dir: scene.dir, rulesDir: scene.rulesDir, log: (o) => lines.push(o), guards, ...opts });
	try {
		await waitFor(() => done(lines) || lines.some((l) => l.stop)).catch((e) => {
			throw new Error(`${e.message}: ${JSON.stringify(lines)}`);
		});
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	return lines;
}

test("real-acts: a default run ends and removes what the judge decides through the one act queue, logs each act with what it freed, and writes no would line", async () => {
	const scene = boardScene();
	// The one system call stood in for: the signal, since the board apps are only names in the stand-in list.
	const signals = [];
	const kill = (pid, sig) => {
		signals.push([pid, sig]);
		rmSync(join(scene.dir, `alive-${pid}`), { force: true });
	};
	const acted = (l, act) => l.act?.act === act && l.act.done;
	const lines = await runScene(scene, (l) => l.some((o) => acted(o, "end")) && l.some((o) => acted(o, "remove")), { actDeps: { kill, footprint: async () => "PID COMMAND MEM\n91700 run-over 10M\n" } });
	const fast = lines.find((l) => l.loop === "fast" && l.rules);
	assert.deepEqual(fast?.rules["gone-job-app"], { candidates: 2, goes: 1 }, JSON.stringify(lines));
	// The finished job's app is ended by its id, and its memory is the freed amount; the live job's app is left.
	assert.deepEqual(signals, [[91700, "SIGTERM"]]);
	const end = lines.find((l) => acted(l, "end")).act;
	assert.deepEqual([end.subject, end.target.startsWith("91700 "), end.rule, end.freedMb], ["process", true, "gone-job-app", 10]);
	assert.ok(existsSync(join(scene.dir, "alive-91710")));
	// The old folder is removed for real, with its size; the fresh one stays.
	const remove = lines.find((l) => acted(l, "remove")).act;
	assert.deepEqual([remove.subject, remove.target, remove.rule], ["folder", join(scene.root, "finished"), "old-stamp"]);
	assert.ok(remove.freedBytes >= 4096, String(remove.freedBytes));
	assert.equal(existsSync(join(scene.root, "finished")), false);
	assert.ok(existsSync(join(scene.root, "fresh")));
	assert.ok(!lines.some((l) => "would" in l), "a default run writes no would line");
});

test("history-written: a fast pass with a find and a slow pass each leave one history line of counts and rule names, no path", async () => {
	const scene = boardScene();
	const kill = (pid) => rmSync(join(scene.dir, `alive-${pid}`), { force: true });
	const has = () => {
		const h = readHistory(scene.dir);
		return h.some((l) => l.loop === "fast") && h.some((l) => l.loop === "slow");
	};
	await runScene(scene, (l) => l.some((o) => o.act?.done) && has(), { actDeps: { kill } });
	const history = readHistory(scene.dir);
	assert.deepEqual(history.find((l) => l.loop === "fast").rules["gone-job-app"], { candidates: 2, goes: 1 });
	assert.deepEqual(history.find((l) => l.loop === "slow").rules["old-stamp"], { candidates: 2, goes: 1 });
	assert.doesNotMatch(readFileSync(historyFile(scene.dir), "utf8"), /folders/, "no path in the log");
});

test("memory-hold-walk: while memory is hot the slow walk waits and removes nothing; once cool it goes on", async () => {
	const scene = boardScene();
	// The stand-in probe says warn at once and normal after 2.5 seconds.
	const text = readFileSync(scene.probe, "utf8");
	writeFileSync(scene.probe, text.replace("say({ pressure: 1 });", "say({ pressure: 2 });\nsetTimeout(() => say({ pressure: 1 }), 2500);"));
	const acted = (l, act) => l.act?.act === act && l.act.done;
	const lines = await runScene(scene, (l) => l.some((o) => acted(o, "remove")), { actDeps: { kill: (pid) => rmSync(join(scene.dir, `alive-${pid}`), { force: true }) } });
	const at = (pick) => lines.findIndex(pick);
	const spellEnd = at((l) => l.memorySpell);
	assert.ok(spellEnd >= 0, JSON.stringify(lines));
	assert.ok(at((l) => l.loop === "slow" && l.held === "memory hot") < spellEnd, "the walk was held during the spell");
	assert.ok(at((l) => acted(l, "remove")) > spellEnd, "nothing was removed while memory was hot");
	assert.equal(existsSync(join(scene.root, "finished")), false);
});

test("canary-halt-acts: while a lost canary halts the engine no act runs, and after swarmjanitor resume they run again", async () => {
	const scene = boardScene();
	const acts = [];
	const act = async (item) => {
		acts.push(item.act);
		if (item.act === "end") rmSync(join(scene.dir, `alive-${item.pid}`), { force: true });
		return item.act === "end" ? { ended: true } : {};
	};
	// The real halt file: written as a lost canary writes it, lifted as the command lifts it.
	writeFileSync(haltFile(scene.dir), "canary lost\n");
	let once = true;
	const canary = { halted: () => isHalted(scene.dir), tick: () => once && !(once = false), planted: () => [], finder: async () => [], afterRun: async () => {}, stop() {} };
	const marks = { ...MARKS, procsEveryMs: 300 };
	const halted = await runScene(scene, (l) => l.filter((o) => o.loop === "fast" && o.rules?.["gone-job-app"]?.goes).length >= 2 && l.some((o) => o.paused), { act, canary, marks });
	assert.ok(halted.some((l) => l.paused === "canary lost; run swarmjanitor resume"), JSON.stringify(halted));
	assert.ok(halted.filter((l) => l.loop === "fast" && l.rules?.["gone-job-app"]?.goes === 1).length >= 2, JSON.stringify(halted));
	assert.deepEqual(acts, [], "no act ran while the canary was halted");
	assert.ok(existsSync(join(scene.root, "finished")) && existsSync(join(scene.dir, "alive-91700")));

	resume(scene.dir);
	await runScene(scene, () => acts.includes("end"), { act, canary, marks });
	assert.ok(acts.includes("end"), JSON.stringify(acts));
});

test("owners-in-look: the slow loop reads session owners, so a finished headless session's scratch folder goes and a live one's stays", async () => {
	const dir = mkdtempSync(join(tmpdir(), "owners-daemon-"));
	const rulesDir = join(dir, "rules");
	mkdirSync(rulesDir);
	writeFileSync(join(rulesDir, "session-scratch.mjs"), `export { default } from ${JSON.stringify(new URL("../src/rules/session-scratch.mjs", import.meta.url).href)};\n`);
	// A headless session's scratch folder, named by its id, in Claude's scratch root of this test.
	const id = "0f1e2d3c-4b5a-4968-8778-a1b2c3d4e5f6";
	const folder = join(process.env.CLAUDE_CODE_TMPDIR, `claude-${process.getuid()}`, "-w-demo-repo", id);
	mkdirSync(folder, { recursive: true });
	writeFileSync(join(folder, "notes.txt"), "x".repeat(4096));
	const sessions = join(process.env.HOME, ".claude", "sessions");
	mkdirSync(sessions, { recursive: true });
	const session = (pid) => writeFileSync(join(sessions, "4242.json"), JSON.stringify({ pid, sessionId: id, cwd: "/w/demo-repo", entrypoint: "sdk-cli" }));
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const run = async (marks) => {
		const lines = [];
		const running = runDaemon({ dir, rulesDir, marks, log: (o) => lines.push(o), guards });
		try {
			// The slow line is written once the walk and its removals are done; a canary walk judges only the canaries.
			await waitFor(() => lines.some((o) => (o.loop === "slow" && o.reason !== "canary") || o.stop));
		} finally {
			process.emit("SIGTERM");
			await running;
		}
		return lines;
	};
	try {
		// The session runs: a walk at start (every disk is under a 100 percent mark) keeps the folder by its owner's answer.
		session(process.pid);
		const live = await run({ ...MARKS, diskLowPct: 100 });
		const slow = live.find((o) => o.loop === "slow" && o.reason !== "canary");
		assert.ok(slow, JSON.stringify(live));
		assert.equal(slow.owners?.headless?.running, 1, JSON.stringify(slow));
		assert.ok(!live.some((o) => o.owners === "unreadable"), JSON.stringify(live));
		assert.ok(existsSync(folder));

		// Its process is gone, and its end notice starts the next walk: the folder goes as its session is over.
		const real = realpathSync(folder);
		const gone = 2 ** 22 + 7;
		session(gone);
		noteSessionEnd(dir, gone);
		// The walk at start began moments ago: no wait between walks here.
		const over = await run({ ...MARKS, diskLowPct: 0, sessionWalkGapMs: 0 });
		const removed = over.find((o) => o.act?.act === "remove" && o.act.done);
		assert.deepEqual([removed?.act.target, removed?.act.rule], [real, "session-scratch"], JSON.stringify(over));
		assert.equal(existsSync(real), false);
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
});

test("owners-unreadable: a reader that cannot read its records makes owners null, keeps every folder it would decide, and is named in the log", async () => {
	const { engineLook } = await import("../src/daemon.mjs");
	const sessions = join(process.env.HOME, ".claude", "sessions");
	mkdirSync(sessions, { recursive: true });
	writeFileSync(join(sessions, "4343.json"), "{ not json");
	const lines = [];
	try {
		const look = await engineLook({ processes: async () => [], dir: mkdtempSync(join(tmpdir(), "owners-look-")), log: (o) => lines.push(o) });
		assert.equal(look.owners, null);
		assert.deepEqual(lines.map((l) => [l.owners, l.reader]), [["unreadable", "headless"]]);
		const { tempAge } = await import("../src/judge.mjs");
		assert.deepEqual(await tempAge({ path: sessions, owners: look.owners, now: Date.now(), idleDays: 7, bootMs: 0 }), { keep: "session records unreadable" });
	} finally {
		rmSync(join(sessions, "4343.json"));
	}
});

test("held-roots: a walk waits for the backstop roots only when none are held; an hour on, they are found again beside the walk", async () => {
	const dir = mkdtempSync(join(tmpdir(), "roots-"));
	let t = 0;
	let finds = 0;
	let release = () => {};
	const find = () => (finds++, finds === 1 ? Promise.resolve(["/r/one"]) : new Promise((r) => (release = () => r(["/r/two"]))));
	const cache = openCache(dir);
	const roots = heldRoots(find, cache, { now: () => t });
	assert.deepEqual(await roots(), ["/r/one"]);
	cache.save();
	// After a restart the roots are held: no find.
	const again = heldRoots(find, openCache(dir), { now: () => t });
	t += 59 * 60_000;
	assert.deepEqual([await again(), finds], [["/r/one"], 1]);
	// An hour on: the walk gets the held roots at once, and one find runs beside it, however many walks ask.
	t += 60_000;
	assert.deepEqual(await roots(), ["/r/one"]);
	assert.deepEqual(await roots(), ["/r/one"]);
	assert.equal(finds, 2);
	release();
	await new Promise((r) => setImmediate(r));
	assert.deepEqual(await roots(), ["/r/two"]);
	assert.equal(finds, 2);
});

test("canary-new-code: an engine on a commit not yet self-tested runs the canary at once, a clean run lifts the halt, and the start line names the commit", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const dir = mkdtempSync(join(tmpdir(), "canary-new-code-"));
	// The halt a lost canary left on the old code, and a plant inside the hour: only new code plants now.
	writeFileSync(haltFile(dir), "old code Canary lost: in-use.\n");
	const cache = openCache(dir);
	cache.data.canaryAt = Date.now();
	cache.save();
	const run = async (commit, done) => {
		const lines = [];
		process.env.SWARMJANITOR_PROBE = join(dir, "none");
		// No disk mark: a canary walk records no walk, so a host disk under 20 percent free would start a disk-low walk.
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), marks: { ...MARKS, diskLowPct: 0 }, log: (o) => lines.push(o), guards, commit });
		try {
			await waitFor(() => done(lines));
		} finally {
			process.emit("SIGTERM");
			await running;
		}
		return lines;
	};
	try {
		const lines = await run("c0ffee1", (l) => l.some((o) => o.canary));
		assert.equal(lines.find((o) => o.start).commit, "c0ffee1");
		assert.deepEqual(lines.find((o) => o.canary).canary, { planted: 3, survived: 3, lost: [], cleared: "old code Canary lost: in-use." });
		assert.equal(isHalted(dir), false);
		// The same commit again: tested already, so nothing is planted inside the hour.
		const again = await run("c0ffee1", (l) => l.some((o) => o.loop === "fast"));
		assert.deepEqual(again.filter((o) => o.canary || o.loop === "slow"), []);
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
});

test("code-moved-walk: a walk that runs when the code moves ends first, named in engine.json, and then the engine stops with code 75", async () => {
	const dir = mkdtempSync(join(tmpdir(), "code-moved-walk-"));
	const lines = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	let head = "aaa1";
	let release;
	const gate = new Promise((r) => {
		release = r;
	});
	const record = () => JSON.parse(readFileSync(join(dir, "engine.json"), "utf8"));
	try {
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), roots: async () => [], marks: { ...MARKS, codeEveryMs: 50 }, log: (o) => lines.push(o), guards, codeCommit: () => head, updateJob: async () => ({ changed: false }), look: async () => {
			await gate;
			return { cwds: [], openPaths: [], procs: [], owners: [] };
		} });
		// The start's self-test walks at once; the walk waits on the gate.
		await waitFor(() => existsSync(join(dir, "engine.json")) && Number.isFinite(record().walkSince));
		head = "bbb2";
		await new Promise((r) => setTimeout(r, 1500));
		assert.equal(lines.some((o) => o.stop), false, "the code moved, but the walk runs");
		release();
		assert.equal(await running, OVER_CODE);
	} finally {
		release();
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const at = (pred) => lines.findIndex(pred);
	assert.ok(at((o) => o.loop === "slow") < at((o) => o.stop === "code moved from aaa1 to bbb2"), JSON.stringify(lines.filter((o) => o.loop === "slow" || o.stop)));
});

test("code-moved: the engine names its commit at start, and stops with code 75 once its code folder is at another commit", async () => {
	const dir = mkdtempSync(join(tmpdir(), "code-moved-"));
	const lines = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	let head = "aaa1";
	try {
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), marks: { ...MARKS, codeEveryMs: 100 }, log: (o) => lines.push(o), guards, codeCommit: () => head, updateJob: async () => ({ changed: false }) });
		await waitFor(() => lines.some((o) => o.start));
		assert.equal(lines.find((o) => o.start).commit, "aaa1");
		head = "bbb2";
		assert.equal(await running, OVER_CODE);
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	assert.ok(lines.some((o) => o.stop === "code moved from aaa1 to bbb2"), JSON.stringify(lines));
	assert.equal(existsSync(join(dir, "engine.pid")), false);
});

test("daemon-stop-saves: a walk saves the cache as it goes, and a stop saves it again, so the next engine reuses every verdict", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const dir = mkdtempSync(join(tmpdir(), "stop-saves-"));
	const root = mkdtempSync(join(tmpdir(), "stop-saves-root-"));
	for (let i = 0; i < 200; i++) mkdirSync(join(root, `f${i}`));
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	noteSessionEnd(dir, spawnSync("/usr/bin/true").pid);
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const lines = [];
	const look = async () => ({ cwds: [], openPaths: [], procs: null });
	// Saved after each rule (no minute to wait), and the stop's own save after the walk.
	const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), roots: async () => [root], look, marks: { ...MARKS, diskLowPct: 100, saveEveryMs: 0 }, log: (o) => lines.push(o), guards, act: async () => ({}) });
	try {
		await waitFor(() => lines.some((o) => o.loop === "slow"));
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const walk = lines.find((o) => o.loop === "slow");
	const cache = openCache(dir).data;
	const kept = Object.keys(cache.verdicts).filter((p) => p.startsWith(root)).length;
	assert.equal(kept, 200, JSON.stringify(walk));
	assert.equal(typeof cache.walkedAt, "number");
});

test("pass-removes-many: a pass that finds 250 folders to remove ends within its time, and the clearing after it removes the rest, one at a time, each judged again first", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const dir = mkdtempSync(join(tmpdir(), "pass-many-"));
	const root = realpathSync(mkdtempSync(join(tmpdir(), "pass-many-root-")));
	const COUNT = 250;
	for (let i = 0; i < COUNT; i++) mkdirSync(join(root, `f${i}`));
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	noteSessionEnd(dir, spawnSync("/usr/bin/true").pid);
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const canary = { halted: () => false, tick: () => false, planted: () => [], finder: async () => [], afterRun: async () => {}, stop() {} };
	const lines = [];
	// Every folder's session is over, so each may go; the owner reader counts how often the judge asked of each.
	const asked = new Map();
	const owner = (item) => (asked.set(item.path, (asked.get(item.path) ?? 0) + 1), "yes");
	const look = async (o) => ({ ...(await engineLook(o)), owners: [owner] });
	// The removal stood in for: 10 ms each, so 250 take 2.5 seconds, far past the pass's 1 second.
	let running = 0;
	let together = 0;
	const judgedFirst = [];
	const remove = async (path) => {
		together = Math.max(together, ++running);
		judgedFirst.push(asked.get(path) ?? 0);
		await new Promise((r) => setTimeout(r, 10));
		rmSync(path, { recursive: true });
		running--;
	};
	const engine = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), roots: async () => [root], look, marks: { ...MARKS, diskLowPct: 100, passMs: 1000 }, log: (o) => lines.push(o), guards, canary, actDeps: { remove } });
	try {
		await waitFor(() => lines.some((o) => o.loop === "clear" || o.stop));
	} finally {
		process.emit("SIGTERM");
		await engine;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const pass = lines.find((o) => o.loop === "slow");
	const clear = lines.find((o) => o.loop === "clear");
	assert.ok(pass && clear, JSON.stringify(lines.filter((o) => o.loop !== "fast" && !o.act)));
	// The pass ended within its time (with room for the removal that ran when it was up) and says why; the clearing went
	// on from there: each folder was seen once, by the pass or by the clearing.
	assert.equal(pass.candidates + clear.candidates, COUNT, JSON.stringify([pass, clear]));
	assert.ok([...asked.values()].every((n) => n === 2), "each folder was asked when found and just before it went, never a third time");
	assert.ok(pass.ms < 3000, `the pass took ${pass.ms} ms`);
	assert.ok(pass.rest === "time" && pass.left === undefined && pass.relief.acted < COUNT, JSON.stringify(pass));
	assert.ok(lines.indexOf(pass) < lines.indexOf(clear));
	// Every folder went, in the pass or the clearing: one at a time, and each asked of the judge when found and again just before it went.
	assert.equal(pass.relief.acted + clear.relief.acted, COUNT, JSON.stringify([pass, clear]));
	assert.equal(clear.left, undefined);
	assert.deepEqual(readdirSync(root), []);
	assert.equal(together, 1);
	assert.equal(judgedFirst.length, COUNT);
	assert.ok(judgedFirst.every((n) => n >= 2), JSON.stringify(judgedFirst.filter((n) => n < 2)));
	assert.equal(lines.filter((o) => o.act?.act === "remove" && o.act.done).length, COUNT);
});

/** The board scene with 50,000 more candidates of a rule of their own, each with a kept verdict in the cache. */
function manyKeptScene() {
	const scene = boardScene();
	const many = join(scene.dir, "many");
	writeFileSync(
		join(scene.rulesDir, "kept-many.mjs"),
		`export default {
	name: "kept-many",
	about: "50,000 folders an earlier walk kept",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find: () => Array.from({ length: 50000 }, (_, i) => ({ path: ${JSON.stringify(many)} + "/k" + i })),
	idle: () => "changed in the last 30 minutes",
};
`,
	);
	const cache = openCache(scene.dir);
	const at = Date.now();
	for (let i = 0; i < 50_000; i++) cache.data.verdicts[`${many}/k${i}`] = { print: "p", keep: "uncommitted files", at, until: at + 60 * 60_000 };
	cache.save();
	return scene;
}

// The engine runs inside the test's process, which holds the 50,000 verdicts twice: its memory mark is not under test.
// These two tests are the last of the file for the same reason: a test after them would start over the engine's mark.
const TEST_MARKS = { ...MARKS, selfMaxMb: 4096 };

const removed = (l) => l.act?.act === "remove" && l.act.done;
/** True once a folder was removed and the walk that removed it has logged its line. */
const removedAndEnded = (lines) => lines.slice(lines.findIndex(removed) >>> 0).some((o) => o.ms !== undefined && (o.loop === "slow" || o.loop === "clear"));

/** The first pass of a run's lines and the clearing after it. */
const passAndClear = (lines) => [lines.find((l) => l.loop === "slow" && l.ms !== undefined), lines.find((l) => l.loop === "clear")];

test("pass-hot-memory: a pass over 50,000 cached candidates that meets hot memory ends within 5 seconds without waiting, and the clearing judges the rest once memory is cool", async () => {
	const scene = manyKeptScene();
	// The stand-in probe says warn at once and normal after 6 seconds; the look takes half a second.
	const text = readFileSync(scene.probe, "utf8");
	writeFileSync(scene.probe, text.replace("say({ pressure: 1 });", "say({ pressure: 2 });\nsetTimeout(() => say({ pressure: 1 }), 6000);"));
	const look = async (o) => (await new Promise((r) => setTimeout(r, 500)), engineLook(o));
	const lines = await runScene(scene, removedAndEnded, { look, marks: TEST_MARKS, actDeps: { kill: () => {} } });
	const [pass, clear] = passAndClear(lines);
	assert.ok(pass?.ms <= 5000, `the pass took ${pass?.ms} ms: ${JSON.stringify(pass)}`);
	assert.ok(clear, JSON.stringify(lines.filter((o) => o.loop !== "fast")));
	assert.deepEqual([pass.rest, pass.heldMs], ["memory hot", undefined]);
	// The rest is judged after it: the clearing waited for cool memory, saw every candidate, and the finished folder went.
	assert.ok(clear.heldMs > 0 && clear.candidates > 50_000 && clear.cached >= 50_000 && clear.rest === undefined, JSON.stringify(clear));
	assert.ok(lines.findIndex(removed) > lines.findIndex((l) => l.memorySpell), "nothing was removed while memory was hot");
	assert.equal(existsSync(join(scene.root, "finished")), false);
});

test("pass-slow-look: a pass whose look takes 6 seconds ends within 5, and the clearing judges every candidate", async () => {
	const scene = manyKeptScene();
	let looks = 0;
	const look = async (o) => (await new Promise((r) => setTimeout(r, looks++ ? 0 : 6000)), engineLook(o));
	const lines = await runScene(scene, removedAndEnded, { look, marks: TEST_MARKS, actDeps: { kill: () => {} } });
	const [pass, clear] = passAndClear(lines);
	assert.ok(pass?.ms <= 5000, `the pass took ${pass?.ms} ms: ${JSON.stringify(pass)}`);
	assert.ok(clear, JSON.stringify(lines.filter((o) => o.loop !== "fast")));
	assert.equal(pass.rest, "time");
	assert.ok(clear.candidates > 50_000 && clear.cached >= 50_000 && clear.rest === undefined, JSON.stringify(clear));
	// The clearing went on with the pass's own look: no second look, and no candidate read twice.
	assert.equal(looks, 1);
	assert.equal(pass.candidates, 0);
	assert.equal(existsSync(join(scene.root, "finished")), false);
});

test("memory-relief: the first act starts within 5 seconds of the warn reading, and the spell ends a planted idle headless browser and a planted rebuildable cache, largest first, and leaves a live-owner browser and a protected app", async () => {
	const dir = mkdtempSync(join(tmpdir(), "relief-daemon-"));
	const old = Date.now() - 60 * 60_000;
	const uid = process.getuid();
	const profile = (n) => join(tmpdir(), `relief-profile-${n}`);
	const exe = "/opt/demo/Chromium.app/Contents/MacOS/chrome-headless-shell";
	const procs = [
		{ pid: process.pid, ppid: 1, uid, startMs: old, rssKb: 1024, cpuMs: 5, command: "/usr/bin/node demo-test-runner" },
		{ pid: 81001, ppid: 1, uid, startMs: old, rssKb: 200_000, cpuMs: 5, command: `${exe} --headless=new --user-data-dir=${profile("idle")}` },
		{ pid: 81002, ppid: process.pid, uid, startMs: old, rssKb: 300_000, cpuMs: 5, command: `${exe} --headless=new --user-data-dir=${profile("live")}` },
		{ pid: 81003, ppid: 1, uid, startMs: old, rssKb: 900_000, cpuMs: 5, command: "/Applications/Demo Editor.app/Contents/MacOS/Demo Editor" },
	];
	for (const p of procs) writeFileSync(join(dir, `alive-${p.pid}`), "");
	// A stand-in probe: warn, normal after 7 seconds; on each process-list request the processes whose file is still there.
	const probe = join(dir, "probe.mjs");
	writeFileSync(
		probe,
		`#!${process.execPath}
import { existsSync } from "node:fs";
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
say({ pressure: 1 });
setTimeout(() => say({ pressure: 2 }), 300);
setTimeout(() => say({ pressure: 1 }), 7000);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { for (const l of d.split("\\n")) if (l === "procs") say({ procs: ${JSON.stringify(procs)}.filter((p) => existsSync(${JSON.stringify(dir)} + "/alive-" + p.pid)) }); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
`,
	);
	chmodSync(probe, 0o755);
	// Two rebuildable caches of different sizes, found by a rule of their own.
	const root = join(dir, "caches");
	for (const [name, kb] of [["small-cache", 8], ["big-cache", 64]]) {
		mkdirSync(join(root, name), { recursive: true });
		writeFileSync(join(root, name, "blob"), "x".repeat(kb * 1024));
	}
	const rulesDir = join(dir, "rules");
	mkdirSync(rulesDir);
	for (const name of ["orphan-headless-browser"]) writeFileSync(join(rulesDir, `${name}.mjs`), `export { default } from ${JSON.stringify(new URL(`../src/rules/${name}.mjs`, import.meta.url).href)};\n`);
	writeFileSync(
		join(rulesDir, "demo-caches.mjs"),
		`import { readdirSync } from "node:fs";
import { join } from "node:path";
export default {
	name: "demo-caches",
	about: "a demo cache that is made again when needed, unused while space is low",
	subject: "folder",
	owner: "none",
	rebuildable: true,
	act: "remove",
	on: true,
	marks: {},
	find: () => readdirSync(${JSON.stringify(root)}).map((n) => ({ path: join(${JSON.stringify(root)}, n) })),
	idle: () => null,
};
`,
	);
	writeFileSync(rulesFile(dir), JSON.stringify({ "orphan-headless-browser": { marks: { graceMinutes: 0 } } }));
	const signals = [];
	const kill = (pid, sig) => {
		signals.push([pid, sig]);
		rmSync(join(dir, `alive-${pid}`), { force: true });
	};
	const t0 = Date.now();
	const stamped = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = probe;
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const quiet = async () => ({ cwds: [], openPaths: [], procs: [] });
	const running = runDaemon({ dir, rulesDir, marks: TEST_MARKS, look: quiet, log: (o) => (lines.push(o), o.act?.done && stamped.push([o.act, Date.now() - t0])), guards, actDeps: { kill } });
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
	// The first act began within 5 seconds of the reading (the probe says warn at 0.3 s), not at the 30-second list.
	assert.ok(stamped.length > 0 && stamped[0][1] <= 5000, JSON.stringify(stamped.map(([a, ms]) => [a.act, a.target, ms])));
	// The idle headless browser is ended; the one with a live owner and the protected app stay.
	assert.deepEqual(signals, [[81001, "SIGTERM"]]);
	assert.ok(existsSync(join(dir, "alive-81002")) && existsSync(join(dir, "alive-81003")));
	// Both caches go during the spell, the bigger one first.
	const removed = stamped.filter(([a]) => a.act === "remove").map(([a]) => a.target);
	assert.deepEqual(removed, [join(root, "big-cache"), join(root, "small-cache")], JSON.stringify(lines.filter((l) => !l.self && !l.verdict)));
	assert.ok(stamped.every(([, ms]) => ms < 7000), "all of it during the spell");
	assert.ok(spell.freedMb >= 195, String(spell.freedMb));
	assert.ok(spell.tried.passes >= 2 && spell.tried.candidates >= 1 && spell.tried.folderCandidates >= 2, JSON.stringify(spell.tried));
});

test("run-now: a run started through the API is one normal pass: two starts at once make one, it removes the finished session's folder and leaves the one a process uses", async () => {
	// A loaded runner starts the engine and reads a real lsof slowly: wait up to 100 s (the suite allows 170 s a test).
	const SLOW = 100_000;
	// A short folder: the API socket lives in it, and a unix socket path over about 100 characters cannot be opened on a Mac.
	const dir = mkdtempSync("/tmp/rn-");
	const rulesDir = join(dir, "rules");
	mkdirSync(rulesDir);
	writeFileSync(join(rulesDir, "session-scratch.mjs"), `export { default } from ${JSON.stringify(new URL("../src/rules/session-scratch.mjs", import.meta.url).href)};\n`);
	// Two finished headless sessions' scratch folders; a process works in one of them.
	const scratch = join(process.env.CLAUDE_CODE_TMPDIR, `claude-${process.getuid()}`, "-w-demo-repo");
	const idle = "1a1a1a1a-4b5a-4968-8778-a1b2c3d4e5f6";
	const used = "2b2b2b2b-4b5a-4968-8778-a1b2c3d4e5f6";
	for (const id of [idle, used]) {
		mkdirSync(join(scratch, id), { recursive: true });
		writeFileSync(join(scratch, id, "notes.txt"), "x".repeat(4096));
	}
	const sessions = join(process.env.HOME, ".claude", "sessions");
	mkdirSync(sessions, { recursive: true });
	[idle, used].forEach((id, i) => writeFileSync(join(sessions, `${5000 + i}.json`), JSON.stringify({ pid: 2 ** 22 + 7 + i, sessionId: id, cwd: "/w/demo-repo", entrypoint: "sdk-cli" })));
	const idleReal = realpathSync(join(scratch, idle));
	const worker = spawn("sleep", ["120"], { cwd: join(scratch, used), stdio: "ignore" });
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const lines = [];
	// No walk at start (no disk is under a 0 percent mark) and none for 15 minutes: only the API's start makes a pass.
	const running = runDaemon({ dir, rulesDir, marks: { ...TEST_MARKS, diskLowPct: 0, walkRestMs: 0 }, log: (o) => lines.push(o), guards });
	try {
		// A daemon that ends early is told at once, with its log, not as a timeout.
		let died = null;
		running.then(() => (died ??= new Error("the engine ended")), (e) => (died = e));
		await waitFor(() => died || existsSync(join(dir, "api.sock")), SLOW).catch((e) => assert.fail(`${e.message}: ${JSON.stringify(lines).slice(0, 3000)}`));
		assert.ifError(died);
		const starts = await Promise.all([get(join(dir, "api.sock"), "/v1/run", "POST"), get(join(dir, "api.sock"), "/v1/run", "POST")]);
		assert.deepEqual(starts.map((r) => [r.status, r.body.result]).sort(), [[202, "started"], [409, "running"]]);
		await waitFor(() => lines.some((o) => o.loop === "slow" && o.reason === "run-now"), SLOW);
		await waitFor(() => lines.some((o) => o.act?.act === "remove" && o.act.done), SLOW).catch((e) => assert.fail(`${e.message}: ${JSON.stringify(lines).slice(0, 3000)}`));
		const removed = lines.filter((o) => o.act?.act === "remove" && o.act.done);
		assert.equal(removed.length, 1, JSON.stringify(removed));
		assert.equal(removed[0].act.target, idleReal);
		assert.equal(existsSync(join(scratch, idle)), false);
		assert.equal(existsSync(join(scratch, used)), true, "a folder a process works in is not removed");
		assert.equal(lines.filter((o) => o.loop === "slow" && o.reason === "run-now").length, 1, "two starts at once make one pass");
	} finally {
		worker.kill();
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
		rmSync(dir, { recursive: true, force: true });
	}
});

test("heavy-trial-daemon: the running engine logs a heavy trial line on its first tick, with the real rules, and one more only after 10 minutes", async () => {
	const saved = process.env.SWARMJANITOR_PROBE;
	const dir = mkdtempSync(join(tmpdir(), "heavy-daemon-"));
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const lines = [];
	const running = runDaemon({ dir, log: (o) => lines.push(o), guards, canary: { halted: () => false, tick: () => false, planted: () => [], finder: async () => [], afterRun: async () => {}, stop() {} } });
	try {
		await waitFor(() => lines.some((o) => o.heavyTrial), 90_000);
	} catch (e) {
		throw new Error(`${e.message}; the engine logged: ${JSON.stringify(lines).slice(0, 4000)}`);
	} finally {
		process.emit("SIGTERM");
		await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	const trial = lines.find((o) => o.heavyTrial).heavyTrial;
	assert.equal(trial.error, undefined, JSON.stringify(trial));
	assert.equal(trial.ended, true, JSON.stringify(trial));
	assert.equal(trial.keptAlive, true, JSON.stringify(trial));
	assert.equal(lines.filter((o) => o.heavyTrial).length, 1);
	assert.equal(typeof openCache(dir).data.heavyAt, "number");
});
