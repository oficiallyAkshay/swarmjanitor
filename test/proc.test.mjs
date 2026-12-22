// Virama's process reader (src/proc.mjs): the process table, grouped into runs of bulk work.

import assert from "node:assert/strict";
import { test } from "node:test";
import { findRuns, parsePs, samePid } from "../src/proc.mjs";

const T1 = "Wed Nov 25 21:00:00 2026";
const T2 = "Wed Nov 25 21:05:00 2026";
const T3 = "Wed Nov 25 21:10:00 2026";

function table(rows) {
	return parsePs(rows.map(([pid, ppid, stat, start, cmd]) => `${pid} ${ppid} ${stat} 12.5 ${start} ${cmd}`).join("\n"));
}

// A Claude session (never touched), two test runs under it, one git run, and a run that calls a model.
function world() {
	return [
		[100, 1, "S", T1, "/Applications/Claude.app/Contents/MacOS/claude --output-format stream-json"],
		[200, 100, "S", T1, "/bin/zsh -c node --test test/"],
		[201, 200, "S", T1, "node --test test/"],
		[202, 201, "S", T1, "node /repo/test/a.test.mjs"],
		[300, 100, "S", T3, "/bin/zsh -c claude plugin test ."],
		[301, 300, "S", T3, "claude plugin test ."],
		[302, 301, "S", T3, "claude plugin test --file a"],
		[303, 301, "S", T3, "claude plugin test --file b"],
		[400, 100, "S", T2, "node --test --coverage"],
		[401, 400, "S", T2, "/usr/bin/git -C /repo status"],
		[500, 100, "S", T2, "node --test smoke"],
		[501, 500, "S", T2, "claude -p summarise"],
		[600, 100, "S+", T3, "node --test watched"],
	];
}

// The settings a run finder reads, compiled as the engine compiles them: "program:" matches the program and its
// first argument only, and each pattern keeps its source, which names the run's kind.
function patterns(list) {
	return list.map((src) => {
		const program = src.startsWith("program:");
		return Object.assign(new RegExp(program ? src.slice("program:".length) : src), { programOnly: program, src });
	});
}

function setup(rows = world(), extra = {}) {
	const c = { bulk: ["^node --test", "^claude plugin test \\.$"], neverTouch: ["claude -p", "stream-json"], lowerOnly: ["(^|/)git( |$)"], lowerOnlyUnder: [], pauseForeground: false, ...extra };
	const cfg = { bulkRe: patterns(c.bulk), neverTouchRe: patterns(c.neverTouch), lowerOnlyRe: patterns(c.lowerOnly), lowerOnlyUnderRe: patterns(c.lowerOnlyUnder), pauseForeground: c.pauseForeground };
	return { cfg, state: { rows: rows.map((r) => [...r]) } };
}

test("runs are found at their top bulk command, with their whole tree", () => {
	const { cfg, state } = setup();
	const runs = findRuns(table(state.rows), cfg, -1);
	const byRoot = Object.fromEntries(runs.map((r) => [r.rootPid, r]));
	assert.deepEqual(Object.keys(byRoot).map(Number).sort(), [201, 301, 400, 500, 600]);
	assert.deepEqual(byRoot[301].pids.sort(), [301, 302, 303]);
	assert.equal(byRoot[400].pausable, false, "a run holding git is lowered only");
	assert.equal(byRoot[500].neverTouch, true, "a run that calls a model is never touched");
	assert.equal(byRoot[600].pausable, false, "a run in a terminal's foreground is lowered only");
	assert.equal(byRoot[201].pausable, true);
});

test("git in a temp folder does not block a pause; git in a real repo does; unknown counts as real", () => {
	const rows = [
		[800, 100, "S", T3, "node --test suite"],
		[801, 800, "S", T3, "/usr/bin/git push origin feat"],
	];
	const run = (cwd) => {
		const { cfg, state } = setup(rows);
		return findRuns(table(state.rows), cfg, -1, { cwdOf: () => new Map(cwd ? [[801, cwd]] : []), isAlive: () => true }).find((r) => r.rootPid === 800);
	};
	assert.equal(run("/private/var/folders/xy/T/test-repo").pausable, true);
	assert.equal(run("/home/bob/code/app").pausable, false);
	assert.equal(run(null).pausable, false);
});

test("a git process that exited before its folder was read does not block a pause", () => {
	const rows = [
		[800, 100, "S", T3, "node --test suite"],
		[801, 800, "S", T3, "/usr/bin/git rev-parse HEAD"],
	];
	const { cfg, state } = setup(rows);
	const procs = table(state.rows);
	const gone = findRuns(procs, cfg, -1, { cwdOf: () => new Map(), isAlive: () => false }).find((r) => r.rootPid === 800);
	assert.equal(gone.pausable, true);
	const live = findRuns(procs, cfg, -1, { cwdOf: () => new Map(), isAlive: () => true }).find((r) => r.rootPid === 800);
	assert.equal(live.pausable, false, "a live git with an unreadable folder still blocks");
});

test("lowerOnlyUnder: a run under a matching ancestor is lowered, never paused; off by default", () => {
	const off = setup();
	assert.equal(findRuns(table(off.state.rows), off.cfg, -1).find((r) => r.rootPid === 201).pausable, true);
	const on = setup(world(), { lowerOnlyUnder: ["stream-json"] });
	const runs = findRuns(table(on.state.rows), on.cfg, -1);
	assert.equal(runs.find((r) => r.rootPid === 201).pausable, false, "started under the Claude session");
});

test("a pid counts as the same process only while its start time matches", () => {
	const procs = table([[700, 1, "S", T1, "node --test x"]]);
	assert.equal(samePid(procs, 700, T1), true);
	assert.equal(samePid(procs, 700, T2), false, "a reused pid is another process");
	assert.equal(samePid(procs, 701, T1), false);
});

test("parsePs: reads the user id when ps gives it, and leaves it out when not", () => {
	const [withUid] = parsePs("  412     1   501 Ss    0.0  2048 Mon Dec 21 09:00:00 2026 /usr/bin/node worker.mjs");
	assert.equal(withUid.uid, 501);
	assert.equal(withUid.stat, "Ss");
	assert.equal(withUid.command, "/usr/bin/node worker.mjs");
	const [without] = parsePs("  412     1 Ss    0.0  2048 Mon Dec 21 09:00:00 2026 /usr/bin/node worker.mjs");
	assert.equal(without.uid, undefined);
	assert.equal(without.stat, "Ss");
});
