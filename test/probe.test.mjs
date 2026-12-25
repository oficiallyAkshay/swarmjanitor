/**
 * test/probe.test.mjs — the engine keeps its probe (src/probe.mjs): a probe that ends is started again and the
 * engine goes on; only one that keeps ending stops the engine, with an error class that says how it ended
 * (probe:Exited, probe:TimeoutError). A reply the engine was too busy to read in time is not a probe that is gone.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { runDaemon } from "../src/daemon.mjs";
import { errorClass } from "../src/metrics.mjs";
import { RESTARTS, keepProbe, startProbe } from "../src/probe.mjs";

/** A stand-in for startProbe: each start is kept in `starts`, with `end()` to end it as the real probe's exit does. */
function fakeStart() {
	const starts = [];
	const start = (bin, { onExit }) => {
		const n = starts.length + 1;
		const probe = { pid: 100 + n, stopped: false, pressure: () => `level-${n}`, processes: async () => [n], cpuMs: async () => n, stop: () => (probe.stopped = true), end: onExit };
		starts.push(probe);
		return probe;
	};
	return { start, starts };
}

async function waitFor(cond, ms = 20_000) {
	const until = Date.now() + ms;
	while (!cond() && Date.now() < until) await new Promise((r) => setTimeout(r, 50));
}

test("keepProbe: a probe that ends is started again, and the requests go to the new one", async () => {
	const { start, starts } = fakeStart();
	const restarts = [];
	let exits = 0;
	const probe = keepProbe("bin", { start, onRestart: (pid) => restarts.push(pid), onExit: () => exits++ });
	assert.deepEqual([probe.pid, probe.pressure(), await probe.processes()], [101, "level-1", [1]]);
	starts[0].end();
	assert.deepEqual(restarts, [102]);
	assert.deepEqual([probe.pid, probe.pressure(), await probe.processes(), await probe.cpuMs()], [102, "level-2", [2], 2]);
	assert.equal(exits, 0);
});

test("keepProbe: a probe that keeps ending is given up, and the engine is told once", () => {
	const { start, starts } = fakeStart();
	const restarts = [];
	let exits = 0;
	let at = 0;
	keepProbe("bin", { start, onRestart: (pid) => restarts.push(pid), onExit: () => exits++, now: () => at });
	for (let i = 0; i < RESTARTS.max; i++) starts.at(-1).end();
	assert.deepEqual([restarts.length, exits], [RESTARTS.max, 0]);
	starts.at(-1).end();
	assert.deepEqual([starts.length, restarts.length, exits], [RESTARTS.max + 1, RESTARTS.max, 1]);
	// A late end of a given-up probe starts nothing and tells nobody again.
	starts.at(-1).end();
	assert.deepEqual([starts.length, exits], [RESTARTS.max + 1, 1]);
});

test("keepProbe: ends spread over more than the window never give up", () => {
	const { start, starts } = fakeStart();
	let exits = 0;
	let at = 0;
	keepProbe("bin", { start, onExit: () => exits++, now: () => at });
	for (let i = 0; i < 10; i++) {
		at += RESTARTS.withinMs / 2;
		starts.at(-1).end();
	}
	assert.deepEqual([starts.length, exits], [11, 0]);
});

test("keepProbe: a stop stops the running probe, and its end starts no other", () => {
	const { start, starts } = fakeStart();
	let exits = 0;
	const probe = keepProbe("bin", { start, onExit: () => exits++ });
	starts[0].end();
	probe.stop();
	assert.deepEqual([starts[0].stopped, starts[1].stopped], [false, true]);
	starts[1].end();
	assert.deepEqual([starts.length, exits], [2, 0]);
});

/** A stand-in probe program that answers like the real one; `die` is the script line that makes it end, `procs` its process list (JSON). */
function standInProbe(dir, die, procs = "[]") {
	const file = join(dir, "probe.mjs");
	writeFileSync(
		file,
		`#!${process.execPath}
import { appendFileSync } from "node:fs";
appendFileSync(${JSON.stringify(join(dir, "starts"))}, process.pid + "\\n");
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
say({ pressure: 1 });
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { for (const l of d.split("\\n")) if (l === "procs") process.stdout.write(${JSON.stringify(`{"procs":${procs}}\n`)}); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
${die}
`,
	);
	chmodSync(file, 0o755);
	return file;
}

const startsOf = (dir) => readFileSync(join(dir, "starts"), "utf8").trim().split("\n").map(Number);

/** Runs the engine on the stand-in probe until `until(lines)` or a stop, then ends it; gives the log lines and the exit code. */
async function runWith(dir, until) {
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "probe.mjs");
	const lines = [];
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const running = runDaemon({ dir, rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")), log: (o) => lines.push(o), guards, updateJob: async () => ({}), ticketsWatch: { check: async () => {} } });
	try {
		await waitFor(() => until(lines) || lines.some((l) => l.stop));
	} finally {
		process.emit("SIGTERM");
		const code = await running;
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
		return { lines, code };
	}
}

/** Holds the engine's one thread for `ms`, as a long pass on a hot Mac does: no timer and no pipe is served meanwhile. */
const standStill = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

test("startProbe: a reply that waited while the engine stood still is read, and the probe is kept", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-engine-still-"));
	// A list of 3000 processes is longer than one pipe: the probe is still writing it when the timer is due.
	const many = JSON.stringify(Array.from({ length: 3000 }, (_, i) => ({ pid: i + 2, ppid: 1, uid: 501, cpuMs: 1, rssKb: 1, startMs: 1, command: "/usr/bin/made-up-tool --serve" })));
	const bin = standInProbe(dir, "", many);
	const ends = [];
	const probe = startProbe(bin, { replyMs: 1000, onExit: (reason) => ends.push(reason) });
	try {
		// Its first line shows that it runs: from here it answers at once.
		await waitFor(() => probe.pressure() !== null);
		assert.equal(await probe.cpuMs(), 1);
		const asked = probe.processes();
		// The probe answers at once, but the engine reads nothing for more than two reply times.
		standStill(2500);
		assert.equal((await asked)?.length, 3000);
		assert.deepEqual(ends, []);
		assert.equal(await probe.cpuMs(), 1);
	} finally {
		probe.stop();
	}
});

