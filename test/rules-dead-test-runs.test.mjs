// Virama's dead test runs step, carried over as the dead-test-runs rule: a `node --test` run whose Claude Code
// session has ended goes, with its children, only while memory is hot, and only with the proof that the session
// owned it and ended. Every reason Virama kept a run keeps it here. Ending it (the stop, the wait, the force-end)
// is the engine's act and is tested there.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { test } from "node:test";
import { readProcesses } from "../src/proc.mjs";
import rule, { keepReason, testRuns } from "../src/rules/dead-test-runs.mjs";
import { listsOf, parseOwners, readOwners } from "../src/virama.mjs";
import { pass, recheck, table } from "./_lib/virama-world.mjs";

const T1 = "Wed Nov 25 21:00:00 2026";
const T2 = "Wed Nov 25 21:05:00 2026";
const T3 = "Wed Nov 25 21:10:00 2026";
const DEAD = { pid: 900, session: "dead-session" };
const LIVE = { pid: 100, session: "live-session" };
const SHELL = "/bin/zsh -c source /home/bob/.claude/shell-snapshots/s.sh && eval 'node --test test/'";
const FSE = "/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/FSEvents.framework/Versions/A/Support/fseventsd";
const MARKS = { bulk: '["(^|/)node\\\\S* \\\\S*/prepush\\\\.mjs"]', neverTouch: '["claude -p"]' };

// pid, parent, state, start, command, session marks in its environment
const world = () => [
	[100, 1, "S", T1, "/opt/claude --output-format x", null],
	// The session 900 ended; its shell was adopted by launchd, and the test run lives on under it.
	[200, 1, "Ss", T2, SHELL, DEAD],
	[201, 200, "S", T2, "node --test test/", DEAD],
	[202, 201, "S", T2, "node /repo/a.test.mjs", DEAD],
	[203, 201, "S", T2, "node /repo/b.test.mjs", null],
	// The same shape under a live session.
	[300, 100, "Ss", T2, SHELL, LIVE],
	[301, 300, "S", T2, "node --test test/", LIVE],
	[302, 301, "S", T2, "node /repo/c.test.mjs", LIVE],
];
const row = (pid, ppid, cmd, owner, start = T2) => [pid, ppid, "S", start, cmd, owner];
const live = row(100, 1, "/opt/claude --output-format x", null, T1);
const ownersOf = (rows) => new Map(rows.filter((r) => r[5]).map((r) => [r[0], r[5]]));

/** One pass of the rule over `rows`, memory hot unless said otherwise. */
function run(rows = world(), { marks = {}, jobs = new Set(), ctx = {}, on } = {}) {
	return pass(rule, table(rows), { marks: { ...MARKS, ...marks }, on, ctx: { memHot: true, launchdPids: () => jobs, owners: () => ownersOf(rows), ...ctx } });
}

/** Why each run of `rows` is kept, by reason, as Virama counted them. */
function kept(rows, { marks = {}, jobs = new Set() } = {}) {
	const procs = table(rows);
	const lists = listsOf({ ...rule.marks, ...MARKS, ...marks });
	const out = {};
	for (const r of testRuns(procs)) {
		const why = keepReason(r, { procs, lists, jobs, owners: ownersOf(rows) });
		if (why) out[why] = (out[why] ?? 0) + 1;
	}
	return out;
}

async function keptFor(why, rows, opts) {
	assert.deepEqual((await run(rows, opts)).goes, [], why);
	assert.deepEqual(kept(rows, opts), { [why]: 1 });
}

test("dead-test-runs: a test run whose session ended goes with its children, never the shell above them", async () => {
	const r = await run();
	assert.deepEqual(r.goes, [201, 202, 203]);
	assert.ok(r.items.every((g) => g.act === "end" && g.runPid === 201));
	assert.deepEqual(kept(world()), { "its session is live": 1 });
});

test("dead-test-runs: nothing goes while memory is cool, on a CPU heat alone, or with the rule off", async () => {
	assert.equal((await run(world(), { ctx: { memHot: false } })).candidates, 0);
	assert.equal((await run(world(), { ctx: { memHot: undefined, cpuHot: true } })).candidates, 0);
	assert.deepEqual((await run(world(), { on: false })).goes, []);
});

test("dead-test-runs: a chain process with no session id keeps the run", async () => {
	await keptFor("a session mark is missing", [row(200, 1, SHELL, { pid: 900, session: null }), row(201, 200, "node --test", DEAD)]);
	await keptFor("a session mark is missing", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", { pid: 900, session: null })]);
	await keptFor("a session mark is missing", [row(200, 1, SHELL, { pid: null, session: "dead-session" }), row(201, 200, "node --test", DEAD)]);
});

test("dead-test-runs: two session ids in one chain keep the run", async () => {
	await keptFor("two sessions in its chain", [row(200, 1, SHELL, { pid: 900, session: "other-session" }), row(201, 200, "node --test", DEAD)]);
});

test("dead-test-runs: a live session process keeps the run", async () => {
	await keptFor("its session is live", [live, row(200, 1, SHELL, LIVE), row(201, 200, "node --test", LIVE)]);
});

test("dead-test-runs: another live process that shows the session id keeps the run", async () => {
	await keptFor("its session is live", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(500, 1, "/usr/bin/some-tool", { pid: null, session: "dead-session" })]);
	await keptFor("its session is live", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(120, 1, "/opt/claude --resume dead-session", null, T3)]);
	// A leftover of the same ended session elsewhere is no proof that the session goes on.
	const r = await run([row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(400, 1, SHELL, DEAD), row(401, 400, "node --test", DEAD)]);
	assert.deepEqual(r.goes, [201, 401]);
});

