// Virama's onHot and onCold hooks, carried over: the person's scripts run once on each change of the engine's hot or
// cold verdict, never on the first reading, never as root; a script that hangs is ended with every process it
// started; a slow script never holds up a pass; and hooks.json is read again when it changes.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createHooks, DEFAULT_TIMEOUT_SEC, hooksFile, hooksSettings, killGroup, readHooks, runScript } from "../src/hooks.mjs";

const SCRIPTS = { onHot: ["hot.sh"], onCPUHot: ["cpu-hot.sh"], onRAMHot: ["ram-hot.sh"], onCold: ["cold.sh"], onCPUCold: ["cpu-cold.sh"], onRAMCold: ["ram-cold.sh"] };
const fixed = (scripts = SCRIPTS, timeoutSec = DEFAULT_TIMEOUT_SEC) => () => ({ scripts, timeoutSec });

function fakeRun() {
	const runs = [];
	return { runs, run: (argv, opts) => runs.push({ argv, opts }) > 0 };
}

async function waitFor(cond, ms = 5000) {
	const until = Date.now() + ms;
	while (!cond()) {
		if (Date.now() > until) throw new Error("timed out waiting");
		await new Promise((r) => setTimeout(r, 25));
	}
}

const alive = (pid) => {
	try {
		process.kill(pid, 0);
		return true;
	} catch {
		return false;
	}
};

test("hooks: each event runs once per change of the verdict", () => {
	const { runs, run } = fakeRun();
	const lines = [];
	const observe = createHooks({ settings: fixed(), run, log: (l) => lines.push(l), getuid: () => 501 });
	const feed = (n, cpuHot, memHot, cpuPct = cpuHot ? 95 : 10, pressure = memHot ? "warn" : "normal") => Array.from({ length: n }, () => observe({ cpuHot, memHot, cpuPct, pressure })).flat();
	assert.deepEqual(feed(1, false, false), []);
	assert.deepEqual(feed(3, true, false), ["cpu-hot", "hot"], "CPU turns hot once, and the Mac with it");
	assert.deepEqual(feed(3, true, true), ["ram-hot"], "memory turns hot while the Mac is already hot: no second hot");
	assert.deepEqual(feed(3, false, true), ["cpu-cold"], "CPU cold while memory is hot: the Mac is not cold");
	assert.deepEqual(feed(3, false, false), ["ram-cold", "cold"]);
	assert.deepEqual(feed(3, false, false), []);
	assert.deepEqual(runs.map((r) => r.argv[0]), ["cpu-hot.sh", "hot.sh", "ram-hot.sh", "cpu-cold.sh", "ram-cold.sh", "cold.sh"]);
	const first = runs[0].opts;
	assert.equal(first.env.SWARMJANITOR_EVENT, "cpu-hot");
	assert.equal(first.env.SWARMJANITOR_CPU, "95");
	assert.equal(first.env.SWARMJANITOR_PRESSURE, "normal");
	assert.equal(first.timeoutMs, 60_000);
	assert.ok(lines.every((l) => l.script.result === "started"));
	first.onExit(0);
	first.onExit(3);
	first.onExit("timeout");
	assert.deepEqual(lines.slice(-3).map((l) => l.script.result), ["done", "failed: 3", "ended at 60 s"]);
});

test("hooks: an event with no script set runs nothing, and a failed start is logged", () => {
	const lines = [];
	const { onHot, onCPUHot, ...rest } = SCRIPTS;
	const observe = createHooks({ settings: fixed(rest), run: () => false, log: (l) => lines.push(l), getuid: () => 501 });
	observe({ cpuHot: false, memHot: false });
	observe({ cpuHot: true, memHot: false });
	assert.deepEqual(lines, []);
	observe({ cpuHot: true, memHot: true });
	assert.deepEqual(lines.map((l) => [l.script.event, l.script.result]), [["ram-hot", "failed to start"]]);
});

test("hooks: no script runs on the first reading", () => {
	const { runs, run } = fakeRun();
	const observe = createHooks({ settings: fixed(), run, getuid: () => 501 });
	for (let i = 0; i < 5; i++) assert.deepEqual(observe({ cpuHot: true, memHot: true }), [], "a hot first reading only sets the start state");
	assert.equal(runs.length, 0);
	assert.deepEqual(observe({ cpuHot: false, memHot: false }), ["cpu-cold", "ram-cold", "cold"]);
});

