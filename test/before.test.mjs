// `swarmjanitor report --before`: the old tools' numbers from sample logs in the shape Virama and Trash Panda write.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { beforeNumbers, duration, formatBefore, hotSpells, span, windowOf } from "../src/before.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const GIB = 1024 ** 3;
const at = (s) => `2026-12-${s}Z`;
const ms = (s) => Date.parse(at(s));
const WINDOW = { from: ms("14T00:00:00.000"), to: ms("21T00:00:00.000") };

// Virama's log, in its live shape: one memory spell of 4 min 10 s and one of 30 s, one CPU spell cut short by a
// restart (it ends at the last line before the new life), and one memory spell before the window that does not count.
const VIRAMA = [
	{ at: at("10T08:00:00.000"), action: "verdict", verdict: "hot", cpu: 20, pressure: 2, cause: "memory", holdSec: 30 },
	{ at: at("10T08:05:00.000"), action: "verdict", verdict: "cool", cpu: 20, pressure: 1, cause: null, holdSec: 30 },
	{ at: at("15T10:00:00.000"), action: "verdict", verdict: "hot", cpu: 30, pressure: 2, cause: "memory", holdSec: 30 },
	{ at: at("15T10:00:01.000"), action: "pause-bulk", cause: "memory", run: "node", processes: 3, cpu: 0, memMb: 80, result: "paused" },
	{ at: at("15T10:00:02.000"), action: "end-dead-work", cause: "memory", result: "ended orphan", processes: 2, forced: 0, runs: [{ run: "node", processes: 2, cpu: 0, memMb: 4 }] },
	{ at: at("15T10:00:03.000"), action: "end-idle-tool-servers", cause: "memory", result: "ended", processes: 4, forced: 0, freedMemMb: 33, runs: [] },
	{ at: at("15T10:00:04.000"), action: "end-leftover-tests", cause: "memory", result: "none found", kept: {} },
	{ at: at("15T10:00:05.000"), action: "pause-bulk", cause: "memory", result: "no pausable run" },
	{ at: at("15T10:04:10.000"), action: "verdict", verdict: "cool", cpu: 30, pressure: 1, cause: null, holdSec: 30 },
	{ at: at("15T10:05:00.000"), action: "resume", why: "cool", run: "node", processes: 3, pausedSince: at("15T10:00:01.000") },
	{ at: at("16T09:00:00.000"), action: "verdict", verdict: "hot", cpu: 98, pressure: 1, cause: "cpu", holdSec: 30 },
	{ at: at("16T09:00:01.000"), action: "cap-pause", kind: "x", run: "claude", processes: 2, cap: 1, live: 2, running: 1, result: "paused" },
	{ at: at("16T09:00:02.000"), action: "safety-check", result: "ALERT: processes still stopped after resume", alert: true },
	{ at: at("16T09:02:00.000"), action: "reading", cpu10s: 97, pressure: 1, verdict: "hot", cause: "cpu" },
	{ at: at("16T11:00:00.000"), action: "start", highMark: 90, lowMark: 70, intervalSec: 1, dryRun: false },
	{ at: at("16T11:00:01.000"), action: "verdict", verdict: "cool", cpu: 25, pressure: 1, cause: null, holdSec: 30, initial: true },
	{ at: at("17T12:00:00.000"), action: "verdict", verdict: "hot", cpu: 20, pressure: 4, cause: "memory", holdSec: 30 },
	{ at: at("17T12:00:30.000"), action: "verdict", verdict: "cool", cpu: 20, pressure: 1, cause: null, holdSec: 30 },
	{ at: at("21T01:00:00.000"), action: "reading", cpu10s: 20, pressure: 1, verdict: "cool", cause: null },
];