test("dead-test-runs: a live session whose id cannot be read keeps the run", async () => {
	await keptFor("its session is live", [live, row(201, 1, "node --test", { pid: 100, session: null })]);
});

test("dead-test-runs: a never-touch match below the run keeps the run", async () => {
	await keptFor("never touched", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(202, 201, "ollama run small", DEAD)], { marks: { neverTouch: '["(^|/)ollama "]' } });
});

test("dead-test-runs: an app or the Outcome Factory engine in the run keeps it", async () => {
	await keptFor("an app", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(202, 201, "/Applications/Tool.app/Contents/MacOS/Tool", DEAD)]);
	await keptFor("the Outcome Factory engine", [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(202, 201, "node /x/Outcome Factory/engine/1.0.0/src/job-process.mjs", DEAD)]);
});

test("dead-test-runs: fseventsd is never a candidate, and a run holding it is kept", async () => {
	const rows = [...world(), row(14, 1, FSE, DEAD), row(204, 201, FSE, DEAD)];
	const r = await run(rows);
	assert.deepEqual(r.goes, [], "a run holding a system process is never touched");
	assert.deepEqual(kept(rows), { "its session is live": 1, "never touched": 1 });
});

test("dead-test-runs: never a process of a live session: under it, detached from it, resumed, or holding one", async () => {
	const cases = {
		"under a live session": [live, row(301, 100, "node --test", LIVE)],
		"detached from a live session: adopted by launchd, its session still runs": [live, row(300, 1, SHELL, LIVE), row(301, 300, "node --test", LIVE)],
		"adopted directly": [live, row(301, 1, "node --test", LIVE)],
		"started in the same second as its session": [row(100, 1, "/opt/claude", null, T2), row(301, 1, "node --test", LIVE)],
		"an ended inner session under a live outer one": [live, row(110, 100, "node --test", DEAD)],
		"the ended session was resumed, and its new process names the session": [row(120, 1, "/opt/claude --resume dead-session", null, T3), row(301, 1, "node --test", DEAD)],
		"the ended session was resumed, and a process of the new one names it": [row(130, 1, "/opt/claude", null, T3), row(131, 130, "sleep 5", { pid: 130, session: "dead-session" }, T3), row(301, 1, "node --test", DEAD)],
		"its children belong to a live session": [live, row(301, 1, "node --test", DEAD), row(302, 301, "node x.mjs", LIVE)],
		"a session runs inside it": [row(301, 1, "node --test", DEAD), row(302, 301, "/opt/codex exec go", null)],
		"its tree calls a model": [row(301, 1, "node --test", DEAD), row(302, 301, "claude -p go", DEAD)],
	};
	for (const [name, rows] of Object.entries(cases)) assert.deepEqual((await run(rows)).goes, [], name);
});

test("dead-test-runs: a run with no proof that a session owned it and ended is left alone", async () => {
	const cases = {
		"a person's own run": [row(301, 1, "node --test", null)],
		"a run in tmux": [row(10, 1, "tmux new", DEAD), row(11, 10, "-zsh", DEAD), row(301, 11, "node --test", DEAD)],
		"a service a dead session once started": [row(10, 1, "node /srv/daemon.mjs", DEAD), row(301, 10, "node --test", DEAD)],
		"a shell above with no owner": [row(10, 1, SHELL, null), row(301, 10, "node --test", DEAD)],
		"a parent missing from the table": [row(301, 777, "node --test", DEAD)],
		"not a test run": [row(301, 1, "node server.mjs --test", DEAD), row(302, 1, "grep node --test", DEAD)],
	};
	for (const [name, rows] of Object.entries(cases)) assert.deepEqual((await run(rows)).goes, [], name);
	assert.deepEqual((await run([row(301, 1, "node --test", DEAD)], { jobs: new Set([301]) })).goes, [], "a launchd job");
	for (const ctx of [{ launchdPids: () => null }, { owners: () => null }]) assert.equal((await run(world(), { ctx })).candidates, 0, "an unreadable state ends nothing");
	assert.equal((await run([live])).candidates, 0);
});

test("dead-test-runs: a run under a leftover bulk command counts, and a reused owner pid does not keep it", async () => {
	const r = await run([
		[900, 1, "S", T3, "/usr/bin/unrelated", null], // the dead session's number, taken by a later process
		[10, 1, "Ss", T2, SHELL, DEAD],
		[11, 10, "S", T2, "node tools/prepush.mjs", DEAD],
		[12, 11, "S", T2, "node tools/test-pool.mjs", DEAD],
		[13, 12, "S", T2, "/opt/node/bin/node --test --test-force-exit a.test.mjs", DEAD],
	]);
	assert.deepEqual(r.goes, [13]);
});