test("startProbe: a probe that does not answer is ended, and the reason says so", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-silent-"));
	const file = join(dir, "probe.mjs");
	writeFileSync(file, `#!${process.execPath}\nprocess.stdin.resume();\n`);
	chmodSync(file, 0o755);
	const ends = [];
	const probe = startProbe(file, { replyMs: 200, onExit: (reason) => ends.push(reason) });
	assert.equal(await probe.processes(), null);
	assert.deepEqual(ends, [{ name: "TimeoutError" }]);
	assert.equal(errorClass("probe", ends[0]), "probe:TimeoutError");
	assert.equal(await probe.processes(), null);
});

test("startProbe: the reason of an end holds the exit code, the signal, or the start error", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-reasons-"));
	const endOf = (bin) => new Promise((done) => startProbe(bin, { onExit: done }));
	const exited = await endOf(standInProbe(dir, "setTimeout(() => process.exit(7), 50);"));
	assert.deepEqual(exited, { name: "Exited", exit: 7, signal: null });
	const killed = await endOf(standInProbe(dir, 'setTimeout(() => process.kill(process.pid, "SIGKILL"), 50);'));
	assert.deepEqual(killed, { name: "Exited", exit: null, signal: "SIGKILL" });
	const missing = await endOf(join(dir, "no-such-probe"));
	assert.deepEqual(missing, { name: "Error", code: "ENOENT" });
	assert.deepEqual([exited, killed, missing].map((r) => errorClass("probe", r)), ["probe:Exited", "probe:Exited", "probe:ENOENT"]);
});

test("keepProbe: the reason of an end reaches the restart and the giving up", () => {
	const { start, starts } = fakeStart();
	const seen = [];
	keepProbe("bin", { start, onRestart: (pid, reason) => seen.push(["restart", reason]), onExit: (reason) => seen.push(["exit", reason]), marks: { max: 1, withinMs: 60_000 } });
	starts.at(-1).end({ name: "TimeoutError" });
	starts.at(-1).end({ name: "Exited", exit: null, signal: "SIGKILL" });
	assert.deepEqual(seen, [
		["restart", { name: "TimeoutError" }],
		["exit", { name: "Exited", exit: null, signal: "SIGKILL" }],
	]);
});

test("the engine starts an ended probe again and goes on, with no error", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-ends-"));
	// The first probe ends itself after half a second, as one the kernel took would; the ones after it stay.
	standInProbe(dir, `import { readFileSync } from "node:fs";
if (readFileSync(${JSON.stringify(join(dir, "starts"))}, "utf8").trim().split("\\n").length === 1) setTimeout(() => process.exit(1), 500);`);
	// The engine has gone on once the second probe runs and the engine has logged a line after the restart.
	const { lines, code } = await runWith(dir, (ls) => {
		const i = ls.findIndex((l) => l.warn?.startsWith("probe ended"));
		return i >= 0 && ls.length > i + 1 && startsOf(dir).length === 2;
	});
	const started = startsOf(dir);
	assert.equal(started.length, 2, JSON.stringify(lines));
	const warn = lines.find((l) => l.warn?.startsWith("probe ended"));
	assert.equal(warn?.probe, started[1], JSON.stringify(lines));
	assert.deepEqual(warn?.ended, { name: "Exited", exit: 1, signal: null });
	assert.deepEqual(lines.filter((l) => l.error), []);
	assert.equal(lines.find((l) => l.stop)?.stop, "signal");
	assert.equal(code, 0);
});

test("the engine stops with probe:Exited only when the probe keeps ending", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-keeps-ending-"));
	standInProbe(dir, "setTimeout(() => process.exit(1), 100);");
	const { lines, code } = await runWith(dir, () => false);
	assert.equal(startsOf(dir).length, RESTARTS.max + 1, JSON.stringify(lines));
	assert.deepEqual(lines.filter((l) => l.error).map((l) => [l.class, l.ended]), [["probe:Exited", { name: "Exited", exit: 1, signal: null }]]);
	assert.equal(lines.find((l) => l.stop)?.stop, "probe ended");
	assert.equal(code, 1);
});

test("startProbe: the footprint of the engine, the probe and its programs comes from the self reply", async () => {
	const dir = mkdtempSync(join(tmpdir(), "probe-fp-"));
	const bin = join(dir, "probe");
	writeFileSync(bin, `#!/bin/sh\nwhile read l; do echo '{"self":{"cpuMs":5,"rssKb":1024,"footprintKb":2048,"engineKb":71680,"programsKb":12288,"programsNow":2}}'; done\n`);
	chmodSync(bin, 0o755);
	const probe = startProbe(bin);
	try {
		assert.equal(probe.footprint(), null);
		assert.equal(await probe.cpuMs(), 5);
		assert.deepEqual(probe.footprint(), { engineMb: 70, probeMb: 2, programsMb: 12 });
	} finally {
		probe.stop();
	}
});
