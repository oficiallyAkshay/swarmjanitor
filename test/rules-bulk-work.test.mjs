// Virama's lowering, pausing and resuming of bulk work, carried over as the lower-bulk-work, pause-bulk-work and
// resume-bulk-work rules: what each takes from Virama's world (a session, two test runs, a git run, a run that calls a
// model, a watched run), one run a pass for pause and resume, and the checks read again just before the act. The
// record of what was paused, so a restart resumes it, is the engine's and is tested there.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import lower from "../src/rules/lower-bulk-work.mjs";
import pause from "../src/rules/pause-bulk-work.mjs";
import resume from "../src/rules/resume-bulk-work.mjs";
import { neverEndAny, neverEndReason, listsOf } from "../src/virama.mjs";
import { pass, recheck, table } from "./_lib/virama-world.mjs";

const T1 = "Wed Nov 25 21:00:00 2026";
const T2 = "Wed Nov 25 21:05:00 2026";
const T3 = "Wed Nov 25 21:10:00 2026";
const MARKS = { bulk: '["^node --test", "^bun plugin test \\\\.$"]', neverTouch: '["claude -p", "stream-json"]' };
const HOT = { cpuHot: true, memHot: false };
const COOL = { cpuHot: false, memHot: false };

// A Claude session (never touched), two test runs under it, one git run, a run that calls a model, a watched run.
// Virama had a `claude plugin test` run here; the protected list now guards every `claude` program, so a bun run
// stands in.
const world = () => [
	[100, 1, "S", T1, "/Applications/Claude.app/Contents/MacOS/claude --output-format stream-json"],
	[200, 100, "S", T1, "/bin/zsh -c node --test test/"],
	[201, 200, "S", T1, "node --test test/"],
	[202, 201, "S", T1, "node /repo/test/a.test.mjs"],
	[300, 100, "S", T3, "/bin/zsh -c bun plugin test ."],
	[301, 300, "S", T3, "bun plugin test ."],
	[302, 301, "S", T3, "bun plugin test --file a"],
	[303, 301, "S", T3, "bun plugin test --file b"],
	[400, 100, "S", T2, "node --test --coverage"],
	[401, 400, "S", T2, "/usr/bin/git -C /repo status"],
	[500, 100, "S", T2, "node --test smoke"],
	[501, 500, "S", T2, "claude -p summarise"],
	[600, 100, "S+", T3, "node --test watched"],
];

const READERS = { foreground: async () => new Set(), cwdOf: async () => new Map(), alive: () => true };
const run = (rule, rows, { heat = HOT, marks = {} } = {}) => pass(rule, table(rows), { ctx: { ...READERS, ...heat }, marks: { ...MARKS, ...marks } });
const stop = (rows, pids) => rows.map((r) => (pids.includes(r[0]) ? [r[0], r[1], "T", r[3], r[4]] : r));

test("pause-bulk-work: the newest pausable run goes whole, then the next newest; never git, a model run or a watched run", async () => {
	const first = await run(pause, world());
	assert.deepEqual(first.goes, [301, 302, 303], "the plugin test run started last");
	assert.ok(first.items.every((g) => g.act === "pause"));
	const second = await run(pause, stop(world(), first.goes));
	assert.deepEqual(second.goes, [201, 202], "then the next newest");
	assert.deepEqual((await run(pause, stop(world(), [201, 202, 301, 302, 303]))).goes, [], "a git run, a model run and a watched run are never paused");
	assert.deepEqual((await run(pause, stop(world(), [201, 202, 301, 302, 303]), { marks: { pauseForeground: true } })).goes, [600], "pauseForeground lets a watched run pause");
});

test("pause-bulk-work: nothing while cool, and with no bulk list", async () => {
	assert.equal((await run(pause, world(), { heat: COOL })).candidates, 0);
	assert.equal((await run(pause, world(), { marks: { bulk: "" } })).candidates, 0);
});

test("pause-bulk-work: a run under a lowerOnlyUnder ancestor is never paused", async () => {
	const r = await run(pause, world(), { marks: { lowerOnlyUnder: '["/bin/zsh -c bun plugin"]' } });
	assert.deepEqual(r.goes, [201, 202]);
});

test("pause-bulk-work: a run that starts a protected process between the read and the act is left running", async () => {
	const rows = [[320, 1, "S", T3, "node --test plugin"], [321, 320, "S", T3, "node /repo/x.test.mjs"]];
	const r = await run(pause, rows);
	assert.deepEqual(r.goes, [320, 321]);
	const later = table([...rows, [322, 320, "S", T3, "claude -p check"]]);
	for (const c of r.items) assert.equal((await recheck(pause, c, later)).keep, "its run holds a never-touch process");
	const git = table([...rows, [323, 320, "S", T3, "/usr/bin/git status"]]);
	assert.equal((await recheck(pause, r.items[0], git)).keep, "it started a process the rules protect");
	assert.equal((await recheck(pause, r.items[0], table(rows))).keep, undefined);
});

