// `swarmjanitor report --since`: this Mac's numbers from sample engine log lines, beside the old tools' numbers.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { hostname } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { afterNumbers, formatAfter, formatReport, windowsOf } from "../src/after.mjs";
import { beforeNumbers } from "../src/before.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const GIB = 1024 ** 3;
const at = (s) => `2026-12-${s}Z`;
const ms = (s) => Date.parse(at(s));
const WINDOW = { from: ms("21T00:00:00.000"), to: ms("28T00:00:00.000") };

const line = (when, o) => ({ at: at(when), ...o });
const spell = (start, end) => ({ start: at(start), end: at(end) });
const act = (when, a) => line(when, { act: { subject: "folder", target: "/tmp/sample", why: "a made-up reason", ...a } });

// The engine log, in its live shape: a memory spell that started before the window (cut to it), one of 90 s, and one
// after the window that does not count; two CPU spells; disk lines; acts done and refused; alerts; self lines; canaries.
const ENGINE = [
	line("20T23:00:00.000", { start: 100, probe: 101, node: [] }),
	line("21T00:01:00.000", { memorySpell: { ...spell("20T23:59:00.000", "21T00:01:00.000"), sec: 120, peak: "warn", freedMb: 0, handSteps: [] } }),
	line("21T00:02:00.000", { disk: { lowestBytes: 90 * GIB } }),
	line("22T10:01:30.000", { memorySpell: { ...spell("22T10:00:00.000", "22T10:01:30.000"), sec: 90, peak: "critical", freedMb: 300, handSteps: [] } }),
	line("22T11:05:00.000", { cpuSpell: { ...spell("22T11:00:00.000", "22T11:05:00.000"), lengthMs: 300_000, slowed: [], paused: [], handStep: null } }),
	line("22T12:00:30.000", { cpuSpell: { ...spell("22T12:00:00.000", "22T12:00:30.000"), lengthMs: 30_000, slowed: [], paused: [], handStep: null } }),
	line("23T00:00:00.000", { disk: { lowestBytes: 41 * GIB } }),
	act("23T00:00:01.000", { act: "remove", rule: "caches", target: "/tmp/one", done: true, freedBytes: 2 * GIB }),
	act("23T00:00:02.000", { act: "remove", rule: "caches", target: "/tmp/two", done: true, freedBytes: GIB }),
	act("23T00:00:03.000", { act: "remove", rule: "worktrees", done: true, freedBytes: GIB }),
	act("23T00:00:04.000", { act: "remove", rule: "worktrees", done: false, refused: "it changed" }),
	act("23T00:00:05.000", { act: "end", subject: "process", target: "4101 (sample-runner)", rule: "dead-test-runs", done: true, freedMb: 512 }),
	act("23T00:00:06.000", { act: "end", subject: "process", target: "4102 (other-runner)", rule: "dead-test-runs", done: true, freedMb: 512 }),
	act("23T00:00:07.000", { act: "pause", subject: "process", rule: "bulk-work", done: true }),
	act("23T00:00:08.000", { act: "slow", subject: "process", rule: "bulk-work", done: true }),
	line("24T00:00:00.000", { alert: { state: "free disk stays low", holders: [] } }),
	line("24T00:00:00.000", { self: { rssMb: 60, heapMb: 10, cpuPct: 0.2, peakMb: 61 } }),
	line("24T00:01:00.000", { self: { rssMb: 70, heapMb: 10, cpuPct: 0.6, peakMb: 110 } }),
	line("24T00:02:00.000", { self: { rssMb: 66, heapMb: 10, cpuPct: 0.1, peakMb: 66 } }),
	line("25T00:00:00.000", { canary: { planted: 4, survived: 4, lost: [] } }),
	line("26T00:00:00.000", { canary: { planted: 4, survived: 3, lost: ["unsaved"] } }),
	line("28T00:01:00.000", { memorySpell: { ...spell("28T00:00:00.000", "28T00:01:00.000"), sec: 60, peak: "warn", freedMb: 0, handSteps: [] } }),
	line("28T00:01:00.000", { disk: { lowestBytes: GIB } }),
];

