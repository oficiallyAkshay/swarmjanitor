// What the engine tells a person (src/report.mjs): each act logged with what, why and what it freed; a day line
// that sums acts by rule and names the largest holders no rule matched; one alert, at most an hour apart, when disk
// stays low or heat stays; and no alert for an expected skip.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, linkSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { folderPrint, logAct } from "../src/act.mjs";
import { runDaemon, takeLock } from "../src/daemon.mjs";
import { REPORT_MARKS, biggestHeld, createReport, procHolder, sizesOf } from "../src/report.mjs";

const MIN = 60_000;
const clock = (t = 1_000_000) => {
	const c = () => t;
	c.add = (ms) => (t += ms);
	return c;
};
const GB = 1024 ** 3;

test("act-log: each act is logged with what, why and the space or memory it freed; a refused act frees nothing", async () => {
	const root = mkdtempSync(join(tmpdir(), "act-log-"));
	const path = join(root, "done");
	mkdirSync(path);
	writeFileSync(join(path, "f"), "x");
	const lines = [];
	const report = createReport({ log: (o) => lines.push(o), notify: async () => assert.fail("no alert") });
	const item = { path, check: async () => null };
	const r = await logAct({ act: "remove", item, judged: folderPrint(path), rule: "test-folders", why: "its owner is gone" }, { report, size: async () => 3 * GB });
	assert.deepEqual(r, { act: "remove", subject: "folder", target: path, rule: "test-folders", why: "its owner is gone", maker: { app: "unknown", company: "unknown", type: "test folder", source: "unknown", agent: "unknown", session: "unknown" }, done: true, freedBytes: 3 * GB });
	assert.equal(existsSync(path), false);

	const proc = { pid: 4242, startKey: "1", rssKb: 512 * 1024, command: "/opt/tool/orphan --serve" };
	const ended = await logAct({ act: "end", proc, rule: "test-orphans", why: "its parent process is gone" }, { report, processes: async () => [], kill: () => assert.fail("not signalled") });
	assert.deepEqual(ended, { act: "end", subject: "process", target: "4242 (orphan)", rule: "test-orphans", why: "its parent process is gone", maker: { app: "unknown", company: "unknown", type: "process", source: "unknown", agent: "unknown", session: "unknown" }, done: false, freedCpuPct: null, refused: "its id now belongs to another process, or it is gone" });

	let calls = 0;
	const procs = async () => (calls++ === 0 ? [{ pid: 4242, startKey: "1" }] : []);
	const stopped = await logAct({ act: "end", proc, rule: "test-orphans", why: "its parent process is gone" }, { report, processes: procs, kill: () => {}, sleep: async () => {}, footprint: async () => "PID COMMAND MEM\n4242 orphan 512M\n" });
	assert.equal(stopped.freedMb, 512);
	assert.deepEqual(
		lines.map((l) => [l.act.act, l.act.done]),
		[
			["remove", true],
			["end", false],
			["end", true],
		],
	);
});

test("report-acts: many act lines go to the log in one write, and are counted for the day as single ones are", async () => {
	const now = clock();
	const writes = [];
	const log = Object.assign(() => assert.fail("one write"), { many: (list) => writes.push(list) });
	const report = createReport({ log, now, sizes: async () => new Map() });
	report.acts([
		{ act: "remove", rule: "a", done: true, freedBytes: GB },
		{ act: "remove", rule: "a", done: false, refused: "it changed" },
	]);
	assert.deepEqual(writes.map((w) => w.map((l) => l.act.done)), [[true, false]]);
	const lines = [];
	const single = createReport({ log: (o) => lines.push(o), now, sizes: async () => new Map() });
	single.acts([{ act: "remove", rule: "a", done: true, freedBytes: GB }]);
	assert.deepEqual(lines.map((l) => l.act.rule), ["a"]);
	now.add(REPORT_MARKS.dayMs);
	await single.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.find((l) => l.day).day.acts, { a: { count: 1, freedBytes: GB, freedMb: 0 } });
});

