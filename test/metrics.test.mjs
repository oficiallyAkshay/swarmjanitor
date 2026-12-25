// Logs and anonymous metrics: the engine logs each loop run, verdict change and error with its class; the metrics
// count those lines and send only allowlisted fields, never a path, name or message.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { createEngine } from "../src/engine.mjs";
import { COMMON, EVENTS, KEY, clean, createMetrics, errorClass, metricsOn, setMetrics } from "../src/metrics.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const DOC = readFileSync(new URL("../docs/telemetry.md", import.meta.url), "utf8");
const PRIVATE = "/Users/alice/code/secret-repo";

/** Every event sent, from a metrics object on a fake clock and a fake network. */
function rig() {
	let t = 0;
	const posts = [];
	const fetchImpl = async (url, init) => {
		posts.push({ url, body: JSON.parse(init.body) });
		return { ok: true };
	};
	const dir = mkdtempSync(join(tmpdir(), "metrics-"));
	const m = createMetrics({ dir, on: true, version: "0.0.0", fetchImpl, now: () => t });
	return { m, posts, dir, advance: (ms) => (t += ms), events: () => posts.flatMap((p) => p.body.batch) };
}

/** Each event: only fields the allowlist names, each passing its check, and the common ones. */
function assertAllowed(e) {
	const allowed = EVENTS[e.event];
	assert.ok(allowed, `unknown event ${e.event}`);
	for (const [k, v] of Object.entries(e.properties)) {
		if (Object.hasOwn(COMMON, k)) assert.equal(v, COMMON[k]);
		else assert.ok(Object.hasOwn(allowed, k) && allowed[k](v), `${e.event}.${k} = ${JSON.stringify(v)} is not allowed`);
	}
	assert.deepEqual(Object.keys(e).sort(), ["distinct_id", "event", "properties", "timestamp"]);
}

test("error-class: a code, else a standard name, else Error; an unknown place is engine; never the message", () => {
	assert.equal(errorClass("slow-loop", Object.assign(new Error(`open ${PRIVATE}`), { code: "ENOENT" })), "slow-loop:ENOENT");
	assert.equal(errorClass("fast-loop", new TypeError("x is undefined")), "fast-loop:TypeError");
	assert.equal(errorClass("verdict", Object.assign(new Error("y"), { code: "ERR_INVALID_ARG_TYPE" })), "verdict:ERR_INVALID_ARG_TYPE");
	assert.equal(errorClass("guard-spotlight", "a string"), "guard-spotlight:Error");
	assert.equal(errorClass("guard-fseventsd", Object.assign(new Error("z"), { name: PRIVATE, code: PRIVATE })), "guard-fseventsd:Error");
	assert.equal(errorClass(PRIVATE, new Error("w")), "engine:Error");
});

test("engine-logs: each loop run ends in one line with its reason and time; a verdict change and an error carry their reading and class", async () => {
	let t = 0;
	const lines = [];
	let reading = { pressure: "normal", cpuPct: 10, freePct: 50 };
	const engine = createEngine({
		now: () => t,
		sample: () => reading,
		processes: async () => [],
		onFast: async () => ({ processes: 3 }),
		onSlow: async () => {
			throw Object.assign(new Error(`cannot read ${PRIVATE}`), { code: "EACCES" });
		},
		log: (o) => lines.push(o),
	});
	engine.tick();
	await engine.settled();
	reading = { pressure: "critical", cpuPct: 10, freePct: 5 };
	t += 1000;
	engine.tick();
	await engine.settled();
	assert.deepEqual(lines.find((l) => l.loop === "fast" && l.reason === "every-30s"), { loop: "fast", reason: "every-30s", processes: 3, ms: 0 });
	assert.deepEqual(lines.filter((l) => l.verdict), [
		{ verdict: "cool", was: null, memory: "normal", cpuPct: 10 },
		{ verdict: "hot", was: "cool", memory: "critical", cpuPct: 10 },
	]);
	const err = lines.find((l) => l.loop === "slow");
	assert.equal(err.reason, "disk-low");
	assert.equal(err.class, "slow-loop:EACCES");
});

