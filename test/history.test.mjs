// The history log and the stats command, kept from Trash Panda: one line per pass with counts only, rotated at its
// size mark, and `swarmjanitor stats` adds up the last days per loop and per rule.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { appendFileSync, closeSync, existsSync, mkdtempSync, openSync, readFileSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { appendHistory, formatStats, historyFile, historyStats, readHistory, rotateLog } from "../src/history.mjs";

const DAY = 86_400_000;
const NOW = Date.parse("2026-12-21T12:00:00Z");

test("history-lines: each pass is one line of counts, a broken line is skipped, and the file moves aside at its mark", () => {
	const dir = mkdtempSync(join(tmpdir(), "history-"));
	appendHistory(dir, { loop: "slow", rules: { "dead-copies": { candidates: 3, goes: 1 } } }, { now: NOW - 2 * DAY });
	appendFileSync(historyFile(dir), "not json\n");
	appendHistory(dir, { loop: "fast", rules: { "idle-runs": { candidates: 2, goes: 2 } } }, { now: NOW - DAY });
	const lines = readHistory(dir);
	assert.deepEqual(
		lines.map((l) => [l.loop, l.rules]),
		[
			["slow", { "dead-copies": { candidates: 3, goes: 1 } }],
			["fast", { "idle-runs": { candidates: 2, goes: 2 } }],
		],
	);
	assert.doesNotMatch(readFileSync(historyFile(dir), "utf8"), /\//, "no path in a line beside the time");
	appendHistory(dir, { loop: "slow", rules: {} }, { now: NOW, maxBytes: 1 });
	assert.ok(existsSync(`${historyFile(dir)}.1`));
	assert.equal(readHistory(dir).length, 3, "both files are read");
});

test("history-stats: the window holds only its days; each rule's passes, most at once, would-go total and last time", () => {
	const lines = [
		{ at: new Date(NOW - 9 * DAY).toISOString(), loop: "slow", rules: { "dead-copies": { candidates: 9, goes: 9 } } },
		{ at: new Date(NOW - 3 * DAY).toISOString(), loop: "slow", rules: { "dead-copies": { candidates: 4, goes: 1 }, "idle-runs": { candidates: 0, goes: 0 } } },
		{ at: new Date(NOW - DAY).toISOString(), loop: "fast", rules: { "idle-runs": { candidates: 2, goes: 2 } } },
		{ at: new Date(NOW - DAY / 2).toISOString(), loop: "slow", rules: { "dead-copies": { candidates: 1, goes: 0 } } },
	];
	const s = historyStats(lines, { days: 7, now: NOW });
	assert.deepEqual(s.passes, { fast: 1, slow: 2 });
	assert.deepEqual(s.rules["dead-copies"], { passes: 2, mostCandidates: 4, goes: 1, lastGoes: lines[1].at });
	assert.deepEqual(s.rules["idle-runs"], { passes: 1, mostCandidates: 2, goes: 2, lastGoes: lines[2].at });
	const text = formatStats(s);
	assert.match(text, /the last 7 days: 2 slow loop passes, 1 fast loop passes/);
	assert.match(text, /^dead-copies: candidates found in 2 passes \(at most 4 at once\); folders that would go, a separate total: 1, last at /m);
	assert.match(text, /^idle-runs: candidates found in 1 passes \(at most 2 at once\); processes it would act on, a separate total: 2, last at /m);
	assert.equal(formatStats(historyStats([], { now: NOW })), "Swarm Janitor, the last 7 days: 0 slow loop passes, 0 fast loop passes with something to act on.\nNo history yet.\n");
});

test("history-stats-command: swarmjanitor stats prints the last days from the settings folder's history", () => {
	const bin = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
	const dir = join(process.env.HOME, ".swarmjanitor");
	appendHistory(dir, { loop: "slow", rules: { "dead-copies": { candidates: 2, goes: 2 } } });
	const r = spawnSync(process.execPath, [bin, "stats", "--days", "3"], { encoding: "utf8", timeout: 30_000 });
	assert.equal(r.status, 0, r.stderr);
	assert.match(r.stdout, /the last 3 days: 1 slow loop passes/);
	assert.match(r.stdout, /^dead-copies: candidates found in 1 passes \(at most 2 at once\); folders that would go, a separate total: 2/m);
	const bad = spawnSync(process.execPath, [bin, "stats", "--days", "none"], { encoding: "utf8", timeout: 30_000 });
	assert.equal(bad.status, 64);
	assert.match(bad.stderr, /--days needs a number of days/);
});

test("engine-log-rotation: a log past its mark is copied to .1 and emptied in place, so two files at most are kept", () => {
	const dir = mkdtempSync(join(tmpdir(), "history-"));
	const file = join(dir, "engine.log");
	writeFileSync(file, "a".repeat(100));
	assert.equal(rotateLog(file, { maxBytes: 1000 }), false, "under its mark nothing moves");
	assert.equal(existsSync(`${file}.1`), false);
	const fd = openSync(file, "a");
	assert.equal(rotateLog(file, { maxBytes: 50 }), true);
	assert.equal(readFileSync(`${file}.1`, "utf8"), "a".repeat(100));
	assert.equal(readFileSync(file, "utf8"), "", "emptied in place");
	// A writer that holds the file open (launchd) goes on writing at its start.
	writeSync(fd, "next\n");
	closeSync(fd);
	assert.equal(readFileSync(file, "utf8"), "next\n");
	writeFileSync(file, "b".repeat(100));
	rotateLog(file, { maxBytes: 50 });
	assert.equal(readFileSync(`${file}.1`, "utf8"), "b".repeat(100), "the older copy is replaced");
	assert.equal(rotateLog(join(dir, "missing.log")), false, "no log is no error");
});
