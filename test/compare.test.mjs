// The hourly compare line holds its form, counts the programs each engine starts, and is the same when computed again.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { compareMeter, computeHour, countStarts, nodeSample, readRustReport, rustSample } from "../src/compare.mjs";

const at = "2026-12-25T10:00:00.000Z";
const s = (own, prog) => ({ own: { mb: own[0], cpuMs: own[1] }, programs: { mb: prog[0], cpuMs: prog[1], started: prog[2] } });
const node = [s([70, 1000], [0, 0, 0]), s([76.4, 1010], [12.5, 400, 3]), s([71, 1030], [0, 400, 3])];
const rust = [s([1.2, 5], [0, 0, 0]), s([1.25, 6.5], [0, 0, 0])];

test("compare-form: the line has the keys the proofs read, memory is the highest of the hour", () => {
	const { compare } = computeHour({ at, node, rust, differs: 2, rustActs: 7, floorMb: 1.2 });
	assert.deepEqual(Object.keys(compare), ["at", "compare"]);
	assert.deepEqual(Object.keys(compare.compare), ["differs", "rustActs", "node", "rust", "diffs"]);
	assert.deepEqual(compare.compare.node, { memMb: 88.9, cpuMs: 430 });
	assert.deepEqual(compare.compare.rust, { memMb: 1.25, cpuMs: 1.5 });
	assert.equal(compare.compare.differs, 2);
	assert.equal(compare.compare.rustActs, 7);
	assert.match(JSON.stringify(compare), /^\{"at":"[^"]+","compare":\{"differs":\d+,"rustActs":\d+,"node":\{"memMb":[\d.]+,"cpuMs":[\d.]+\},"rust":\{"memMb":[\d.]+,"cpuMs":[\d.]+\},"diffs":\[\]\}\}$/);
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

test("compare-rust-feed: the preview's report file feeds the samples, and its acts and differs count per hour", async () => {
	const { readRustReport, rustSample } = await import("../src/compare.mjs");
	const { mkdtempSync, writeFileSync } = await import("node:fs");
	const { join } = await import("node:path");
	const { tmpdir } = await import("node:os");
	const dir = mkdtempSync(join(tmpdir(), "sj-rust-"));
	assert.equal(readRustReport(dir), null, "no report: no sample");
	writeFileSync(join(dir, "rust-report.json"), "not json");
	assert.equal(readRustReport(dir), null, "a broken report is no sample");
	const report = { own: { mb: 1.25, cpuMs: 6 }, programs: { mb: 0, cpuMs: 0, started: 0 }, acts: 7, differs: 2 };
	writeFileSync(join(dir, "rust-report.json"), JSON.stringify(report));
	assert.deepEqual(readRustReport(dir), report);
	assert.deepEqual(rustSample(report), s([1.25, 6], [0, 0, 0]));
	// Counts in the report run from the engine's start; the hour takes the change since the last line.
	const m = compareMeter({ now: () => at });
	m.sample("rust", rustSample(report), { acts: 10, differs: 3 });
	m.sample("rust", rustSample(report), { acts: 17, differs: 5 });
	const line = m.line({ floorMb: 1.2 });
	assert.equal(line.compare.compare.rustActs, 7);
	assert.equal(line.compare.compare.differs, 2);
	m.sample("rust", rustSample(report), { acts: 20, differs: 5 });
	assert.equal(m.line().compare.compare.rustActs, 3, "the next hour counts from where the last stopped");
});

const diff = (item) => ({ item, node: { verdict: "keep", reason: "protected branch" }, rust: { verdict: "remove", reason: "idle" } });

test("compare-diffs: the line gives each verdict that differs, once, with both verdicts and reasons", () => {
	const m = compareMeter({ now: () => at });
	m.sample("node", node[0]);
	m.sample("rust", rust[0], { acts: 0, differs: 0, diffs: [] });
	assert.deepEqual(m.line().compare.compare.diffs, []);
	m.sample("rust", rust[1], { acts: 0, differs: 2, diffs: [diff("/w/a"), diff("/w/b")] });
	const first = m.line().compare.compare;
	assert.equal(first.differs, 2);
	assert.deepEqual(first.diffs, [diff("/w/a"), diff("/w/b")]);
	m.sample("rust", rust[1], { acts: 0, differs: 3, diffs: [diff("/w/a"), diff("/w/b"), diff("/w/c")] });
	const next = m.line().compare.compare;
	assert.equal(next.differs, 1);
	assert.deepEqual(next.diffs, [diff("/w/c")], "an hour lists only what is new");
});

test("compare-report: the Rust preview's own report is read as the rust sample, with its differences", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-compare-"));
	try {
		const body = { engine: "rust", differs: 1, acts: 0, own: { mb: 1.25, cpuMs: 6.5 }, programs: { mb: 0, cpuMs: 0, started: 0 }, diffs: [diff("/w/a")] };
		writeFileSync(join(dir, "rust-report.json"), `${JSON.stringify(body)}\n`);
		const r = readRustReport(dir);
		assert.deepEqual(rustSample(r), { own: { mb: 1.25, cpuMs: 6.5 }, programs: { mb: 0, cpuMs: 0, started: 0 } });
		const m = compareMeter({ now: () => at });
		m.sample("rust", rustSample(r), r);
		assert.deepEqual(m.line().compare.compare.diffs, [diff("/w/a")]);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

test("compare-no-rust: an hour with no Rust reading gives null counts and says why, never 0 differences", async () => {
	const { rustReportRead } = await import("../src/compare.mjs");
	const { mkdtempSync, writeFileSync } = await import("node:fs");
	const { join } = await import("node:path");
	const { tmpdir } = await import("node:os");
	const dir = mkdtempSync(join(tmpdir(), "sj-rust-"));
	const now = Date.parse("2026-12-26T12:00:00.000Z");
	assert.equal(rustReportRead(dir, now).why, "absent");
	writeFileSync(join(dir, "rust-report.json"), "not json");
	assert.equal(rustReportRead(dir, now).why, "unreadable");
	// The shape an older Rust build wrote: no own and programs parts.
	writeFileSync(join(dir, "rust-report.json"), JSON.stringify({ at: "2026-12-26T11:59:00.000Z", differs: 0, acts: 0 }));
	assert.equal(rustReportRead(dir, now).why, "unreadable");
	const body = { own: { mb: 1, cpuMs: 1 }, programs: { mb: 0, cpuMs: 0, started: 0 } };
	writeFileSync(join(dir, "rust-report.json"), JSON.stringify({ ...body, at: "2026-12-26T11:50:00.000Z" }));
	assert.equal(rustReportRead(dir, now).why, "stale");
	writeFileSync(join(dir, "rust-report.json"), JSON.stringify({ ...body, at: "2026-12-26T11:59:30.000Z" }));
	assert.equal(rustReportRead(dir, now).why, null);

	const m = compareMeter({ now: () => at });
	m.sample("node", s([5, 10], [0, 0, 0]));
	m.missed("absent");
	m.missed("absent");
	m.missed("stale");
	const { compare, parts } = m.line({ floorMb: 1.2 });
	assert.equal(compare.compare.differs, null);
	assert.equal(compare.compare.rustActs, null);
	assert.deepEqual(compare.compare.rust, { memMb: null, cpuMs: null });
	assert.deepEqual(parts.compareParts.rustReport, { read: 0, absent: 2, stale: 1 });
});