test("allowlist: every event sent holds only listed fields, whatever the log lines carry", async () => {
	const { m, posts, advance, events } = rig();
	const lines = [
		{ start: 4242, probe: 99 },
		{ loop: "fast", reason: "memory", processes: 12, ms: 40, command: PRIVATE },
		{ loop: "slow", reason: "disk-low", candidates: 9, cached: 2, checked: 7, goes: 3, ms: 2500, path: PRIVATE },
		{ loop: "slow", reason: "every-15min", paused: "fseventsd", mb: 300, ms: 1 },
		{ verdict: "hot", was: "cool", memory: "warn", cpuPct: 91 },
		{ verdict: "cool", was: "hot", memory: "normal", cpuPct: 20 },
		{ action: "fseventsd-restart", result: "restarted", beforeMb: 250, afterMb: 20 },
		{ action: "fseventsd-restart", result: "failed: 1", beforeMb: 250 },
		{ guard: "spotlight", folders: 4, added: [PRIVATE, `${PRIVATE}2`], result: "added" },
		{ self: { rssMb: 60, heapMb: 9, cpuPct: 1, peakMb: 71 } },
		{ loop: "slow", reason: "session-end", ms: 3, error: `cannot read ${PRIVATE}`, class: "slow-loop:EACCES" },
		{ loop: "slow", reason: "session-end", ms: 3, error: "again", class: "slow-loop:EACCES" },
		{ guard: "spotlight", error: PRIVATE, class: PRIVATE },
	];
	for (const l of lines) m.see(l);
	advance(60_000);
	m.tick();
	await m.sent();
	advance(60 * 60_000);
	m.tick();
	await m.sent();
	const sent = events();
	assert.deepEqual(sent.map((e) => e.event), ["engine_started", "$exception", "usage_hourly"]);
	for (const e of sent) assertAllowed(e);
	assert.ok(!JSON.stringify(posts).includes("alice"), "a private path left the machine");
	const usage = sent.at(-1).properties;
	assert.deepEqual(
		{ ...usage, ...COMMON },
		{
			...COMMON,
			version: "0.0.0",
			minutes: 61,
			fast_runs: 1,
			fast_ms_max: 40,
			slow_runs: 4,
			slow_ms_max: 2500,
			slow_ms_total: 2507,
			slow_paused: 1,
			acts_known: 0,
			acts_unknown: 0,
			candidates: 9,
			checked: 7,
			goes: 3,
			hot_changes: 1,
			cool_changes: 1,
			fseventsd_restarts: 1,
			fseventsd_restart_fails: 1,
			spotlight_checks: 1,
			spotlight_adds: 2,
			spotlight_add_fails: 0,
			errors: 3,
			rss_mb_peak: 71,
		},
	);
	const ex = sent[1].properties;
	assert.equal(ex.$exception_fingerprint, "slow-loop:EACCES");
	assert.deepEqual(ex.$exception_list, [{ type: "slow-loop:EACCES", value: "slow-loop:EACCES", mechanism: { handled: true, synthetic: true } }]);
	assert.equal(posts[0].url, "https://us.i.posthog.com/batch/");
	assert.equal(posts[0].body.api_key, KEY);
	assert.match(sent[0].distinct_id, /^[0-9a-f-]{36}$/);
	assert.ok(sent.every((e) => e.distinct_id === sent[0].distinct_id));
});

test("allowlist: clean drops unknown events, unlisted fields and bad values", () => {
	assert.equal(clean("path_seen", { path: PRIVATE }), null);
	assert.deepEqual(clean("engine_started", { version: PRIVATE, probe: "yes", extra: 1 }), {});
	assert.deepEqual(clean("$exception", { error_class: "slow-loop:EACCES jane", place: "home", $exception_list: [{ type: PRIVATE, value: PRIVATE }] }), {});
	assert.deepEqual(clean("usage_hourly", { goes: -1, errors: 1.5, minutes: 60 }), { minutes: 60 });
});

test("rate: one error class goes once a hour, however often it repeats", async () => {
	const { m, advance, events } = rig();
	for (let i = 0; i < 100; i++) m.see({ error: "x", class: "probe:Exited" });
	advance(60_000);
	m.tick();
	await m.sent();
	assert.equal(events().filter((e) => e.event === "$exception").length, 1);
	advance(60 * 60_000);
	m.see({ error: "x", class: "probe:Exited" });
	m.tick();
	await m.sent();
	assert.equal(events().filter((e) => e.event === "$exception").length, 2);
});

