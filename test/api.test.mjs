// The engine API (src/api.mjs, docs/api/openapi.json): the contract tests run against the Node engine's answers on a
// real socket, against the stand-in (src/api-standin.mjs) and against the whole engine in a process of its own; the
// same runContract would run against any other engine. A contract that loses or renames a field fails them.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { createApi } from "../src/api.mjs";
import { createStandin, examplesOf } from "../src/api-standin.mjs";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { reportFile } from "../src/report.mjs";
import { writeStatus } from "../src/status.mjs";
import { check, get, runContract, spec } from "./_lib/openapi.mjs";

// A collection on demand, so the test reads what the reader keeps and not the garbage it made.
setFlagsFromString("--expose-gc");
const collect = runInNewContext("gc");
const folder = () => mkdtempSync(join(tmpdir(), "api-"));
const live = () => ({ version: "1.2.3", commit: "abc", startedAt: "2026-12-24T08:00:00.000Z", verdict: "hot", reading: { freeBytes: 5e10, freePct: 12.5, pressure: "warn", cpuPct: 90 }, diskLow: true, self: { rssMb: 40, cpuPct: 0.5, hourPct: 0.2 } });

/** A settings folder with the files the engine keeps: a status, a report and a history. */
function planted() {
	const dir = folder();
	const row = (agent, session, kind, n) => ({ agent, session, kind, counts: { clearable: n, backstop: 1, never: 0, kept: 2 }, bytes: { clearable: n * 1000, backstop: 5, never: 0, kept: 0 }, sized: { clearable: n, backstop: 1, never: 0, kept: 0 }, clearable: Array.from({ length: Math.min(n, 20) }, (_, i) => `/p/${kind}/${i}`), backstop: ["/p/b"], never: [], kept: ["/p/k1", "/p/k2"] });
	writeStatus(dir, [row("desktop", "s-1", "session-scratch", 3), row("desktop", "s-2", "worktrees", 25), row(null, null, "temp", 1)]);
	const hour = new Date(Math.floor(Date.now() / 3_600_000) * 3_600_000 + 60_000).toISOString();
	writeFileSync(join(dir, "history.jsonl"), `${JSON.stringify({ at: hour, loop: "slow", rules: { worktrees: { candidates: 5, goes: 2 }, temp: { candidates: 3, goes: 0 } } })}\n`);
	writeFileSync(reportFile(dir), `${JSON.stringify({ dayFrom: Date.UTC(2026, 11, 24), acts: { worktrees: { count: 2, freedBytes: 1000, freedMb: 0 } }, alertedAt: null, memAlertedAt: null })}\n`);
	return dir;
}

test("api: two items of one group with different causes give different reasons, and an item with none falls back to the group text", () => {
	const dir = folder();
	const row = { agent: "desktop", session: "s-1", kind: "worktrees", counts: { clearable: 3, backstop: 0, never: 0, kept: 0 }, clearable: ["/p/a", "/p/b", "/p/c"], backstop: [], never: [], kept: [], reasons: ["its session is over", "nothing in it changed for the idle days"], why: { clearable: [0, 1, null] } };
	writeStatus(dir, [row]);
	const api = createApi({ dir, state: live });
	const items = api.answer("/v1/items", new URLSearchParams({ group: "clearable" })).body.items;
	assert.equal(items[0].reason, "its session is over");
	assert.equal(items[1].reason, "nothing in it changed for the idle days");
	assert.notEqual(items[0].reason, items[1].reason);
	assert.equal(items[2].reason, "the judge lets it go now");
});

