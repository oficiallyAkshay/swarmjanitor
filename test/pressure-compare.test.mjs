import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { compare, countHot, levelName, loggedHot } from "../ops/pressure-compare.mjs";

const s = (sec, pressure, cpuPct = 10) => ({ t: sec * 1000, pressure, cpuPct });
const at = (sec) => new Date(sec * 1000).toISOString();

test("levels are named from the kernel numbers", () => {
	assert.deepEqual([1, 2, 4].map(levelName), ["normal", "warn", "critical"]);
});

test("memory warn is hot at once; CPU is hot after a minute over 80; a rejoin within a minute is not counted", () => {
	const mem = [s(0, "normal"), s(1, "warn"), s(2, "normal"), s(100, "critical"), s(101, "normal"), s(120, "warn")];
	assert.equal(countHot(mem), 2);
	const cpu = [];
	for (let i = 0; i <= 70; i++) cpu.push(s(i, "normal", 90));
	assert.equal(countHot(cpu), 1);
	assert.equal(countHot(cpu.slice(0, 30)), 0);
});

test("the log count uses the same rejoin rule and window", () => {
	const log = [{ at: at(1), verdict: "hot" }, { at: at(2), verdict: "cool" }, { at: at(30), verdict: "hot" }, { at: at(40), verdict: "cool" }, { at: at(200), verdict: "hot" }, { at: at(900), verdict: "hot" }]
		.map((l) => JSON.stringify(l))
		.join("\nnot json\n");
	assert.equal(loggedHot(log, 0, 300_000), 2);
});

test("compare reports both counts and whether they differ", () => {
	const samples = [s(0, "normal"), s(1, "warn"), s(2, "normal"), s(3600, "normal")];
	const log = JSON.stringify({ at: at(1), verdict: "hot" });
	assert.deepEqual(compare(samples, log), { hours: 1, samples: 4, sampledHot: 1, hotChanges: 1, differ: false });
	assert.equal(compare(samples, "").differ, true);
});
