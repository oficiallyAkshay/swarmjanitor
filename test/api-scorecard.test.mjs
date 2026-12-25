// The scorecard read (/v1/scorecard): each number of a window equals the one `swarmjanitor report --since` prints
// for the same window (src/after.mjs), a number the engine does not record comes back as null (not measured), and the
// read starts no walk.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { afterNumbers, readEngineLog } from "../src/after.mjs";
import { createApi } from "../src/api.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const HOUR = 3_600_000;
const iso = (ms) => new Date(ms).toISOString();
const live = () => ({ version: "1", commit: "abc", startedAt: iso(NOW - 40 * 24 * HOUR), verdict: "cool", reading: {}, self: {} });

/** An engine log in the live line shapes: act, self, disk and spell lines, some inside the 6 hours and some older. */
function planted() {
	const dir = mkdtempSync(join(tmpdir(), "scorecard-"));
	const lines = [
		{ at: iso(NOW - 40 * 24 * HOUR), start: true },
		{ at: iso(NOW - 2 * HOUR), act: { act: "remove", rule: "worktrees", target: "/w/one", done: true, freedBytes: 3e9 } },
		{ at: iso(NOW - 2 * HOUR), act: { act: "end", rule: "idle-tool-servers", subject: "process", target: "13 server-c", done: true, freedMb: 500 } },
		{ at: iso(NOW - 2 * HOUR), act: { act: "pause", rule: "bulk-work", done: true } },
		{ at: iso(NOW - 3 * HOUR), self: { rssMb: 40, peakMb: 55, cpuPct: 0.5 } },
		{ at: iso(NOW - 3 * HOUR + 60_000), self: { rssMb: 44, peakMb: 60, cpuPct: 1.5 } },
		{ at: iso(NOW - 2 * HOUR), memorySpell: { start: iso(NOW - 2 * HOUR - 300_000), end: iso(NOW - 2 * HOUR) } },
		{ at: iso(NOW - 10 * HOUR), cpuSpell: { start: iso(NOW - 10 * HOUR - 120_000), end: iso(NOW - 10 * HOUR) } },
		{ at: iso(NOW - 3 * 24 * HOUR), act: { act: "remove", rule: "temp", target: "/t/two", done: true, freedBytes: 1e9 } },
	];
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	return dir;
}
const read = (dir, query = "") => createApi({ dir, state: live, now: () => NOW }).answer("/v1/scorecard", new URLSearchParams(query));

test("scorecard: each number of a window equals the report's number for the same window", () => {
	const dir = planted();
	const body = read(dir).body;
	assert.deepEqual(body.windows.map((w) => w.window), ["6h", "1d", "1w", "1mo"]);
	const after = afterNumbers(readEngineLog(dir), { from: NOW - 6 * HOUR, to: NOW });
	const six = body.windows[0].numbers;
	assert.equal(six.diskFreedBytes, after.freedBytes);
	assert.equal(six.diskFreedBytes, 3e9);
	assert.equal(six.memoryFreedMb, after.freedMb);
	assert.equal(six.processesStopped, after.ended);
	assert.equal(six.stepIns, after.ended + after.paused + after.removed.total);
	assert.equal(six.ownMemoryMb, after.self.peakMb);
	assert.equal(six.ownCpuPct, after.self.meanCpuPct);
	assert.equal(six.hotTimes, after.memory.count + after.cpu.count);
	assert.equal(six.hotTimes, 1);
	// The week holds the older removal too; the 6 hours do not.
	assert.equal(body.windows[2].numbers.diskFreedBytes, 4e9);
});

test("scorecard: a number the engine does not record is null, never zero", () => {
	const dir = planted();
	const six = read(dir).body.windows[0].numbers;
	for (const name of ["right", "wrong", "missed", "unclassifiedGb"]) {
		assert.ok(name in six, name);
		assert.equal(six[name], null, name);
	}
	// A window the log does not reach has no number at all, not zeros.
	const empty = mkdtempSync(join(tmpdir(), "scorecard-empty-"));
	const none = read(empty).body.windows[0].numbers;
	for (const v of Object.values(none)) assert.equal(v, null);
});

test("scorecard: the hot times are points over time, cut to the window", () => {
	const body = read(planted()).body;
	assert.deepEqual(body.windows[0].hot, [{ kind: "memory", start: iso(NOW - 2 * HOUR - 300_000), end: iso(NOW - 2 * HOUR), seconds: 300 }]);
	assert.equal(body.windows[1].hot.length, 2);
});

test("scorecard: the read starts no walk and answers the same cursor while nothing changed", () => {
	const dir = planted();
	const api = createApi({ dir, state: live, now: () => NOW });
	const a = api.answer("/v1/scorecard", new URLSearchParams()).body;
	assert.equal(api.answer("/v1/scorecard", new URLSearchParams(`since=${a.cursor}`)).body.changed, false);
});

test("scorecard: CPU freed sums the ended processes' CPU once the engine records it, and is null before", () => {
	const dir = planted();
	assert.equal(read(dir).body.windows[0].numbers.cpuFreed, null);
	const lines = [
		{ at: iso(NOW - 40 * 24 * HOUR), start: true },
		{ at: iso(NOW - 2 * HOUR), act: { act: "end", rule: "idle-tool-servers", done: true, subject: "process", target: "11 server-a", freedMb: 500, freedCpuPct: 12.5 } },
		{ at: iso(NOW - 1 * HOUR), act: { act: "end", rule: "idle-tool-servers", done: true, subject: "process", target: "12 server-b", freedMb: 100, freedCpuPct: 2 } },
	];
	const withCpu = mkdtempSync(join(tmpdir(), "scorecard-cpu-"));
	writeFileSync(join(withCpu, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const six = read(withCpu).body.windows[0].numbers;
	assert.equal(six.cpuFreed, 14.5);
	assert.equal(six.cpuFreed, afterNumbers(readEngineLog(withCpu), { from: NOW - 6 * HOUR, to: NOW }).freedCpuPct);
});
