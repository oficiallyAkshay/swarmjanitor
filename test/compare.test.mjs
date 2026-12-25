// The hourly compare line holds its form, counts the programs each engine starts, and is the same when computed again.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { compareMeter, computeHour, countStarts, nodeSample } from "../src/compare.mjs";

const at = "2026-12-25T10:00:00.000Z";
const s = (own, prog) => ({ own: { mb: own[0], cpuMs: own[1] }, programs: { mb: prog[0], cpuMs: prog[1], started: prog[2] } });
const node = [s([70, 1000], [0, 0, 0]), s([76.4, 1010], [12.5, 400, 3]), s([71, 1030], [0, 400, 3])];
const rust = [s([1.2, 5], [0, 0, 0]), s([1.25, 6.5], [0, 0, 0])];

test("compare-form: the line has the keys the proofs read, memory is the highest of the hour", () => {
	const { compare } = computeHour({ at, node, rust, differs: 2, rustActs: 7, floorMb: 1.2 });
	assert.deepEqual(Object.keys(compare), ["at", "compare"]);
	assert.deepEqual(Object.keys(compare.compare), ["differs", "rustActs", "node", "rust"]);
	assert.deepEqual(compare.compare.node, { memMb: 88.9, cpuMs: 430 });
	assert.deepEqual(compare.compare.rust, { memMb: 1.25, cpuMs: 1.5 });
	assert.equal(compare.compare.differs, 2);
	assert.equal(compare.compare.rustActs, 7);
	assert.match(JSON.stringify(compare), /^\{"at":"[^"]+","compare":\{"differs":\d+,"rustActs":\d+,"node":\{"memMb":[\d.]+,"cpuMs":[\d.]+\},"rust":\{"memMb":[\d.]+,"cpuMs":[\d.]+\}\}\}$/);
});

test("compare-programs: the programs an engine starts count in its total and are given apart", () => {
	const { parts, compare } = computeHour({ at, node, rust, floorMb: 1.2 });
	const p = parts.compareParts;
	assert.deepEqual(p.node.programs, { memMb: 12.5, cpuMs: 400, started: 3 });
	assert.deepEqual(p.node.own, { memMb: 76.4, cpuMs: 30, started: 0 });
	assert.equal(p.floorMb, 1.2);
	assert.equal(compare.compare.node.cpuMs, p.node.own.cpuMs + p.node.programs.cpuMs);
});

test("compare-again: an hour recorded and computed again, also from its JSON, gives the same numbers", () => {
	const a = computeHour({ at, node, rust, differs: 1, rustActs: 2, floorMb: 1.2 });
	const b = computeHour(JSON.parse(JSON.stringify({ at, node, rust, differs: 1, rustActs: 2, floorMb: 1.2 })));
	assert.deepEqual(a, b);
	const m = compareMeter({ now: () => at });
	for (const x of node) m.sample("node", x);
	for (const x of rust) m.sample("rust", x);
	assert.deepEqual(m.line({ differs: 1, rustActs: 2, floorMb: 1.2 }), a);
	assert.equal(m.line().compare.compare.node.memMb, null, "the next hour starts empty");
});

test("compare-footprint: the Node engine is read as physical footprint, its probe counted with it, its programs apart", () => {
	const fp = { engineMb: 70, probeMb: 2.5, programsMb: 12.25 };
	assert.deepEqual(nodeSample({ footprint: fp, rssMb: 99, ownCpuMs: 1000, totalCpuMs: 1400, started: 3 }), s([72.5, 1000], [12.25, 400, 3]));
	// No footprint (no probe): the resident size stands in and no program memory is claimed.
	assert.deepEqual(nodeSample({ footprint: null, rssMb: 99, ownCpuMs: 1000, totalCpuMs: null, started: 0 }), s([99, 1000], [0, 0, 0]));
});

test("compare-starts: every program the process starts is counted until stopped", async () => {
	const { execFile } = await import("node:child_process");
	const c = countStarts();
	await new Promise((done) => execFile(process.execPath, ["-e", ""], done));
	await new Promise((done) => execFile(process.execPath, ["-e", ""], done));
	assert.equal(c.started(), 2);
	c.stop();
	await new Promise((done) => execFile(process.execPath, ["-e", ""], done));
	assert.equal(c.started(), 2);
});