const kinds = (over) => ({ chrome: { items: 0, freedBytes: 0 }, worktrees: { items: 0, freedBytes: 0 }, scratch: { items: 0, freedBytes: 0 }, uv: { items: 0, freedBytes: 0 }, ...over });
const run = (finishedAt, more) => ({ by: "sessionEnd", only: null, startedAt: finishedAt, finishedAt, preview: false, removed: 0, freedBytes: 0, critical: false, freeBefore: 120 * GIB, freeAfter: 120 * GIB, kinds: kinds({}), warnings: [], ...more });

// Trash Panda's run history: two real runs and one preview run in the window, one real run before it; one run warned.
const RUNS = [
	run(at("12T00:00:00.000"), { freedBytes: 9 * GIB, freeAfter: 10 * GIB, kinds: kinds({ uv: { items: 50, freedBytes: 9 * GIB } }) }),
	run(at("15T00:00:00.000"), { freedBytes: 2 * GIB, removed: 3, kinds: kinds({ chrome: { items: 2, freedBytes: GIB }, scratch: { items: 1, freedBytes: GIB } }), warnings: [{ code: "slow", text: "slow" }] }),
	run(at("18T00:00:00.000"), { freedBytes: GIB, removed: 4, freeBefore: 80 * GIB, freeAfter: 81 * GIB, kinds: kinds({ scratch: { items: 4, freedBytes: GIB } }) }),
	run(at("19T00:00:00.000"), { preview: true, freedBytes: 5 * GIB, kinds: kinds({ uv: { items: 9, freedBytes: 5 * GIB } }) }),
];
// Trash Panda's removal log: seven items in the window (one of unknown size), one before it.
const item = (when, kind, bytes) => ({ at: at(when), path: `/tmp/sample/${kind}`, kind, bytes, reason: "a made-up reason", reader: null });
const REMOVALS = [
	item("12T00:00:00.000", "uv", 9 * GIB),
	item("15T00:00:00.000", "chrome", GIB / 2),
	item("15T00:00:00.000", "chrome", GIB / 2),
	item("15T00:00:00.000", "scratch", null),
	...["18T00:00:00.000", "18T00:00:00.000", "18T00:00:00.000", "18T00:00:00.000"].map((w) => item(w, "scratch", GIB / 2)),
];
const EVENTS = [
	{ at: at("17T03:00:00.000"), mark: "low", to: "under", markPct: 20, freeBytes: 74 * GIB, freePct: 15 },
	{ at: at("17T04:00:00.000"), mark: "low", to: "back", markPct: 20, freeBytes: 100 * GIB, freePct: 21, underSec: 3600 },
];

test("before-spells: hot verdicts make spells, and a restart ends an open spell at the last line before it", () => {
	const spells = hotSpells(VIRAMA);
	assert.deepEqual(
		spells.map((s) => [s.cause, (s.end - s.start) / 1000]),
		[["memory", 300], ["memory", 250], ["cpu", 120], ["memory", 30]],
	);
});

test("before-numbers: every number for the window, from both tools' logs", () => {
	const n = beforeNumbers({ virama: VIRAMA, runs: RUNS, removals: REMOVALS, events: EVENTS }, WINDOW);
	assert.deepEqual(n.memory, { count: 2, longestSec: 250 });
	assert.deepEqual(n.cpu, { count: 1, longestSec: 120 });
	assert.equal(n.lowestFreeBytes, 74 * GIB);
	assert.equal(n.freedBytes, 3 * GIB);
	assert.equal(n.unsized, 1);
	assert.equal(n.ended, 6);
	assert.equal(n.paused, 5);
	assert.deepEqual(n.removed, { total: 7, byKind: { chrome: 2, scratch: 5 } });
	assert.deepEqual(n.alerts, { virama: 1, trashPanda: 1 });
	assert.deepEqual(n.partial.map((p) => p.log), ["Trash Panda's event log"]);
	assert.equal(
		formatBefore(n),
		[
			"Before Swarm Janitor: Virama and Trash Panda, from their logs",
			"Window: 2026-12-14 00:00 UTC to 2026-12-21 00:00 UTC (7 days)",
			"Memory-hot spells: 2, longest 4 min 10 s",
			"CPU-hot spells: 1, longest 2 min 0 s",
			"Lowest free disk: 74.0 GB",
			"Space freed: 3.0 GB and 1 items of unknown size",
			"Processes ended: 6",
			"Processes paused: 5",
			"Items removed: 7 (scratch 5, chrome 2)",
			"Alerts sent: 2 (Trash Panda run warnings 1, Virama 1; Trash Panda's low-disk alerts are not logged)",
			"Virama's log covers: 0.2 of 7 days",
			"Trash Panda's removal log covers: 0.1 of 7 days",
			"Trash Panda's run history covers: 0.1 of 7 days",
			"Trash Panda's event log covers: 0.1 of 7 days",
			"Note: Trash Panda's event log starts 2026-12-17 03:00 UTC, so its numbers cover only that part of the window.",
			"",
		].join("\n"),
	);
});