test("day-line: once a day, acts summed by rule and the largest holders no rule matched", async () => {
	const now = clock();
	const lines = [];
	const sizes = async (paths) => new Map(paths.map((p, i) => [p, (i + 1) * GB]));
	const report = createReport({ log: (o) => lines.push(o), now, sizes });
	report.act({ act: "remove", rule: "a", done: true, freedBytes: GB });
	report.act({ act: "remove", rule: "a", done: true, freedBytes: 2 * GB });
	report.act({ act: "end", rule: "b", done: true, freedMb: 300 });
	report.act({ act: "remove", rule: "a", done: false, refused: "it changed" });
	report.sawSlow({ kept: [], unmatched: Array.from({ length: 7 }, (_, i) => ({ path: `/t/f${i}`, rule: "no-rule-folder" })) });
	report.sawFast({ kept: [], unmatched: [procHolder({ pid: 1, rssKb: 1024, command: "/bin/small" }, "no-rule-process"), procHolder({ pid: 2, rssKb: 900 * 1024, command: "/bin/big" }, "no-rule-process")] });
	assert.equal(report.tick({ diskLow: false, hot: false }), null);
	now.add(REPORT_MARKS.dayMs);
	await report.tick({ diskLow: false, hot: false });
	const day = lines.find((l) => l.day).day;
	assert.deepEqual(day.acts, { a: { count: 2, freedBytes: 3 * GB, freedMb: 0 }, b: { count: 1, freedBytes: 0, freedMb: 300 } });
	assert.deepEqual(
		day.unmatched.folders.map((f) => f.path),
		["/t/f6", "/t/f5", "/t/f4", "/t/f3", "/t/f2"],
	);
	assert.deepEqual(day.unmatched.processes, [
		{ pid: 2, name: "big", rssMb: 900 },
		{ pid: 1, name: "small", rssMb: 1 },
	]);
	// The next day starts empty.
	now.add(REPORT_MARKS.dayMs);
	await report.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.filter((l) => l.day)[1].day.acts, {});
});

test("disk-line: once a minute, the lowest free disk read in that minute", async () => {
	const now = clock();
	const lines = [];
	const report = createReport({ log: (o) => lines.push(o), now, notify: async () => assert.fail("no alert") });
	for (const freeBytes of [9 * GB, 7 * GB, undefined, 8 * GB]) {
		report.tick({ diskLow: false, hot: false, freeBytes });
		now.add(REPORT_MARKS.diskEveryMs / 4);
	}
	report.tick({ diskLow: false, hot: false, freeBytes: 6 * GB });
	assert.deepEqual(lines, [{ disk: { lowestBytes: 6 * GB } }]);
	// A minute with no reading writes no line.
	now.add(REPORT_MARKS.diskEveryMs);
	report.tick({ diskLow: false, hot: false });
	assert.equal(lines.length, 1);
});

test("stays-alert: one alert names the 5 biggest holders kept and why, only once a state stays, at most once an hour", async () => {
	const now = clock();
	const sent = [];
	const sizes = async (paths) => new Map(paths.map((p, i) => [p, (i + 1) * GB]));
	const report = createReport({ now, sizes, notify: async (n) => sent.push(n) });
	report.sawSlow({ kept: Array.from({ length: 6 }, (_, i) => ({ path: `/t/k${i}`, rule: "r", why: `reason ${i}` })), unmatched: [] });
	report.sawFast({ kept: [procHolder({ pid: 9, rssKb: 2048 * 1024, command: "/bin/hog" }, "r", "its owner is alive")], unmatched: [] });
	const step = async (ms, state) => {
		now.add(ms);
		await report.tick(state);
	};
	// A short low spell: no alert.
	await step(0, { diskLow: true, hot: false });
	await step(5 * MIN, { diskLow: true, hot: false });
	await step(1000, { diskLow: false, hot: false });
	assert.equal(sent.length, 0);
	// Low for the stays mark: one alert with the 5 biggest kept and why.
	await step(1000, { diskLow: true, hot: false });
	await step(REPORT_MARKS.staysMs, { diskLow: true, hot: false });
	assert.equal(sent.length, 1);
	assert.equal(sent[0].body, "Free disk stays low. Biggest kept: /t/k5 6.0 GB: reason 5; /t/k4 5.0 GB: reason 4; /t/k3 4.0 GB: reason 3; /t/k2 3.0 GB: reason 2; /t/k1 2.0 GB: reason 1");
	// Still low, and heat stays too: nothing more inside the hour.
	await step(1000, { diskLow: true, hot: true });
	await step(30 * MIN, { diskLow: true, hot: true });
	assert.equal(sent.length, 1);
	// An hour after the last: one alert for both.
	await step(30 * MIN, { diskLow: true, hot: true });
	assert.equal(sent.length, 2);
	assert.match(sent[1].body, /^Free disk stays low and the Mac stays hot\. .*hog \(9\) 2048 MB: its owner is alive$/);
});