test("api: the Node engine's answers keep the contract on a real socket, and the socket is for this user only", async () => {
	const dir = planted();
	const api = createApi({ dir, state: live });
	assert.equal(await api.listen(), true);
	try {
		assert.equal(statSync(api.file).mode & 0o777, 0o600);
		assert.deepEqual(await runContract({ socket: api.file }), []);
		const space = (await get(api.file, "/v1/space?by=kind")).body;
		assert.deepEqual(space.items.map((r) => r.key), ["session-scratch", "temp", "worktrees"]);
		assert.equal(space.items[2].counts.clearable, 25);
		// Space in bytes: the sizes the walk measured, with how many folders had one.
		assert.equal(space.items[2].bytes.clearable, 25000);
		assert.equal(space.items[2].sized.clearable, 25);
		// The three groups with the reason of each item, paged: the 20 listed of 25 leave 5 omitted.
		const first = (await get(api.file, "/v1/items?group=clearable&limit=10")).body;
		assert.equal(first.items.length, 10);
		assert.equal(first.next, "10");
		assert.equal(first.omitted, 5);
		assert.ok(first.items.every((i) => i.reason.length > 0));
		const second = (await get(api.file, `/v1/items?group=clearable&limit=10&after=${first.next}`)).body;
		assert.notDeepEqual(second.items[0], first.items[0]);
		assert.equal((await get(api.file, "/v1/items?group=never")).body.items.length, 0);
		assert.equal((await get(api.file, "/v1/items?group=bogus")).status, 400);
		const state = (await get(api.file, "/v1/state")).body;
		assert.equal(state.verdict, "hot");
		assert.equal(state.disk.low, true);
		assert.equal(state.engine.cpuPct, 0.5);
		const hours = (await get(api.file, "/v1/history?by=hour")).body;
		assert.deepEqual([hours.total, hours.items[0].candidates, hours.items[0].goes], [1, 8, 2]);
		const makers = (await get(api.file, "/v1/history?by=maker")).body.items;
		assert.deepEqual(makers.map((m) => [m.maker, m.goes]), [["temp", 0], ["worktrees", 2]]);
		assert.deepEqual((await get(api.file, "/v1/totals")).body.total, { count: 2, freedBytes: 1000, freedMb: 0 });
	} finally {
		await api.close();
	}
	assert.equal(existsSync(api.file), false);
});

test("api: a reader that asks for what changed since its last cursor gets nothing while the data is the same", async () => {
	const dir = planted();
	const api = createApi({ dir, state: live });
	try {
		const a = api.answer("/v1/space", new URLSearchParams());
		const same = api.answer("/v1/space", new URLSearchParams({ since: a.body.cursor }));
		assert.deepEqual(same.body, { apiVersion: a.body.apiVersion, cursor: a.body.cursor, changed: false });
		// A new walk writes the status: the cursor moves and the answer is whole again.
		writeStatus(dir, []);
		const moved = api.answer("/v1/space", new URLSearchParams({ since: a.body.cursor }));
		assert.equal(moved.body.changed, true);
		assert.notEqual(moved.body.cursor, a.body.cursor);
		assert.equal(moved.body.total, 0);
		// A cursor of another read never matches.
		assert.equal(api.answer("/v1/items", new URLSearchParams({ since: a.body.cursor })).body.changed, true);
	} finally {
		await api.close();
	}
});

test("api: a missing file answers empty, never an error, and a read starts no walk", () => {
	const api = createApi({ dir: folder(), state: () => ({}) });
	for (const path of ["/v1/state", "/v1/space", "/v1/items", "/v1/history", "/v1/totals", "/v1/plan", "/v1/counts"]) assert.equal(api.answer(path).status, 200, path);
	assert.equal(api.answer("/v1/nope").status, 404);
	assert.equal(api.answer("/v1/state").body.verdict, "cool");
});

test("api: the stand-in serves every example of the contract and passes the contract tests", async () => {
	const file = join(folder(), "s.sock");
	const standin = createStandin({ file });
	await standin.listen();
	try {
		const doc = spec();
		for (const [path, { ok }] of Object.entries(examplesOf(doc))) assert.deepEqual((await get(file, path)).body, ok, path);
		assert.deepEqual(await runContract({ socket: file }), []);
	} finally {
		await standin.close();
	}
});

test("api: an added field passes the contract tests; a removed or renamed field fails them", () => {
	const doc = spec();
	const ok = doc.paths["/v1/totals"].get.responses[200].content["application/json"];
	const answer = structuredClone(ok.example);
	assert.deepEqual(check(ok.schema, answer, doc), []);
	assert.deepEqual(check(ok.schema, { ...answer, extra: 1, total: { ...answer.total, more: true } }, doc), []);
	const { since, ...removed } = answer;
	assert.ok(check(ok.schema, removed, doc).length > 0);
	const { total, ...rest } = answer;
	assert.ok(check(ok.schema, { ...rest, totals: total }, doc).length > 0);
	// A nested field too.
	assert.ok(check(ok.schema, { ...answer, total: { count: 1, freedBytes: 2 } }, doc).length > 0);
	assert.ok(check(ok.schema, { ...answer, acts: [{ rule: "r" }] }, doc).length > 0);
});