test("after-numbers: every number for the proof window, from the engine log", () => {
	const n = afterNumbers(ENGINE, WINDOW);
	assert.deepEqual(n.memory, { count: 2, longestSec: 90 });
	assert.deepEqual(n.cpu, { count: 2, longestSec: 300 });
	assert.equal(n.lowestFreeBytes, 41 * GIB);
	assert.equal(n.freedBytes, 4 * GIB);
	assert.equal(n.freedMb, 1024);
	assert.equal(n.ended, 2);
	assert.equal(n.paused, 1);
	assert.deepEqual(n.removed, { total: 3, byKind: { caches: 2, worktrees: 1 } });
	assert.deepEqual(n.alerts, { total: 2, stays: 1, canary: 1 });
	assert.deepEqual(n.self, { peakMb: 110, medianMb: 66, meanCpuPct: 0.3, peakCpuPct: 0.6 });
	assert.deepEqual(n.canaries, { runs: 2, planted: 8, lost: 1 });
	assert.equal(n.partial, null);
	assert.equal(
		formatAfter(n, { mac: "sample-mac" }),
		[
			"Swarm Janitor on sample-mac, from its engine log",
			"Window: 2026-12-21 00:00 UTC to 2026-12-28 00:00 UTC (7 days)",
			"Engine log covers: 0.3 of 7 days",
			"Memory-hot spells: 2, longest 1 min 30 s",
			"CPU-hot spells: 2, longest 5 min 0 s",
			"Lowest free disk: 41.0 GB",
			"Space freed: 4.0 GB (and 1.0 GB of memory from ended processes)",
			"Processes ended: 2",
			"Processes paused: 1",
			"Items removed: 3 (caches 2, worktrees 1)",
			"Alerts sent: 2 (stays low or hot 1, canary lost 1)",
			"Own memory: highest 110 MB, median 66 MB",
			"Own CPU: mean 0.3% of one core, highest minute 0.6%",
			"Canaries lost: 1 of 8 planted in 2 runs",
			"",
		].join("\n"),
	);
});

test("after-hours: days the engine was down are not counted as covered", () => {
	const text = formatAfter(afterNumbers([line("21T00:01:00.000", { self: {} }), line("27T23:59:00.000", { self: {} })], WINDOW));
	assert.match(text, /^Engine log covers: 0\.1 of 7 days$/m);
	const busy = Array.from({ length: 48 }, (_, i) => line(`22T${String(i % 24).padStart(2, "0")}:30:00.000`, { self: {} }));
	assert.equal(afterNumbers(busy, WINDOW).coveredDays, 1);
});

test("after-unknown: a number the log does not hold prints as unknown, never as zero", () => {
	const none = formatAfter(afterNumbers([], WINDOW));
	assert.doesNotMatch(none, /unknown/);
	assert.match(none, /^No history exists yet: the engine log has no entries\.$/m);
	const late = formatAfter(afterNumbers([line("29T00:00:00.000", { start: 1 })], WINDOW));
	assert.match(late, /^No history exists yet: the engine log began 2026-12-29 00:00 UTC\.$/m);
	const text = formatAfter(afterNumbers(Array.from({ length: 24 }, (_, i) => line(`22T${String(i).padStart(2, "0")}:00:00.000`, { start: 1 })), WINDOW));
	for (const name of ["Lowest free disk", "Own memory", "Own CPU"]) assert.match(text, new RegExp(`^${name}: unknown$`, "m"));
	// A log that reaches the window but holds no disk or self line: those numbers alone are unknown.
	const quiet = afterNumbers([line("20T00:00:00.000", { start: 1 }), line("23T00:00:00.000", { start: 1 }), line("29T00:00:00.000", { stop: "signal" })], WINDOW);
	assert.equal(quiet.lowestFreeBytes, null);
	assert.equal(quiet.self, null);
	assert.equal(quiet.ended, 0);
	assert.deepEqual(quiet.memory, { count: 0, longestSec: null });
});