test("memory-stays-alert: a memory spell past its end mark with nothing left to end alerts once an hour, naming the biggest processes kept and why, beside a disk alert", async () => {
	const now = clock();
	const sent = [];
	const lines = [];
	const report = createReport({ now, sizes: async () => new Map(), notify: async (n) => sent.push(n), log: (o) => lines.push(o) });
	const app = procHolder({ pid: 7, rssKb: 600 * 1024, command: "/Applications/Notepad.app/Contents/MacOS/Notepad" }, "no-rule-process", null);
	const job = procHolder({ pid: 8, rssKb: 300 * 1024, command: "/opt/claude -p" }, "quiet-headless-job", "on the protected list: open sessions");
	report.sawFast({ kept: [job], unmatched: [app, { ...job }] });
	assert.deepEqual(biggestHeld({ kept: [job], unmatched: [app, { ...job }] }), ["Notepad (7) 600 MB: no rule matches it, so it is only named", "claude (8) 300 MB: on the protected list: open sessions"]);
	// A disk alert first: the memory alert keeps its own hour.
	await report.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await report.tick({ diskLow: true, hot: false });
	assert.equal(sent.length, 1);
	now.add(1000);
	await report.tick({ diskLow: true, hot: false, memStays: true });
	assert.equal(sent.length, 2);
	assert.match(sent[1].body, /^Memory stays hot and nothing is left to end\. Biggest kept: Notepad \(7\) 600 MB: .*; claude \(8\) 300 MB: on the protected list: open sessions$/);
	assert.deepEqual(lines.at(-1).alert.state, "memory stays hot");
	// At most once an hour.
	now.add(30 * MIN);
	await report.tick({ diskLow: false, hot: false, memStays: true });
	assert.equal(sent.length, 2);
	now.add(30 * MIN);
	await report.tick({ diskLow: false, hot: false, memStays: true });
	assert.equal(sent.length, 3);
});

test("sizes: one listing per parent folder, never one per path", async () => {
	const asked = [];
	const childSizes = async (dir) => {
		asked.push(dir);
		return [
			{ path: dir, bytes: 99 },
			{ path: `${dir}/a`, bytes: 1 },
			{ path: `${dir}/b`, bytes: 2 },
		];
	};
	const sizes = await sizesOf(["/x/a", "/x/b", "/y/a"], { childSizes });
	assert.deepEqual(asked, ["/x", "/y"]);
	assert.deepEqual([...sizes], [["/x/a", 1], ["/x/b", 2], ["/y/a", 1]]);
});

test("no-alert-on-skip: a held lock and a missing probe are log lines, never an alert", async () => {
	const notify = async () => assert.fail("an expected skip alerted");
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const canary = { halted: () => false, tick: () => false, planted: () => [], finder: async () => [], afterRun: async () => {}, stop() {} };
	const saved = process.env.SWARMJANITOR_PROBE;
	try {
		// A held lock: another live engine holds it.
		const held = mkdtempSync(join(tmpdir(), "held-"));
		assert.equal(takeLock(held, process.ppid), true);
		const lines = [];
		assert.equal(await runDaemon({ dir: held, log: (o) => lines.push(o), notify, guards, canary }), 0);
		assert.equal(lines[0].exit, "already running");
		// A missing tool: no probe.
		const dir = mkdtempSync(join(tmpdir(), "no-probe-"));
		process.env.SWARMJANITOR_PROBE = join(dir, "none");
		const seen = [];
		// No rule: the engine acts for real, and no walk may reach this Mac's real temp folders.
		const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), log: (o) => seen.push(o), notify, guards, canary });
		while (!seen.some((l) => l.start)) await new Promise((r) => setTimeout(r, 20));
		process.emit("SIGTERM");
		assert.equal(await running, 0);
		assert.ok(seen.some((l) => /no swarmjanitor-probe/.test(l.warn ?? "")));
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
});