test("api: the whole engine in a process of its own answers the contract on its socket", async () => {
	const dir = planted();
	const root = folder();
	mkdirSync(join(root, "x"));
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, new URL("./_lib/engine-child.mjs", import.meta.url).pathname, dir, root, ""], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "ignore", "ignore"] });
	const exited = new Promise((r) => child.on("exit", r));
	try {
		const socket = join(dir, "api.sock");
		for (let i = 0; i < 100 && !existsSync(socket); i++) await new Promise((r) => setTimeout(r, 100));
		assert.ok(existsSync(socket), "the engine opened its socket");
		assert.deepEqual(await runContract({ socket }), []);
		const state = (await get(socket, "/v1/state")).body;
		assert.equal(typeof state.engine.version, "string");
		assert.ok(["hot", "cool"].includes(state.verdict));
	} finally {
		child.kill("SIGTERM");
		await exited;
	}
	assert.equal(existsSync(join(dir, "api.sock")), false, "the socket goes with the engine");
});

test("api: a reader that asks every 5 seconds adds under 2 MB of memory and under 0.1 percent of a core", async () => {
	const dir = planted();
	const api = createApi({ dir, state: live });
	await api.listen();
	try {
		const reader = (rounds) => new Promise((resolve, reject) => execFile(process.execPath, [new URL("./_lib/api-reader.mjs", import.meta.url).pathname, api.file, String(rounds)], (e) => (e ? reject(e) : resolve())));
		await reader(20);
		collect();
		const heap = process.memoryUsage().heapUsed;
		const cpu = process.cpuUsage();
		const t0 = Date.now();
		// 240 rounds of five reads are 20 minutes of a reader that asks every 5 seconds: the CPU of this process, which
		// only answers (the reader is a process of its own), is what those 20 minutes cost, so the test asks for them at once.
		await reader(240);
		const used = process.cpuUsage(cpu);
		const cpuMs = (used.user + used.system) / 1000;
		collect();
		const grownMb = (process.memoryUsage().heapUsed - heap) / 1048576;
		const pct = (cpuMs / (240 * 5000)) * 100;
		assert.ok(grownMb < 2, `memory grew ${grownMb.toFixed(2)} MB`);
		assert.ok(pct < 0.1, `CPU ${pct.toFixed(4)} percent of a core (${cpuMs.toFixed(0)} ms in ${Date.now() - t0} ms for 20 minutes of reads)`);
	} finally {
		await api.close();
	}
});

/** A status with the owner counts the walk keeps: one session running, one stopped and waiting, one stopped and cleared. */
function plantedAgents() {
	const dir = folder();
	const row = (agent, session, kind, counts, alive = 0, bytes = 0) => ({ agent, session, kind, counts: { clearable: 0, backstop: 0, never: 0, kept: 0, ...counts }, alive, bytes: { clearable: bytes, backstop: 0, never: 0, kept: 0 }, sized: { clearable: bytes ? counts.clearable : 0, backstop: 0, never: 0, kept: 0 }, clearable: [], backstop: [], never: [], kept: [] });
	writeStatus(dir, [
		row("desktop", "runs", "session-scratch", { kept: 2 }, 2),
		row("desktop", "runs", "worktrees", { clearable: 1 }, 0, 700),
		row("headless", "stopped", "session-scratch", { clearable: 2 }, 0, 300),
		row("headless", "stopped-waiting", "temp-entries", { backstop: 1 }),
		row("headless", "done", "session-scratch", { kept: 1 }),
		row(null, null, "dev-caches", { clearable: 4 }, 0, 4000),
		row(null, null, "odd-rule", { clearable: 1 }),
	]);
	const at = (minutesAgo) => new Date(Date.now() - minutesAgo * 60_000).toISOString();
	const line = (minutesAgo, goes) => JSON.stringify({ at: at(minutesAgo), loop: "slow", rules: { worktrees: { candidates: 9, goes } } });
	// The history lines hold per-pass candidates: they must never be counted. The engine log holds the real acts.
	writeFileSync(join(dir, "history.jsonl"), [line(10, 3), line(30, 0), line(50, 2), line(60 * 5, 4), line(60 * 24 * 3, 1), line(60 * 24 * 30, 9)].join("\n") + "\n");
	const act = (minutesAgo, kind, target, done = true) => JSON.stringify({ at: at(minutesAgo), act: { act: kind, target, rule: "r", done } });
	writeFileSync(join(dir, "engine.log"), [act(10, "remove", "/a"), act(20, "end", "1 (x)"), act(25, "end", "1 (x)"), act(40, "pause", "2 (y)"), act(45, "remove", "/b", false), act(60 * 5, "remove", "/c"), act(60 * 24 * 3, "remove", "/d"), act(60 * 24 * 30, "remove", "/e")].join("\n") + "\n");
	return dir;
}