test("before-unknown: a number no log holds prints as unknown, never as zero", () => {
	const none = formatBefore(beforeNumbers({ virama: [], runs: [], removals: [], events: [] }, WINDOW));
	assert.doesNotMatch(none, /unknown/);
	assert.match(none, /^No history exists yet: the old tools' logs have no entries\.$/m);
	// Logs that end before the window hold entries, so they are not "no history".
	const ended = formatBefore(beforeNumbers({ virama: VIRAMA.slice(0, 2), runs: [], removals: [], events: [] }, WINDOW));
	assert.match(ended, /^The old tools' logs have no entries in this window; they began \d{4}-\d\d-\d\d \d\d:\d\d UTC\.$/m);
	assert.doesNotMatch(ended, /No history exists yet/);
	// A log that ends before the window holds nothing for it.
	const old = beforeNumbers({ virama: VIRAMA.slice(0, 2), runs: RUNS.slice(0, 1), removals: REMOVALS.slice(0, 1), events: [] }, WINDOW);
	assert.equal(old.memory, null);
	assert.equal(old.freedBytes, null);
	// Trash Panda's log reaches the window but holds no free-space reading in it: that one number is unknown.
	const quiet = beforeNumbers({ virama: [], runs: [run(at("13T00:00:00.000")), run(at("22T00:00:00.000"))], removals: [item("13T00:00:00.000", "uv", 1), item("22T00:00:00.000", "uv", 1)], events: [] }, WINDOW);
	assert.equal(quiet.lowestFreeBytes, null);
	// Those logs hold no line inside the window, so the numbers they would give are unknown, not zero.
	assert.equal(quiet.freedBytes, null);
	assert.equal(quiet.alerts.trashPanda, null);
	// The mark events reach back further than the run history: the run numbers stay unknown, the reading counts.
	const eventsOnly = beforeNumbers({ virama: [], runs: [run(at("22T00:00:00.000"))], removals: [], events: EVENTS }, WINDOW);
	assert.equal(eventsOnly.lowestFreeBytes, 74 * GIB);
	assert.equal(eventsOnly.freedBytes, null);
	assert.equal(eventsOnly.removed, null);
	assert.deepEqual(eventsOnly.alerts, { virama: null, trashPanda: null });
});

test("before-partial: a log that starts inside the window is named with its start", () => {
	const n = beforeNumbers({ virama: VIRAMA.slice(10), runs: RUNS.slice(2), removals: REMOVALS, events: EVENTS }, WINDOW);
	assert.deepEqual(n.partial, [
		{ log: "Virama's log", from: ms("16T09:00:00.000") },
		{ log: "Trash Panda's run history", from: ms("18T00:00:00.000") },
		{ log: "Trash Panda's event log", from: ms("17T03:00:00.000") },
	]);
	const text = formatBefore(n);
	assert.match(text, /^Note: Virama's log starts 2026-12-16 09:00 UTC, so its numbers cover only that part of the window\.$/m);
	assert.match(text, /^Note: Trash Panda's run history starts 2026-12-18 00:00 UTC/m);
});

test("before-window: 7 days up to now by default, or around --from and --to", () => {
	const now = ms("21T00:00:00.000");
	assert.deepEqual(windowOf([], now), WINDOW);
	assert.deepEqual(windowOf(["--to", at("21T00:00:00.000")], 0), WINDOW);
	assert.deepEqual(windowOf(["--from", at("14T00:00:00.000")], 0), WINDOW);
	assert.match(windowOf(["--to", "soon"]).error, /need a date/);
	assert.match(windowOf(["--from", at("21T00:00:00.000"), "--to", at("14T00:00:00.000")]).error, /before --to/);
	assert.equal(duration(45), "45 s");
	assert.equal(duration(7500), "2 h 5 min");
});

test("before-cli: `swarmjanitor report --before` reads the logs under the home folder", () => {
	const home = process.env.HOME;
	const write = (dir, name, lines) => {
		mkdirSync(join(home, dir), { recursive: true });
		writeFileSync(join(home, dir, name), `${lines.map((l) => JSON.stringify(l)).join("\n")}\nnot json\n`);
	};
	// The rotated copy holds the older lines.
	write(".virama", "log.jsonl.1", VIRAMA.slice(0, 10));
	write(".virama", "log.jsonl", VIRAMA.slice(10));
	write(".trash-panda", "history.jsonl", RUNS);
	write(".trash-panda", "events.jsonl", EVENTS);
	write(".trash-panda", "removals.jsonl", REMOVALS);
	try {
		const r = spawnSync(process.execPath, [BIN, "report", "--before", "--to", at("21T00:00:00.000")], { encoding: "utf8", timeout: 30_000 });
		assert.equal(r.status, 0, r.stderr);
		assert.equal(r.stdout, formatBefore(beforeNumbers({ virama: VIRAMA, runs: RUNS, removals: REMOVALS, events: EVENTS }, WINDOW)));
		const bad = spawnSync(process.execPath, [BIN, "report"], { encoding: "utf8", timeout: 30_000 });
		assert.equal(bad.status, 64);
		assert.match(bad.stderr, /needs --since <date> \(this Mac since the swap\) or --before/);
	} finally {
		rmSync(join(home, ".virama"), { recursive: true, force: true });
		rmSync(join(home, ".trash-panda"), { recursive: true, force: true });
	}
});

test("before-full-log: span reads 200,000 lines, and a 300,000-line log of 150,000 spells has a longest spell", () => {
	const t0 = Date.parse("2026-12-14T00:00:00Z");
	const lines = [];
	for (let i = 0; i < 300_000; i++) {
		const at = new Date(t0 + i * 1000).toISOString();
		lines.push(i % 2 ? { at, action: "verdict", verdict: "cool", cpu: 1, pressure: 1, cause: null, holdSec: 30 } : { at, action: "verdict", verdict: "hot", cpu: 30, pressure: 2, cause: "memory", holdSec: 30 });
	}
	const s = span(lines.slice(0, 200_000));
	assert.deepEqual(s, { first: t0, last: t0 + 199_999 * 1000 });
	const n = beforeNumbers({ virama: lines, runs: [], removals: [], events: [] }, { from: t0, to: t0 + 7 * 864e5 });
	assert.equal(n.memory.count, 150_000);
	assert.equal(n.memory.longestSec, 1);
});

test("before-gap: a log with lines before and after the window but none inside it does not cover it", () => {
	const v = (t) => ({ at: at(t), action: "verdict", verdict: "cool", cause: null });
	const gap = beforeNumbers(
		{ virama: [v("01T00:00:00.000"), v("30T00:00:00.000")], runs: [run(at("01T00:00:00.000")), run(at("30T00:00:00.000"))], removals: [item("01T00:00:00.000", "uv", 1), item("30T00:00:00.000", "uv", 1)], events: [] },
		WINDOW,
	);
	assert.equal(gap.memory, null);
	assert.equal(gap.cpu, null);
	assert.equal(gap.ended, null);
	assert.equal(gap.freedBytes, null);
	assert.equal(gap.removed, null);
	assert.deepEqual(gap.alerts, { virama: null, trashPanda: null });
	assert.deepEqual(gap.partial, []);
});

test("before-spanning-spell: a hot spell that spans the window is counted, the line counts stay unknown, and the sentence is true", () => {
	const virama = [
		{ at: at("01T00:00:00.000"), action: "verdict", verdict: "hot", cause: "memory" },
		{ at: at("30T00:00:00.000"), action: "verdict", verdict: "cool", cause: null },
	];
	const n = beforeNumbers({ virama, runs: [], removals: [], events: [] }, WINDOW);
	assert.deepEqual(n.memory, { count: 1, longestSec: 7 * 86400 });
	assert.deepEqual(n.cpu, { count: 0, longestSec: null });
	assert.equal(n.ended, null);
	assert.equal(n.paused, null);
	assert.equal(n.alerts.virama, null);
	assert.match(formatBefore(n), /^Memory-hot spells: 1, longest 168 h 0 min$/m);
	// No spell and no line in the window: the logs began before it, and the report says so.
	const none = formatBefore(beforeNumbers({ virama: [{ ...virama[1], at: at("01T00:00:00.000") }, virama[1]], runs: [], removals: [], events: [] }, WINDOW));
	assert.match(none, /^The old tools' logs have no entries in this window; they began 2026-12-01 00:00 UTC\.$/m);
	const after = formatBefore(beforeNumbers({ virama: [{ ...virama[1], at: at("25T00:00:00.000") }], runs: [], removals: [], events: [] }, WINDOW));
	assert.match(after, /^No history exists yet: the old tools' logs began 2026-12-25 00:00 UTC\.$/m);
});

test("before-cli-json: `report --before --json` prints the numbers as JSON", () => {
	const home = process.env.HOME;
	mkdirSync(join(home, ".virama"), { recursive: true });
	writeFileSync(join(home, ".virama", "log.jsonl"), `${JSON.stringify(VIRAMA[2])}\n${JSON.stringify(VIRAMA[8])}\n`);
	try {
		const r = spawnSync(process.execPath, [BIN, "report", "--before", "--json", "--to", at("21T00:00:00.000")], { encoding: "utf8", timeout: 30_000 });
		assert.equal(r.status, 0, r.stderr);
		const out = JSON.parse(r.stdout);
		assert.equal(out.from, WINDOW.from);
		assert.deepEqual(out.memory, { count: 1, longestSec: 250 });
	} finally {
		rmSync(join(home, ".virama"), { recursive: true, force: true });
	}
});

test("the event log alone sets when the old tools' logs began", () => {
	const from = Date.parse("2026-12-01T00:00:00Z");
	const to = Date.parse("2026-12-08T00:00:00Z");
	const ev = (at) => [{ at, freeBytes: 1e9 }];
	const early = beforeNumbers({ virama: [], runs: [], removals: [], events: ev("2026-11-30T00:00:00Z") }, { from, to });
	assert.equal(early.firstAt, Date.parse("2026-11-30T00:00:00Z"));
	assert.match(formatBefore(early), /have no entries in this window; they began 2026-11-30 00:00 UTC\./);
	const later = beforeNumbers({ virama: [], runs: [], removals: [{ at: "2026-12-10T00:00:00Z", kind: "cache", bytes: 1 }], events: ev("2026-11-20T00:00:00Z") }, { from, to });
	assert.equal(later.firstAt, Date.parse("2026-11-20T00:00:00Z"));
});

test("an event log that starts inside the window is named as a late start", () => {
	const from = Date.parse("2026-12-01T00:00:00Z");
	const to = Date.parse("2026-12-08T00:00:00Z");
	const n = beforeNumbers({ virama: [], runs: [], removals: [], events: [{ at: "2026-12-05T00:00:00Z", freeBytes: 1e9 }] }, { from, to });
	assert.deepEqual(n.partial.map((p) => p.log), ["Trash Panda's event log"]);
});

test("before-coverage-stated: each old log's covered days are printed, also when a log ends early", () => {
	const hourly = (from, hours, make) => Array.from({ length: hours }, (_, i) => make(new Date(Date.parse(from) + i * 3_600_000).toISOString()));
	const window = { from: Date.parse("2026-12-01T00:00:00Z"), to: Date.parse("2026-12-08T00:00:00Z") };
	const virama = hourly("2026-12-01T00:00:00Z", 24, (at) => ({ at, action: "verdict", verdict: "cool" }));
	const removals = hourly("2026-12-01T00:00:00Z", 5, (at) => ({ at, kind: "cache", bytes: 1 }));
	const n = beforeNumbers({ virama, runs: [], removals, events: [] }, window);
	assert.deepEqual(n.logs, [
		{ log: "Virama's log", coveredDays: 1, coveredHours: 24, missing: false },
		{ log: "Trash Panda's removal log", coveredDays: 0.2, coveredHours: 5, missing: false },
		{ log: "Trash Panda's run history", coveredDays: 0, coveredHours: 0, missing: true },
		{ log: "Trash Panda's event log", coveredDays: 0, coveredHours: 0, missing: true },
	]);
	const text = formatBefore(n);
	assert.match(text, /^Virama's log covers: 1 of 7 days$/m);
	assert.match(text, /^Trash Panda's removal log covers: 0\.2 of 7 days$/m);
	assert.match(text, /^Trash Panda's run history covers: 0 of 7 days \(no log\)$/m);
	const few = beforeNumbers({ virama: virama.slice(0, 1), runs: [], removals: [], events: [] }, window);
	assert.match(formatBefore(few), /^Virama's log covers: 1 hour of 7 days$/m);
});

const WIN7 = { from: Date.parse("2026-12-01T00:00:00Z"), to: Date.parse("2026-12-08T00:00:00Z") };

test("before-coverage-stated: no line in the window still prints each log's covers line", () => {
	const virama = [{ at: "2026-11-30T00:00:00Z", action: "verdict", verdict: "cool" }];
	const n = beforeNumbers({ virama, runs: [], removals: [], events: [] }, WIN7);
	const text = formatBefore(n);
	assert.match(text, /have no entries in this window/);
	assert.match(text, /^Virama's log covers: 0 of 7 days$/m);
	assert.match(text, /^Trash Panda's event log covers: 0 of 7 days \(no log\)$/m);
	assert.equal(n.logs[0].coveredDays, 0);
});

test("before-coverage-stated: a spell over the window counts its hours as covered", () => {
	const virama = [
		{ at: "2026-11-30T00:00:00Z", action: "verdict", verdict: "hot", cause: "memory" },
		{ at: "2026-12-09T00:00:00Z", action: "verdict", verdict: "cool" },
	];
	const n = beforeNumbers({ virama, runs: [], removals: [], events: [] }, WIN7);
	assert.equal(n.logs[0].coveredHours, 168);
	const text = formatBefore(n);
	assert.match(text, /^Memory-hot spells: 1, longest 168 h 0 min$/m);
	assert.match(text, /^Virama's log covers: 7 of 7 days$/m);
});

test("before-coverage-stated: with only the event log present, all four logs are named and three read no log", () => {
	const events = [{ at: "2026-12-03T00:00:00Z", freeBytes: 1e9 }];
	const text = formatBefore(beforeNumbers({ virama: [], runs: [], removals: [], events }, WIN7));
	assert.match(text, /^Virama's log covers: 0 of 7 days \(no log\)$/m);
	assert.match(text, /^Trash Panda's removal log covers: 0 of 7 days \(no log\)$/m);
	assert.match(text, /^Trash Panda's run history covers: 0 of 7 days \(no log\)$/m);
	assert.match(text, /^Trash Panda's event log covers: 1 hour of 7 days$/m);
});