test("hooks: root starts no script", () => {
	const { runs, run } = fakeRun();
	const lines = [];
	const observe = createHooks({ settings: fixed(), run, log: (l) => lines.push(l), getuid: () => 0 });
	observe({ cpuHot: false, memHot: false });
	observe({ cpuHot: true, memHot: false });
	assert.equal(runs.length, 0);
	assert.deepEqual(lines.map((l) => l.script.result), ["refused: root", "refused: root"]);
});

test("hooks: a script that hangs is ended, with its children, at scriptTimeoutSec", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hooks-hang-"));
	const pidFile = join(dir, "child.pid");
	const lines = [];
	const observe = createHooks({ settings: fixed({ onCPUHot: ["sh", "-c", `sleep 30 & echo $! > ${pidFile}; wait`] }, 1), log: (l) => lines.push(l), getuid: () => 501 });
	observe({ cpuHot: false, memHot: false });
	const started = Date.now();
	observe({ cpuHot: true, memHot: false });
	await waitFor(() => lines.some((l) => l.script.result === "ended at 1 s"));
	const took = Date.now() - started;
	assert.ok(took >= 900 && took < 4000, `ended after ${took} ms`);
	const child = Number(readFileSync(pidFile, "utf8"));
	await waitFor(() => !alive(child), 3000);
	assert.equal(killGroup(2 ** 30), false, "a group that is gone is not an error");
});

test("hooks: a reading is not delayed by a script", async () => {
	const lines = [];
	const observe = createHooks({ settings: fixed({ onCPUHot: ["sh", "-c", "sleep 5"] }, 1), log: (l) => lines.push(l), getuid: () => 501 });
	observe({ cpuHot: false, memHot: false });
	observe({ cpuHot: true, memHot: false });
	// The reading returned before the script ended: a clock bound fails on a busy CI runner, where one spawn took 1.5 s.
	assert.ok(lines.some((l) => l.script.event === "cpu-hot" && l.script.result === "started"));
	assert.ok(!lines.some((l) => l.script.result?.startsWith?.("ended")), JSON.stringify(lines));
	await waitFor(() => lines.some((l) => l.script.result === "ended at 1 s"));
});

test("hooks: the runner passes the environment, writes the output file and reports the exit code", async () => {
	const dir = mkdtempSync(join(tmpdir(), "hooks-run-"));
	const out = join(dir, "out.txt");
	const codes = [];
	assert.equal(runScript(["sh", "-c", "echo $SWARMJANITOR_EVENT; exit 3"], { env: { ...process.env, SWARMJANITOR_EVENT: "cold" }, outFile: out, onExit: (c) => codes.push(c) }), true);
	await waitFor(() => codes.length === 1);
	assert.deepEqual(codes, [3]);
	assert.equal(readFileSync(out, "utf8"), "cold\n");
	assert.equal(runScript(["sh", "-c", "exit 0"]), true, "no options still works");
	assert.equal(runScript(["swarmjanitor-no-such-program"], { onExit: (c) => codes.push(c) }), true);
	await waitFor(() => codes.length === 2);
	assert.equal(codes[1], "error");
	assert.equal(runScript(["sh"], { outFile: join(dir, "missing", "out.txt") }), false, "an output file that cannot open starts nothing");
});

test("hooks: hooks.json is checked part by part and read again when it changes", () => {
	assert.deepEqual(readHooks({ onHot: ["/x"], onCold: null, scriptTimeoutSec: 5 }), { scripts: { onHot: ["/x"] }, timeoutSec: 5, refused: [] });
	const bad = readHooks({ onHot: "x", scriptTimeoutSec: 0, other: 1 });
	assert.deepEqual(bad.scripts, {});
	assert.equal(bad.timeoutSec, DEFAULT_TIMEOUT_SEC);
	assert.equal(bad.refused.length, 3);
	assert.deepEqual(readHooks([]).refused, ["hooks.json is not an object"]);
	const dir = mkdtempSync(join(tmpdir(), "hooks-file-"));
	const file = hooksFile(dir);
	const logged = [];
	const read = hooksSettings(file, { log: (l) => logged.push(l) });
	assert.deepEqual(read().scripts, {}, "no file is no scripts");
	writeFileSync(file, JSON.stringify({ onHot: ["/a"] }));
	assert.deepEqual(read().scripts, { onHot: ["/a"] });
	writeFileSync(file, "{ not json");
	assert.deepEqual(read().scripts, { onHot: ["/a"] }, "a file that cannot be read keeps the last good settings");
	assert.match(logged.at(-1).hooks.refused[0], /the last good settings hold/);
});
