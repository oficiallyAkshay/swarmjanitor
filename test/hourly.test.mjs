// The hourly jobs are spread across the hour and each logs its own CPU: no two share a minute, and a job held to its
// phase still waits its own hour.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { CANARY_EVERY_MS, createCanary } from "../src/canary.mjs";
import { heldRoots } from "../src/daemon.mjs";
import { GUARD_MARKS, createGuards } from "../src/guards.mjs";
import { HOUR_MS, HOUR_PHASES, inPhase, jobMeter } from "../src/hourly.mjs";

const MIN = 60_000;
const TOP = 1_800_000_000_000 - (1_800_000_000_000 % HOUR_MS);

test("hourly-spread: the hour line and each phased job fall in a different minute of the hour", () => {
	const minutes = [0, ...Object.values(HOUR_PHASES)].map((p) => p / MIN);
	assert.equal(new Set(minutes).size, minutes.length);
	assert.ok(Object.values(HOUR_PHASES).every((p) => p > 0 && p < HOUR_MS));
	const gaps = minutes.map((m, i) => (minutes[(i + 1) % minutes.length] - m + 60) % 60);
	assert.ok(Math.min(...gaps) >= 5, `jobs at least 5 minutes apart: ${gaps}`);
});

test("hourly-phase: a job is held until its minute of the hour, and a phase of none holds nothing", () => {
	assert.equal(inPhase(TOP, 0), true);
	assert.equal(inPhase(TOP, undefined), true);
	assert.equal(inPhase(TOP + 3 * MIN, 15 * MIN), false);
	assert.equal(inPhase(TOP + 15 * MIN, 15 * MIN), true);
	assert.equal(inPhase(TOP + 59 * MIN, 15 * MIN), true);
});

test("hourly-canary: an hour after its last plant the canary still waits for its phase, then plants", () => {
	const dir = mkdtempSync(join(tmpdir(), "hourly-"));
	let t = TOP + 2 * MIN;
	const canary = createCanary({ dir, now: () => t, lastAt: TOP - 58 * MIN, phaseMs: HOUR_PHASES.canary });
	assert.equal(canary.tick(), false, "an hour is over but the phase is not reached");
	t = TOP + 14 * MIN;
	assert.equal(canary.tick(), false);
	t = TOP + 15 * MIN;
	assert.equal(canary.tick(), true);
	canary.stop();
	// With no plant on record the first plant is at once, whatever the minute.
	t = TOP + 2 * MIN;
	const first = createCanary({ dir, now: () => t, phaseMs: HOUR_PHASES.canary });
	assert.equal(first.tick(), true);
	first.stop();
	assert.ok(CANARY_EVERY_MS === HOUR_MS);
});

test("hourly-spotlight: the first check is not held, the next waits an hour and its phase", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hourly-"));
	let t = TOP + 2 * MIN;
	let checks = 0;
	const deps = { sys: { run: async () => ({ code: 1, stdout: "" }) }, top: async () => null, later: () => {}, log: () => {} };
	const g = createGuards({ dir, home: "/nowhere", ...deps, spotlight: async () => checks++, now: () => t, phaseMs: HOUR_PHASES.spotlight });
	const step = async (to) => {
		t = to;
		g.tick();
		await g.settled();
	};
	await step(TOP + 3 * MIN);
	assert.equal(checks, 1, "the first check comes a minute after the start");
	const every = GUARD_MARKS.spotlightEveryMs;
	await step(TOP + HOUR_MS + 35 * MIN);
	assert.equal(checks, 1, "an hour later is too soon: the search repeats on its own longer period");
	await step(TOP + every + 5 * MIN);
	assert.equal(checks, 1, "a period later but before its phase");
	await step(TOP + every + 35 * MIN);
	assert.equal(checks, 2);
	await step(TOP + every + 36 * MIN);
	assert.equal(checks, 2, "not again within the period");
});

test("hourly-roots: roots an hour old are found again only from their phase", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hourly-"));
	const cache = openCache(dir);
	let t = TOP;
	let finds = 0;
	const roots = heldRoots(async () => (finds++, ["/r"]), cache, { now: () => t, phaseMs: HOUR_PHASES.roots });
	await roots();
	assert.equal(finds, 1);
	t = TOP + HOUR_MS + 5 * MIN;
	assert.deepEqual(await roots(), ["/r"]);
	assert.equal(finds, 1, "old but before the phase");
	t = TOP + HOUR_MS + 50 * MIN;
	await roots();
	await new Promise((r) => setImmediate(r));
	assert.equal(finds, 2);
});

test("hourly-measured: each job logs its CPU time and wall time as one hourJob line, also when it throws", async () => {
	const lines = [];
	let cpu = 0;
	let wall = 0;
	const job = jobMeter({ log: (o) => lines.push(o), cpu: () => ({ user: cpu, system: cpu / 2 }), now: () => wall });
	assert.equal(await job("canary", async () => ((cpu += 2000), (wall += 40), "ok")), "ok");
	await assert.rejects(job("spotlight", async () => ((wall += 5), Promise.reject(new Error("x")))), /x/);
	assert.deepEqual(lines, [
		{ hourJob: "canary", cpuMs: 3, ms: 40 },
		{ hourJob: "spotlight", cpuMs: 0, ms: 5 },
	]);
});

test("claim-hour: each hour gives the claimed space beside the real change in free disk, then starts again", async () => {
	const { claimMeter } = await import("../src/claims.mjs");
	const free = [1000, 1010, 1010];
	const m = claimMeter({ freeBytes: () => free.shift() });
	m.claim({ act: "remove", done: true, freedBytes: 500 });
	m.claim({ act: "remove", done: false, refused: "x" });
	m.claim({ act: "end", done: true, freedMb: 9 });
	assert.deepEqual(m.line(), { claimedBytes: 500, freeChangeBytes: 10 });
	assert.deepEqual(m.line(), { claimedBytes: 0, freeChangeBytes: 0 });
});