test("dead-test-runs: the proof is read again just before the act: a session back by then keeps its run", async () => {
	const r = await run();
	const resumed = table([...world(), row(120, 1, "/opt/claude --resume dead-session", null, T3)]);
	for (const c of r.items) assert.equal((await recheck(rule, c, resumed)).keep, "its session is live");
	// A pid reused between the check and the act is never acted on.
	const reused = table(world().map((x) => (x[0] === 202 ? [202, 201, "S", T3, "/usr/bin/unrelated"] : x)));
	assert.equal((await recheck(rule, r.items.find((c) => c.pid === 202), reused)).keep, "the process is gone");
	assert.equal((await recheck(rule, r.items[0], table(world()))).keep, undefined);
});

test("dead-test-runs: the session marks are read from the environment only, never from the command line", () => {
	const procs = table([10, 11, 12, 13, 14, 15, 16].map((pid) => [pid, 1, "S", T1, pid === 11 ? "node --test CLAUDE_PID=5" : "node --test"]));
	const out = parseOwners(
		[
			`   10 ${T1}     node --test PATH=/bin CLAUDE_CODE_SESSION_ID=abc-1 CLAUDE_PID=42 X=1`,
			`11 ${T1} node --test CLAUDE_PID=5 PATH=/bin`, // in the command line, not the environment
			`12 ${T1} node --test NOTE=see CLAUDE_PID=7 CLAUDE_PID=42`, // two answers: unknown
			`13 ${T3} node --test CLAUDE_PID=42`, // another process by now
			`14 ${T1} node other CLAUDE_PID=42`, // another command by now
			`15 ${T1} node --test CLAUDE_CODE_SESSION_ID=xyz-2`, // only the session id
			`16 ${T1} node --test CLAUDE_PID=5 PATH=/bin`, // only the process number
		].join("\n"),
		procs,
	);
	assert.deepEqual([...out], [
		[10, { pid: 42, session: "abc-1" }],
		[15, { pid: null, session: "xyz-2" }],
		[16, { pid: 5, session: null }],
	]);
});

test("dead-test-runs: the real environment read finds this test's own child and its marks", async () => {
	const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 20000)"], { env: { PATH: "/usr/bin:/bin", CLAUDE_PID: "424242", CLAUDE_CODE_SESSION_ID: "swarmjanitor-own-test" }, stdio: "ignore" });
	try {
		await new Promise((r) => setTimeout(r, 300));
		const owners = await readOwners(await readProcesses());
		if (process.platform === "darwin") assert.deepEqual(owners.get(child.pid), { pid: 424242, session: "swarmjanitor-own-test" });
		else assert.ok(owners === null || owners instanceof Map);
	} finally {
		child.kill("SIGKILL");
	}
	assert.equal(await readOwners([], null, () => { throw new Error("no ps"); }), null, "an unreadable environment is null, so nothing is ended");
});

test("dead-test-runs: only the processes of the runs are read first; launchd and every environment wait for a run still open", async () => {
	const calls = { owners: [], jobs: 0 };
	const ctx = (rows) => ({
		owners: (_procs, pids) => (calls.owners.push(pids ?? "all"), ownersOf(rows)),
		launchdPids: () => (calls.jobs++, new Set()),
	});
	// A live session owns the run: pass one keeps it, so no other environment and no launchd list is read.
	const liveRows = [live, row(300, 100, SHELL, LIVE), row(301, 300, "node --test", LIVE), row(950, 1, "/usr/bin/other", null)];
	assert.deepEqual((await run(liveRows, { ctx: ctx(liveRows) })).goes, []);
	assert.equal(calls.owners.length, 1);
	assert.deepEqual([...calls.owners[0]].sort(), [100, 300, 301], "only the run and what is above it, not pid 950");
	assert.equal(calls.jobs, 0);
	// An ended session's run is still open after pass one: then everything is read, and it goes.
	calls.owners = [];
	const deadRows = [row(200, 1, SHELL, DEAD), row(201, 200, "node --test", DEAD), row(950, 1, "/usr/bin/other", null)];
	assert.deepEqual((await run(deadRows, { ctx: ctx(deadRows) })).goes, [201]);
	assert.equal(calls.owners.length, 2);
	assert.equal(calls.owners[1], "all");
	assert.equal(calls.jobs, 1);
});

test("dead-test-runs: the environment read names only the chosen pids", async () => {
	const seen = [];
	const run = async (file, args) => (seen.push(args), "");
	assert.deepEqual(await readOwners([], [7, 9], run), new Map());
	assert.deepEqual(seen[0].slice(0, 3), ["-Eww", "-p", "7,9"]);
	assert.deepEqual(await readOwners([], [], run), new Map());
	assert.equal(seen.length, 1, "no pid, no program");
});