test("stop: a stop ends the measure of the holders at once, with no alert and no further folder listed", async () => {
	const now = clock();
	const sent = [];
	const lines = [];
	const asked = [];
	const childSizes = (dir, { signal }) => {
		asked.push(dir);
		return new Promise((r) => signal.addEventListener("abort", () => r([])));
	};
	const report = createReport({ now, sizes: (paths, o) => sizesOf(paths, { childSizes, ...o }), notify: async (n) => sent.push(n), log: (o) => lines.push(o) });
	report.sawSlow({ kept: [{ path: "/x/a", rule: "r", why: "w" }, { path: "/y/a", rule: "r", why: "w" }], unmatched: [] });
	report.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	report.tick({ diskLow: true, hot: false });
	await new Promise((r) => setImmediate(r));
	await report.stop();
	assert.deepEqual([asked, sent, lines.filter((l) => l.alert)], [["/x"], [], []]);
});

test("restart-keeps-alert-hour: after an engine restart, an alert of the same kind waits out the hour since the last one", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-hour-"));
	const now = clock();
	const sent = [];
	const start = () => createReport({ dir, now, sizes: async () => new Map(), notify: async (n) => sent.push(n.body) });
	const first = start();
	first.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await first.tick({ diskLow: true, hot: false });
	await first.tick({ diskLow: true, hot: false, memStays: true });
	assert.equal(sent.length, 2);
	await first.stop();

	// The second engine starts 20 minutes later: both states stay, and no alert is sent within the hour.
	now.add(20 * MIN);
	const second = start();
	second.tick({ diskLow: true, hot: false, memStays: true });
	now.add(REPORT_MARKS.staysMs);
	assert.equal(second.tick({ diskLow: true, hot: false, memStays: true }), null);
	now.add(REPORT_MARKS.alertEveryMs - 30 * MIN - MIN);
	assert.equal(second.tick({ diskLow: true, hot: false, memStays: true }), null);
	assert.equal(sent.length, 2);
	await second.stop();

	// A third engine, started when the hour has passed, sends each kind once more.
	now.add(MIN);
	const third = start();
	third.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await third.tick({ diskLow: true, hot: false });
	await third.tick({ diskLow: true, hot: false, memStays: true });
	assert.equal(sent.length, 4);
	assert.match(sent[2], /^Free disk stays low/);
	assert.match(sent[3], /^Memory stays hot/);
});

test("restart-keeps-day: one day line in 24 hours over many engine restarts, with the acts done before each restart and the holders the last slow pass saw", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-day-"));
	const now = clock();
	const lines = [];
	const sizes = async (paths) => new Map(paths.map((p, i) => [p, (i + 1) * GB]));
	const start = () => createReport({ dir, now, sizes, log: (o) => lines.push(o), notify: async () => assert.fail("no alert") });
	const from = now();
	// 48 engines, each alive for 29 minutes: none lives a day.
	for (let i = 0; i < 48; i++) {
		const report = start();
		report.sawFast({ kept: [], unmatched: [] });
		report.act({ act: "remove", rule: "a", done: true, freedBytes: GB });
		if (i % 2) report.act({ act: "end", rule: "b", done: true, freedMb: 100 });
		// One engine in the day ends a whole slow pass.
		if (i === 3) report.sawSlow({ kept: [], unmatched: [{ path: "/t/one", rule: "no-rule-folder" }, { path: "/t/two", rule: "no-rule-folder" }] });
		now.add(29 * MIN);
		assert.equal(report.tick({ diskLow: false, hot: false }), null);
		// Every other engine is killed with no stop: the tick above has saved its acts.
		if (i % 2) await report.stop();
		now.add(MIN);
	}
	assert.equal(lines.filter((l) => l.day).length, 0);

	// The day ended while no engine ran: the next one writes the line at its start, after its first fast pass.
	const report = start();
	assert.equal(report.tick({ diskLow: false, hot: false }), null);
	report.sawFast({ kept: [], unmatched: [procHolder({ pid: 2, rssKb: 900 * 1024, command: "/bin/big" }, "no-rule-process")] });
	await report.tick({ diskLow: false, hot: false });
	const days = lines.filter((l) => l.day);
	assert.equal(days.length, 1);
	assert.deepEqual(days[0].day, {
		from: new Date(from).toISOString(),
		to: new Date(from + REPORT_MARKS.dayMs).toISOString(),
		acts: { a: { count: 48, freedBytes: 48 * GB, freedMb: 0 }, b: { count: 24, freedBytes: 0, freedMb: 2400 } },
		unmatched: { folders: [{ path: "/t/two", bytes: 2 * GB }, { path: "/t/one", bytes: GB }], processes: [{ pid: 2, name: "big", rssMb: 900 }] },
	});
	await report.stop();

	// The new day began at that line and is empty: a restart writes no second line.
	now.add(MIN);
	const next = start();
	next.sawFast({ kept: [], unmatched: [] });
	assert.equal(next.tick({ diskLow: false, hot: false }), null);
	now.add(REPORT_MARKS.dayMs - MIN);
	await next.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.filter((l) => l.day)[1].day.acts, {});
});