test("api-plan: what a run would do now is the count, the space and the plain kinds of what the last walk let go, with the time of that walk", async () => {
	const dir = plantedAgents();
	const api = createApi({ dir, state: live });
	const a = api.answer("/v1/plan").body;
	assert.equal(a.things, 8);
	assert.equal(a.bytes, 5000);
	assert.deepEqual(a.kinds.map((k) => [k.kind, k.things, k.bytes]), [["caches", 4, 4000], ["leftovers", 2, 300], ["other", 1, 0], ["worktrees", 1, 700]]);
	assert.ok(a.kinds.every((k) => k.label.length > 0));
	assert.equal(a.madeAt, JSON.parse(readFileSync(join(dir, "status.json"), "utf8")).at);
	// It answers from the file: asking again changes nothing, and no walk starts.
	assert.deepEqual(api.answer("/v1/plan", new URLSearchParams({ since: a.cursor })).body, { apiVersion: a.apiVersion, cursor: a.cursor, changed: false });
	// With no walk yet it says so, never an error.
	const none = createApi({ dir: folder(), state: live }).answer("/v1/plan");
	assert.deepEqual([none.status, none.body.things, none.body.madeAt, none.body.kinds], [200, 0, null, []]);
});

test("api-counts: agents that run, agents that stopped and are not cleared yet, and things cleared and times it stepped in by period", async () => {
	const dir = plantedAgents();
	const api = createApi({ dir, state: live });
	const a = api.answer("/v1/counts").body;
	// "runs" has a folder kept for its live owner; "stopped" and "stopped-waiting" have something left to go; "done" has nothing waiting.
	assert.deepEqual([a.agents.running, a.agents.stopped], [1, 2]);
	assert.deepEqual(a.periods, [
		{ period: "hour", cleared: 2, steppedIn: 3 },
		{ period: "day", cleared: 3, steppedIn: 4 },
		{ period: "week", cleared: 4, steppedIn: 5 },
	]);
	const none = createApi({ dir: folder(), state: live }).answer("/v1/counts").body;
	assert.deepEqual([none.agents.running, none.agents.stopped, none.periods.map((p) => p.cleared)], [0, 0, [0, 0, 0]]);
});

test("api-run: the action starts one pass and says so; a second start says a pass runs; a hot Mac says it waits; a read is refused", async () => {
	const answers = ["started", "running", "waits"];
	const asked = [];
	const api = createApi({ dir: folder(), state: live, run: () => (asked.push(1), answers.shift()) });
	assert.equal(await api.listen(), true);
	try {
		const start = await get(api.file, "/v1/run", "POST");
		assert.deepEqual([start.status, start.body.result, start.body.started, start.body.waits], [202, "started", true, false]);
		const again = await get(api.file, "/v1/run", "POST");
		assert.deepEqual([again.status, again.body.result, again.body.started], [409, "running", false]);
		assert.match(again.body.message, /nothing was started/);
		const hot = await get(api.file, "/v1/run", "POST");
		assert.deepEqual([hot.status, hot.body.result, hot.body.started, hot.body.waits], [202, "waits", false, true]);
		assert.match(hot.body.message, /too hot/);
		// A read of the action starts nothing; a write to a read is refused as before.
		assert.equal((await get(api.file, "/v1/run")).status, 405);
		assert.equal((await get(api.file, "/v1/plan", "POST")).status, 405);
		assert.equal(asked.length, 3);
		// Each answer keeps the contract's own schema.
		const doc = spec();
		for (const r of [start, again, hot]) assert.deepEqual(check(doc.components.schemas.Run, r.body, doc), []);
	} finally {
		await api.close();
	}
	// An engine with no way to start a pass says so.
	const bare = createApi({ dir: folder(), state: live });
	await bare.listen();
	try {
		const none = await get(bare.file, "/v1/run", "POST");
		assert.deepEqual([none.status, none.body.error.code], [501, "no-run"]);
	} finally {
		await bare.close();
	}
});

test("api-run-contract: the action has an example for each answer, and the stand-in starts when asked", async () => {
	const doc = spec();
	assert.ok(doc.paths["/v1/run"].post && !doc.paths["/v1/run"].get);
	const file = join(folder(), "s.sock");
	const standin = createStandin({ file });
	await standin.listen();
	try {
		const r = await get(file, "/v1/run", "POST");
		assert.deepEqual([r.status, r.body], [202, doc.paths["/v1/run"].post.responses[202].content["application/json"].example]);
		assert.equal((await get(file, "/v1/run")).status, 405);
		assert.deepEqual(await runContract({ socket: file }), []);
	} finally {
		await standin.close();
	}
});