test("off: nothing is counted or sent, and the network is never called", async () => {
	const dir = mkdtempSync(join(tmpdir(), "off-"));
	assert.equal(metricsOn(dir), false);
	let called = 0;
	const m = createMetrics({ dir, version: "0.0.0", fetchImpl: async () => called++, now: () => 1e12 });
	m.see({ error: "x", class: "probe:Exited" });
	m.tick();
	await m.flush();
	assert.equal(called, 0);
	setMetrics(dir, true);
	assert.equal(metricsOn(dir), true);
	assert.equal(metricsOn(dir, { SWARMJANITOR_METRICS: "off" }), false);
});

test("a send that fails is dropped and never throws", async () => {
	const dir = mkdtempSync(join(tmpdir(), "fail-"));
	const m = createMetrics({ dir, on: true, version: "0.0.0", fetchImpl: async () => Promise.reject(new Error("offline")), now: () => 0 });
	m.see({ start: 1, probe: null });
	await m.flush();
});

test("send-by-curl: a send with no stand-in goes out by a curl run, and the engine's own fetch never runs", async (t) => {
	const seen = [];
	const server = createServer((req, res) => {
		let body = "";
		req.on("data", (d) => (body += d));
		req.on("end", () => {
			seen.push({ method: req.method, url: req.url, body: JSON.parse(body) });
			res.end("{}");
		});
	});
	await new Promise((r) => server.listen(0, "127.0.0.1", r));
	t.after(() => server.close());
	// The engine's own fetch loads the HTTP client and TLS into the engine, which then holds tens of MB for good.
	const fetched = t.mock.method(globalThis, "fetch", async () => ({ ok: true }));
	const m = createMetrics({ dir: mkdtempSync(join(tmpdir(), "curl-")), on: true, version: "0.0.0", endpoint: `http://127.0.0.1:${server.address().port}/batch/` });
	m.see({ start: 1, probe: null });
	await m.flush();
	assert.equal(fetched.mock.callCount(), 0, "the engine's own fetch ran");
	assert.deepEqual(seen.map((r) => [r.method, r.url, r.body.api_key, r.body.batch.map((e) => e.event)]), [["POST", "/batch/", KEY, ["engine_started", "usage_hourly"]]]);
});

test("docs: docs/telemetry.md lists every event and field of EVENTS, and no other", () => {
	for (const [event, fields] of Object.entries(EVENTS)) {
		const at = DOC.indexOf(`#### \`${event}\``);
		assert.ok(at >= 0, `docs miss ${event}`);
		const next = DOC.indexOf("\n### ", at + 1);
		const nextEvent = DOC.indexOf("\n#### ", at + 1);
		const ends = [next, nextEvent].filter((i) => i > 0);
		const part = DOC.slice(at, ends.length ? Math.min(...ends) : undefined);
		const listed = [...part.matchAll(/^\| `([^`]+)` \|/gm)].map((x) => x[1]);
		assert.deepEqual(listed.sort(), Object.keys(fields).sort(), event);
	}
	const common = DOC.slice(DOC.indexOf("#### Properties on every event"), DOC.indexOf("#### `engine_started`"));
	assert.deepEqual([...common.matchAll(/^\| `([^`]+)` \|/gm)].map((x) => x[1]).sort(), Object.keys(COMMON).sort());
});

test("cli-metrics: on, off and status, and off deletes the install id", () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	const env = { ...process.env, HOME: home };
	const run = (...a) => spawnSync(process.execPath, [BIN, "metrics", ...a], { encoding: "utf8", env });
	assert.match(run().stdout, /^Metrics are off/);
	assert.match(run("on").stdout, /^Metrics are on/);
	assert.equal(readFileSync(join(home, ".swarmjanitor", "metrics"), "utf8"), "on\n");
	assert.match(run("off").stdout, /^Metrics are off/);
	assert.equal(existsSync(join(home, ".swarmjanitor", "metrics-id")), false);
	assert.equal(run("maybe").status, 64);
});