test("restart-day-waits: a day line due at an engine start waits a minute at most for the first fast pass", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-wait-"));
	const now = clock();
	const lines = [];
	const first = createReport({ dir, now });
	first.act({ act: "remove", rule: "a", done: true, freedBytes: GB });
	await first.stop();
	now.add(REPORT_MARKS.dayMs);
	const second = createReport({ dir, now, log: (o) => lines.push(o) });
	now.add(REPORT_MARKS.dayWaitMs - 1);
	assert.equal(second.tick({ diskLow: false, hot: false }), null);
	now.add(1);
	await second.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.find((l) => l.day).day.acts, { a: { count: 1, freedBytes: GB, freedMb: 0 } });
});

test("saved-state-refused: a state file that is not JSON, or holds a time after now, starts a new day and alert hour; a failed save is a log line", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-bad-"));
	const now = clock();
	writeFileSync(join(dir, "report.json"), "{ not json");
	writeFileSync(join(dir, "report-holders.json"), JSON.stringify({ no: "list" }));
	const lines = [];
	const sent = [];
	let report = createReport({ dir, now, sizes: async () => new Map(), log: (o) => lines.push(o), notify: async (n) => sent.push(n) });
	report.sawFast({ kept: [], unmatched: [] });
	report.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await report.tick({ diskLow: true, hot: false });
	assert.equal(sent.length, 1);

	const t = now();
	// The alert stamp of the first report would hold the hour: this case is the state file refused, so the stamps go too.
	for (const f of readdirSync(dir)) if (f.endsWith(".stamp")) rmSync(join(dir, f));
	writeFileSync(join(dir, "report.json"), JSON.stringify({ dayFrom: t + REPORT_MARKS.dayMs, acts: { a: { count: "many" }, b: 3, c: { count: 2, freedBytes: -1 } }, alertedAt: t + REPORT_MARKS.dayMs, memAlertedAt: "soon" }));
	report = createReport({ dir, now, sizes: async () => new Map(), log: (o) => lines.push(o), notify: async (n) => sent.push(n) });
	report.sawFast({ kept: [], unmatched: [] });
	report.tick({ diskLow: true, hot: false, memStays: false });
	now.add(REPORT_MARKS.staysMs);
	await report.tick({ diskLow: true, hot: false });
	await report.tick({ diskLow: true, hot: false, memStays: true });
	assert.equal(sent.length, 3);
	now.add(REPORT_MARKS.dayMs - REPORT_MARKS.staysMs);
	await report.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.find((l) => l.day).day, { from: new Date(t).toISOString(), to: new Date(t + REPORT_MARKS.dayMs).toISOString(), acts: { c: { count: 2, freedBytes: 0, freedMb: 0 } }, unmatched: { folders: [], processes: [] } });

	// The settings folder is gone: the act is still logged and counted, and the failed save is one log line.
	const gone = createReport({ dir: join(dir, "none"), now, log: (o) => lines.push(o) });
	gone.act({ act: "remove", rule: "a", done: true, freedBytes: GB });
	gone.tick({ diskLow: false, hot: false });
	gone.tick({ diskLow: false, hot: false });
	assert.equal(lines.filter((l) => l.report === "failed").length, 1);
});