test("after-partial: a log that starts inside the window is named with its start", () => {
	const text = formatAfter(afterNumbers(ENGINE.slice(3), WINDOW));
	assert.match(text, /^Engine log covers: 0\.3 of 7 days$/m);
	assert.match(formatAfter(afterNumbers([], WINDOW)), /^Engine log covers: 0 of 7 days$/m);
	assert.match(text, /^Note: the engine log starts 2026-12-22 10:01 UTC, so its numbers cover only that part of the window\.$/m);
});

test("after-windows: the proof window from --since to --to or now, the before window the 7 days up to --since", () => {
	const before = { from: ms("14T00:00:00.000"), to: ms("21T00:00:00.000") };
	assert.deepEqual(windowsOf(["--since", at("21T00:00:00.000")], WINDOW.to), { after: WINDOW, before });
	assert.deepEqual(windowsOf(["--since", at("21T00:00:00.000"), "--to", at("28T00:00:00.000")], 0), { after: WINDOW, before });
	assert.match(windowsOf(["--since", "soon"]).error, /needs a date/);
	assert.match(windowsOf(["--since", at("21T00:00:00.000"), "--to", "later"]).error, /--to needs a date/);
	assert.match(windowsOf(["--since", at("28T00:00:00.000"), "--to", at("21T00:00:00.000")]).error, /before --to/);
});