test("lower-bulk-work: lowers bulk work, git and watched runs too, never the session or a model run", async () => {
	const r = await run(lower, world());
	assert.deepEqual(r.goes, [201, 202, 301, 302, 303, 400, 401, 600]);
	assert.ok(r.items.every((g) => g.act === "lower"));
	assert.equal((await run(lower, world(), { heat: COOL })).candidates, 0);
	assert.equal((await run(lower, world(), { heat: { memHot: true } })).goes.length, 8, "memory heat alone lowers too");
});

test("resume-bulk-work: once cool, the oldest stopped run is resumed, one a pass, its stopped processes only", async () => {
	const rows = stop(world(), [201, 202, 301, 302, 303]);
	const r = await run(resume, rows, { heat: COOL });
	assert.deepEqual(r.goes, [201, 202], "the run started first");
	assert.ok(r.items.every((g) => g.act === "resume"));
	assert.deepEqual((await run(resume, stop(world(), [301, 302, 303]), { heat: COOL })).goes, [301, 302, 303]);
	assert.deepEqual((await run(resume, world(), { heat: COOL })).goes, [], "nothing stopped, nothing to resume");
});

test("resume-bulk-work: never while hot or on a missing reading", async () => {
	const rows = stop(world(), [201, 202]);
	for (const heat of [HOT, { memHot: true, cpuHot: false }, { cpuHot: false }, {}]) assert.equal((await run(resume, rows, { heat })).candidates, 0, JSON.stringify(heat));
});

test("resume-bulk-work: a pid reused before the act is never resumed, nor one running again", async () => {
	const rows = stop(world(), [301, 302, 303]);
	const r = await run(resume, rows, { heat: COOL });
	const c302 = r.items.find((c) => c.pid === 302);
	const reused = table(rows.map((x) => (x[0] === 302 ? [302, 301, "T", "Thu Nov 26 01:00:00 2026", "/usr/bin/unrelated"] : x)));
	assert.equal((await recheck(resume, c302, reused)).keep, "the process is gone");
	assert.equal((await recheck(resume, c302, table(world()))).keep, "it is running");
	assert.equal((await recheck(resume, c302, table(rows))).keep, undefined);
});

test("bulk work: the shared judge names agent sessions, apps, the Outcome Factory engine and the never-touch list", () => {
	const lists = listsOf({ neverTouch: '["(^|/)ollama "]' });
	const why = (command) => neverEndReason({ command }, lists);
	assert.equal(why("/opt/homebrew/bin/claude --resume abc"), "an agent session");
	assert.equal(why("/Users/bob/Library/Application Support/Claude/claude-code/a/claude.app/Contents/MacOS/claude --output-format stream-json"), "an agent session");
	assert.equal(why("/Applications/Claude.app/Contents/Helpers/disclaimer --pgroup -- x"), "an app");
	assert.equal(why("/Users/bob/Applications/Tool.app/Contents/MacOS/Tool"), "an app");
	assert.equal(why("/usr/local/bin/node /Users/bob/Library/Application Support/Outcome Factory/engine/0.47.8/src/job-process.mjs --db x"), "the Outcome Factory engine");
	assert.equal(why("/opt/homebrew/bin/ollama run small"), "never touched");
	for (const free of ["node --test test/", "/bin/zsh -c npm test", "/Users/bob/Library/Caches/ms-playwright/chromium/Chromium.app/Contents/MacOS/Chromium"]) assert.equal(why(free), null, free);
	assert.equal(neverEndAny([{ command: "node --test" }, { command: "/Applications/Xcode.app/Contents/MacOS/Xcode" }], lists), "an app");
	assert.equal(neverEndAny([{ command: "node --test" }], lists), null);
});

test("one-judge-decides: bulk work never takes the engine, its probe or a listener, and acts on nothing until the listeners are read", async () => {
	const rows = [
		[100, 1, "S", T1, "/Applications/Claude.app/Contents/MacOS/claude --output-format stream-json"],
		[200, 100, "S", T1, "node --test test/"],
		[201, 200, "S", T1, "node /repo/test/a.test.mjs"],
		[202, 200, "S", T1, "node /repo/test/b.test.mjs"],
	];
	const heat = { ...HOT, skipPids: [], listening: new Set() };
	assert.deepEqual((await run(lower, rows, { heat })).goes, [200, 201, 202]);
	assert.deepEqual((await run(lower, rows, { heat: { ...heat, skipPids: [201] } })).goes, [200, 202], "the engine's probe is skipped");
	assert.deepEqual((await run(lower, rows, { heat: { ...heat, listening: new Set([202]) } })).goes, [200, 201], "a listener is skipped");
	assert.deepEqual((await run(lower, rows, { heat: { ...heat, listening: null } })).goes, [], "listeners unread: nothing");
	assert.deepEqual((await run(pause, rows, { heat })).goes, [200, 201, 202]);
	assert.deepEqual((await run(pause, rows, { heat: { ...heat, listening: new Set([202]) } })).goes, [], "a run that holds a listener is never paused");
	assert.deepEqual((await run(pause, rows, { heat: { ...heat, skipPids: [200] } })).goes, [], "a run that holds the engine's own process is never paused");
	assert.deepEqual((await run(pause, rows, { heat: { ...heat, listening: null } })).goes, [], "listeners unread: nothing");
});