test("act-log-freed: every remove or end that is done carries what, why and the space or memory freed, also when nothing could size the folder", async () => {
	const root = mkdtempSync(join(tmpdir(), "act-freed-"));
	const lines = [];
	const report = createReport({ log: (o) => lines.push(o) });
	const folder = (name) => {
		const path = join(root, name);
		mkdirSync(path);
		return path;
	};
	const counted = folder("counted");
	await logAct({ act: "remove", item: { path: counted, check: async () => ({ bytes: 5 * GB }) }, judged: folderPrint(counted), rule: "r", why: "its owner is gone" }, { report, size: async () => assert.fail("not sized twice") });
	const listed = folder("listed");
	await logAct({ act: "remove", item: { path: listed, check: async () => null }, judged: folderPrint(listed), rule: "r", why: "its owner is gone" }, { report, size: async () => 2 * GB });
	const unsized = folder("unsized");
	await logAct({ act: "remove", item: { path: unsized, check: async () => null }, judged: folderPrint(unsized), rule: "r", why: "its owner is gone" }, { report, size: null });
	const proc = { pid: 4343, startKey: "1", rssKb: 256 * 1024, command: "/opt/tool/orphan" };
	let calls = 0;
	await logAct({ act: "end", proc, rule: "p", why: "its parent process is gone" }, { report, processes: async () => (calls++ === 0 ? [{ pid: 4343, startKey: "1" }] : []), kill: () => {}, wait: async () => {}, footprint: async () => "PID COMMAND MEM\n4343 orphan 256M\n" });
	const acts = lines.map((l) => l.act);
	assert.equal(acts.length, 4);
	for (const a of acts) {
		assert.equal(a.done, true);
		assert.ok(a.subject && a.target && a.rule && a.why, JSON.stringify(a));
		assert.ok("freedBytes" in a || "freedMb" in a, JSON.stringify(a));
	}
	assert.deepEqual(acts.map((a) => a.freedBytes ?? a.freedMb ?? null), [5 * GB, 2 * GB, null, 256]);
});

test("restart-keeps-alert-hour-full-disk: when the state file cannot be saved (a full disk), two alert conditions less than an hour apart over a restart give one alert", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-full-"));
	// A folder where the state file goes: every save of it fails, as on a full disk.
	mkdirSync(join(dir, "report.json", "x"), { recursive: true });
	const now = clock();
	const sent = [];
	const lines = [];
	const start = () => createReport({ dir, now, sizes: async () => new Map(), log: (o) => lines.push(o), notify: async (n) => sent.push(n.body) });
	const first = start();
	first.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await first.tick({ diskLow: true, hot: false });
	await first.stop();
	assert.equal(sent.length, 1);
	assert.match(sent[0], /none known yet/);
	now.add(11 * MIN);
	const second = start();
	second.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	assert.equal(second.tick({ diskLow: true, hot: false }), null);
	assert.equal(sent.length, 1);
	await second.stop();
	now.add(REPORT_MARKS.alertEveryMs);
	const third = start();
	third.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await third.tick({ diskLow: true, hot: false });
	assert.equal(sent.length, 2);
});

test("day-line-after-stop: a stop in the middle of measuring the unmatched folders still writes the day line", async () => {
	const now = clock();
	const lines = [];
	const childSizes = (dir, { signal }) => new Promise((r) => signal.addEventListener("abort", () => r([])));
	const report = createReport({ now, sizes: (paths, o) => sizesOf(paths, { childSizes, ...o }), log: (o) => lines.push(o), notify: async () => {} });
	report.sawFast({ kept: [], unmatched: [] });
	report.sawSlow({ kept: [], unmatched: [{ path: "/x/a" }] });
	now.add(REPORT_MARKS.dayMs);
	report.tick({ diskLow: false, hot: false });
	await new Promise((r) => setImmediate(r));
	await report.stop();
	assert.equal(lines.filter((l) => l.day).length, 1);
});

test("restart-before-any-act: an engine that restarts every 20 minutes with nothing to do still writes its day line after 24 hours", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-idle-"));
	const now = clock();
	const lines = [];
	const start = () => createReport({ dir, now, sizes: async () => new Map(), log: (o) => lines.push(o), notify: async () => assert.fail("no alert") });
	const from = now();
	for (let i = 0; i < 71; i++) {
		const report = start();
		report.sawFast({ kept: [], unmatched: [] });
		now.add(20 * MIN);
		assert.equal(report.tick({ diskLow: false, hot: false }), null);
		// Killed with no stop and no act: nothing but the start of the engine saved the day.
	}
	now.add(21 * MIN);
	const report = start();
	report.sawFast({ kept: [], unmatched: [] });
	await report.tick({ diskLow: false, hot: false });
	assert.deepEqual(lines.filter((l) => l.day).map((l) => l.day.from), [new Date(from).toISOString()]);
	await report.stop();
});