test("after-cli: `swarmjanitor report --since` prints this Mac's numbers, then the old tools' for the week before", () => {
	const home = process.env.HOME;
	const dir = join(home, ".swarmjanitor");
	mkdirSync(dir, { recursive: true });
	// The rotated copy holds the older lines; launchd's log can hold lines that are not JSON.
	writeFileSync(join(dir, "engine.log.1"), `${ENGINE.slice(0, 8).map((l) => JSON.stringify(l)).join("\n")}\n`);
	writeFileSync(join(dir, "engine.log"), `${ENGINE.slice(8).map((l) => JSON.stringify(l)).join("\n")}\nnot json\n`);
	try {
		const args = [BIN, "report", "--since", at("21T00:00:00.000"), "--to", at("28T00:00:00.000")];
		const r = spawnSync(process.execPath, args, { encoding: "utf8", timeout: 30_000 });
		assert.equal(r.status, 0, r.stderr);
		const mac = hostname().replace(/\.local$/, "");
		const empty = { virama: [], runs: [], removals: [], events: [] };
		const before = beforeNumbers(empty, { from: ms("14T00:00:00.000"), to: WINDOW.from });
		assert.equal(r.stdout, formatReport({ mac, after: afterNumbers(ENGINE, WINDOW), before }));
		assert.match(r.stdout, /^Before Swarm Janitor: Virama and Trash Panda, from their logs$/m);
		const json = spawnSync(process.execPath, [...args, "--json"], { encoding: "utf8", timeout: 30_000 });
		assert.equal(json.status, 0, json.stderr);
		const out = JSON.parse(json.stdout);
		assert.equal(out.mac, mac);
		assert.equal(out.after.freedBytes, 4 * GIB);
		assert.equal(out.before.to, WINDOW.from);
		rmSync(dir, { recursive: true, force: true });
		const clean = spawnSync(process.execPath, [BIN, "report", "--since", at("21T00:00:00.000"), "--to", at("28T00:00:00.000")], { encoding: "utf8", timeout: 30_000 });
		assert.equal(clean.status, 0, clean.stderr);
		assert.doesNotMatch(clean.stdout, /unknown\s*$/m);
		assert.equal(clean.stdout.match(/^No history exists yet/gm).length, 2);
		const bad = spawnSync(process.execPath, [BIN, "report", "--since", "soon"], { encoding: "utf8", timeout: 30_000 });
		assert.equal(bad.status, 64);
		assert.match(bad.stderr, /needs a date/);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

test("after-numbers: a process the log says it ended twice counts once, with its memory once", () => {
	const ended = (when, target, done = true) => act(when, { act: "end", subject: "process", target, rule: "dead-test-runs", done, freedMb: 100 });
	const lines = [
		line("23T00:00:00.000", { disk: { lowestBytes: GIB } }),
		ended("23T00:00:01.000", "4201 (sample-runner)"),
		ended("23T00:00:02.000", "4201 (sample-runner)"),
		ended("23T00:00:03.000", "4202 (other-runner)"),
		ended("23T00:00:04.000", "4203 (third-runner)", false),
	];
	const n = afterNumbers(lines, WINDOW);
	assert.equal(n.ended, 2);
	assert.equal(n.freedMb, 200);
});

// A process that came back after it was ended freed nothing: its memory is not in the total (relief names it in a
// `respawning` line within ten minutes of the end, by its full command).
test("after-numbers: an ended process that came back is left out of the memory freed", () => {
	const end = (when, pid, name, mb) => act(when, { act: "end", subject: "process", target: `${pid} (${name})`, rule: "gone-session-leftover", done: true, freedMb: mb });
	const lines = [
		line("20T23:00:00.000", { start: 100, probe: 101, node: [] }),
		end("23T00:00:01.000", 11, "zsh", 100),
		end("23T00:00:02.000", 12, "node worker.mjs", 200),
		end("23T00:00:03.000", 13, "node other.mjs", 400),
		line("23T00:05:00.000", { relief: "respawning", name: "/usr/local/bin/node /srv/worker.mjs --serve" }),
		// came back, but more than ten minutes after the end: that end still counts
		line("23T00:30:00.000", { relief: "respawning", name: "/usr/local/bin/node /srv/other.mjs" }),
	];
	const n = afterNumbers(lines, WINDOW);
	assert.equal(n.freedMb, 500);
	assert.equal(n.ended, 3);
});

test("after-came-back: a process or folder that comes back within a day takes its amount out of the total", () => {
	const jobs = [];
	// One background job ended 5 times an hour apart, each with a new id: only the last one counts.
	for (let i = 0; i < 5; i++) jobs.push(act(`23T0${i}:00:00.000`, { act: "end", subject: "process", target: `${100 + i} (agent-loop)`, rule: "idle", done: true, freedMb: 100 }));
	// A folder removed, made again, removed again two hours later: only the second counts.
	jobs.push(act("23T01:00:00.000", { act: "remove", rule: "caches", target: "/tmp/again", done: true, freedBytes: 4 * GIB }));
	jobs.push(act("23T03:00:00.000", { act: "remove", rule: "caches", target: "/tmp/again", done: true, freedBytes: 4 * GIB }));
	// The same folder a day and an hour later is a new removal, so the first still counts.
	jobs.push(act("21T01:00:00.000", { act: "remove", rule: "caches", target: "/tmp/slow", done: true, freedBytes: GIB }));
	jobs.push(act("22T02:00:00.000", { act: "remove", rule: "caches", target: "/tmp/slow", done: true, freedBytes: GIB }));
	const n = afterNumbers([line("20T00:00:00.000", { start: 1 }), ...jobs], WINDOW);
	assert.equal(n.freedMb, 100);
	assert.equal(n.freedBytes, 6 * GIB);
	assert.equal(n.ended, 5);
});

test("after-full-log: afterNumbers reads 200,000 log lines without a stack overflow", () => {
	const t0 = Date.parse("2026-12-01T00:00:00Z");
	const lines = [];
	for (let i = 0; i < 200_000; i++) lines.push({ at: new Date(t0 + i * 3000).toISOString(), disk: { lowestBytes: 1e9 } });
	const n = afterNumbers(lines, { from: t0, to: t0 + 7 * 864e5 });
	assert.equal(n.covered, true);
	assert.ok(n.coveredDays > 0 && n.coveredDays <= 7, String(n.coveredDays));
});

test("after-short-log: a 2-minute log states its hours and prints the numbers, not no-history", () => {
	const t0 = Date.parse("2026-12-04T00:00:00Z");
	const lines = [];
	for (let i = 0; i < 120; i++) lines.push({ at: new Date(t0 + i * 1000).toISOString(), disk: { lowestBytes: 5 * GIB } });
	const n = afterNumbers(lines, { from: Date.parse("2026-12-01T00:00:00Z"), to: Date.parse("2026-12-08T00:00:00Z") });
	assert.equal(n.covered, true);
	const text = formatAfter(n);
	assert.match(text, /Engine log covers: 1 hour of 7 days/);
	assert.doesNotMatch(text, /No history/);
	assert.match(text, /Lowest free disk: 5\.0 GB|Lowest free disk: 5 GB|Lowest free disk: (?!unknown)/);
	assert.match(text, /Note: the engine log starts/);
});

test("after-full-log: self and spell lines are read from a long log (most is a loop)", () => {
	const t0 = Date.parse("2026-12-01T00:00:00Z");
	const lines = [];
	for (let i = 0; i < 200_000; i++) {
		const at = new Date(t0 + i * 3000).toISOString();
		lines.push(i % 2 ? { at, self: { rssMb: 50 + (i % 7), heapMb: 10, cpuPct: 0.1, peakMb: 60 + (i % 9) } } : { at, memorySpell: { start: new Date(t0 + i * 3000 - (i % 100) * 1000).toISOString(), end: at, sec: i % 100, peak: "warn", freedMb: 0, handSteps: [] } });
	}
	const n = afterNumbers(lines, { from: t0, to: t0 + 7 * 864e5 });
	assert.equal(n.self.peakMb, 68);
	assert.equal(n.memory.longestSec, 98);
});

test("after-gap: an engine log with no line inside the window does not cover it", () => {
	const lines = [line("10T00:00:00.000", { self: {} }), line("29T00:00:00.000", { self: {} })];
	const n = afterNumbers(lines, WINDOW);
	assert.equal(n.covered, false);
	assert.equal(n.freedBytes, null);
	assert.equal(n.ended, null);
	assert.equal(n.alerts, null);
	assert.ok(Number.isFinite(n.firstAt));
	const text = formatAfter(n);
	assert.match(text, /^The engine log has no entries in this window; it began 2026-12-10 00:00 UTC\.$/m);
	assert.doesNotMatch(text, /No history exists yet/);
});

test("after-spell-spans: a spell that spans the window with no line in it covers it", () => {
	const lines = [{ at: "2026-12-10T00:00:00Z" }, { at: "2026-12-24T00:00:00Z", memorySpell: { start: "2026-12-15T00:00:00Z", end: "2026-12-24T00:00:00Z" } }];
	const from = Date.parse("2026-12-19T00:00:00Z");
	const to = Date.parse("2026-12-22T00:00:00Z");
	const n = afterNumbers(lines, { from, to });
	assert.equal(n.covered, true);
	assert.equal(n.coveredDays, 3);
	assert.equal(n.memory.count, 1);
	assert.equal(n.memory.longestSec, 3 * 86400);
	assert.match(formatAfter(n), /Engine log covers: 3 of 3 days/);
});

test("after-non-object-line: a log line that is not an object is skipped, not a crash", () => {
	const home = join(fileURLToPath(new URL(".", import.meta.url)), `.tmp-nonobj-${process.pid}`);
	mkdirSync(join(home, ".swarmjanitor"), { recursive: true });
	try {
		writeFileSync(join(home, ".swarmjanitor", "engine.log"), '{"at":"2026-12-24T00:00:00Z"}\nnull\n5\n[1]\n');
		const r = spawnSync(process.execPath, [fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url)), "report", "--since", "2026-12-19"], { env: { ...process.env, HOME: home }, encoding: "utf8" });
		assert.equal(r.status, 0, r.stderr);
		assert.doesNotMatch(r.stderr, /TypeError/);
	} finally {
		rmSync(home, { recursive: true, force: true });
	}
});