test("restart-two-alerts: two alert conditions less than an hour apart, with an engine restart between, send one alert only", async () => {
	const dir = mkdtempSync(join(tmpdir(), "report-two-"));
	const now = clock();
	const sent = [];
	const start = () => createReport({ dir, now, sizes: async () => new Map(), notify: async (n) => sent.push(n.body) });
	const first = start();
	first.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	await first.tick({ diskLow: true, hot: false });
	assert.equal(sent.length, 1);
	// Killed with no stop; the state file is lost with a full disk, and only the stamp file is left.
	rmSync(join(dir, "report.json"), { force: true });
	now.add(11 * MIN);
	const second = start();
	second.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.staysMs);
	assert.equal(second.tick({ diskLow: true, hot: false }), null);
	// Two engines on one folder: the one that alerts first holds the hour for the other.
	const other = start();
	other.tick({ diskLow: true, hot: false });
	now.add(REPORT_MARKS.alertEveryMs);
	await second.tick({ diskLow: true, hot: false });
	assert.equal(sent.length, 2);
	assert.equal(other.tick({ diskLow: true, hot: false }), null);
	assert.equal(sent.length, 2);
});

test("counts-are-real: an act that comes back leaves the saved sums, an ended process counts its own footprint, shared files count the rise in free disk", async () => {
	const report = createReport({ log: () => {}, sizes: async () => new Map() });
	report.act({ act: "remove", subject: "folder", target: "/made/up/cache", rule: "caches", done: true, freedBytes: 5 * GB });
	report.act({ act: "end", subject: "process", target: "77 (widgetd)", rule: "orphans", done: true, freedMb: 300 });
	report.act({ act: "end", subject: "process", target: "78 (gadgetd)", rule: "orphans", done: true, freedMb: null });
	report.cameBack({ name: "/made/up/cache", folder: true });
	report.cameBack({ name: "/opt/x/widgetd --serve", folder: false });
	report.cameBack({ name: "/made/up/cache", folder: true }); // nothing left to take out twice
	const dir = mkdtempSync(join(tmpdir(), "counts-real-"));
	const kept = createReport({ log: () => {}, dir, sizes: async () => new Map() });
	kept.act({ act: "remove", subject: "folder", target: "/made/up/cache", rule: "caches", done: true, freedBytes: 5 * GB });
	kept.cameBack({ name: "/made/up/cache", folder: true });
	await kept.stop();
	const saved = JSON.parse(readFileSync(join(dir, "report.json"), "utf8"));
	assert.equal(saved.acts.caches.freedBytes, 0);
	assert.equal(saved.acts.caches.count, 1);

	// An ended process: the private footprint from `top`, null when it cannot be read.
	const top = "PID    COMMAND      MEM\n77     widgetd      120M\n";
	const proc = (pid) => ({ pid, startKey: "1", rssKb: 900 * 1024, command: "/opt/x/widgetd" });
	for (const [read, want] of [[async () => top, 120], [async () => null, null]]) {
		let calls = 0;
		const r = await logAct({ act: "end", proc: proc(77), rule: "orphans", why: "w" }, { report: { act() {} }, footprint: read, processes: async () => (calls++ === 0 ? [{ pid: 77, startKey: "1" }] : []), kill: () => {}, sleep: async () => {} });
		assert.equal(r.freedMb, want);
	}

	// A folder whose files another path still holds counts only the rise in free disk.
	const root = mkdtempSync(join(tmpdir(), "counts-links-"));
	mkdirSync(join(root, "keep"));
	mkdirSync(join(root, "gone"));
	writeFileSync(join(root, "keep", "a"), "x");
	linkSync(join(root, "keep", "a"), join(root, "gone", "a"));
	const free = [100, 100 + 2 * GB];
	const rec = await logAct({ act: "remove", item: { path: join(root, "gone"), check: async () => ({}) }, judged: folderPrint(join(root, "gone")), rule: "r", why: "w" }, { report: { act() {} }, size: async () => 3 * GB, freeBytes: () => free.shift(), settleMs: 0 });
	assert.equal(rec.freedBytes, 2 * GB);
	assert.equal(rec.listedBytes, 3 * GB);
});
