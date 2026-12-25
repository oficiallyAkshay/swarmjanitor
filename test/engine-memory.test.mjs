// The engine stays under its own memory mark on a Mac with 92,000 slow-loop candidates (the dev Mac's count): the whole
// engine runs in a process of its own, with the node options `swarmjanitor run` gives it, the folder rules that read
// only this test's home and scratch folder, and the real open-file list, on a planted tree of 92,000 folders and 100
// session scratch folders, and its own watch stops it with code 75 the second its memory passes 150 MB. It walks three
// times (the canary's walk and two session ends), is stopped, and starts again on the cache it saved, as after a
// restart. The test fails on a stop line in either engine, on a start after the restart over 110 MB, on a walk that
// does not see every folder, on a repeat walk or the walk after the restart (the cache warm) that judges them again or
// takes over 5 seconds, on a slow line that does not time each stage, on a verdict file left older than 30 seconds
// during the walks, and on a status file that grows with the folder count.
// The other three heavy memory tests are in engine-memory-restart, engine-memory-goes and engine-memory-goes-cut, so each keeps its own time cap.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS, MARKS } from "../src/engine.mjs";
import { stageSum, verdictFile } from "../src/daemon.mjs";
import { statusFile } from "../src/status.mjs";
import { CHILD } from "./_lib/engine-memory.mjs";

const FOLDERS = 92_000;
const SCRATCH = 100;
// The rules whose finders read only this test's home and Claude's scratch folder (the temp rules read the Mac's own).
const FOLDER_RULES = ["session-scratch", "worktrees", "plain-copies", "idle-node-modules", "rebuildable-folders", "module-caches", "dev-caches", "uv-cache-entries"];

/**
 * One engine in its own process on `dir` and `root`, until it has logged `walks` walks: its log lines. Each whole walk comes a second after the
 * last ended: a session's end walks only the sessions' folders.
 */
async function engineRun(dir, root, walks) {
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, FOLDER_RULES.join(",")], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none"), ENGINE_CHILD_MARKS: JSON.stringify({ slowEveryMs: 1000, walkRestMs: 0 }) }, stdio: ["ignore", "pipe", "inherit"] });
	const lines = [];
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	// The canary self-test also walks, over its own 2 planted candidates: only the walks of the whole tree count.
	const whole = (o) => o.loop === "slow" && o.candidates >= FOLDERS;
	const done = () => lines.filter(whole).length;
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			if (o.stop || done() === walks) break;
		}
	} finally {
		child.kill("SIGTERM");
	}
	const code = await exited;
	const stop = lines.find((o) => o.stop && o.stop !== "signal");
	assert.ok(!stop, `the engine stopped: ${stop?.stop}`);
	assert.equal(code, 0);
	return lines;
}

test("engine-memory-92k: the engine walks 92,000 candidates three times under its memory mark, and after a restart reuses every kept verdict, each repeat within 5 seconds with each stage timed", { timeout: 150_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "many-"));
	for (let i = 0; i < FOLDERS; i++) mkdirSync(join(root, `desk-test-${String(i).padStart(6, "0")}`));
	const scratch = join(process.env.CLAUDE_CODE_TMPDIR, `claude-${process.getuid()}`, "-w-demo-repo");
	for (let i = 0; i < SCRATCH; i++) mkdirSync(join(scratch, `0f1e2d3c-4b5a-4968-8778-${String(i).padStart(12, "0")}`), { recursive: true });
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	let oldest = 0;
	const watch = setInterval(() => {
		try {
			oldest = Math.max(oldest, Date.now() - statSync(verdictFile(dir)).mtimeMs);
		} catch {}
	}, 1000);
	let first;
	let again;
	try {
		// The canary's walk judges every folder: no owner can be read. The walks at a session's end reuse that keep, cached
		// with the look's print, for every folder.
		first = await engineRun(dir, root, 3);
		again = await engineRun(dir, root, 1);
	} finally {
		clearInterval(watch);
	}
	// The engine after the restart reads 92,000 verdicts at its start. Read as one string, they cost it 30 MB it never gave
	// back (120 MB at start); a dev Mac's engine also holds its owner records and transcripts (about 40 MB), so a start
	// keeps that much under the mark.
	const startMb = again.find((o) => o.self)?.self.rssMb;
	assert.ok(startMb <= 110, `the engine after the restart held ${startMb} MB at its start`);
	const walks = [...first, ...again].filter((o) => o.loop === "slow" && o.candidates >= FOLDERS);
	const peak = Math.max(0, ...[...first, ...again].filter((o) => o.self).map((o) => o.self.peakMb ?? 0));
	t.diagnostic(`walks: ${walks.map((w) => `${w.ms} ms (${w.cached} of ${w.candidates} cached)`).join(", ")}; peak ${peak} MB on the self lines; stages ${JSON.stringify(walks.at(-1).stages)}`);
	for (const w of walks) assert.ok(w.candidates >= FOLDERS + SCRATCH, JSON.stringify(w));
	for (const w of walks.slice(1)) {
		assert.ok(w.cached >= FOLDERS + SCRATCH, JSON.stringify(w));
		assert.ok(w.ms <= 5000, `a repeat walk took ${w.ms} ms: ${JSON.stringify(w.stages)}`);
		// The slow line names where the walk's time went: a slow walk names its slow stage.
		for (const stage of ["look", "roots", "save", "relief", "canary", "status", "open", "wait", "other"]) assert.equal(typeof w.stages?.[stage], "number", JSON.stringify(w));
		// A rule that took under 1 ms is left out of the line (the 200 cached scratch folders can be).
		assert.ok(w.stages.rules["no-rule-folder"] >= 0 && (w.stages.rules["session-scratch"] ?? 0) >= 0, JSON.stringify(w.stages));
		// The stages add up to the walk's time, to the rounding of each: none of it is unnamed.
		assert.ok(Math.abs(stageSum(w.stages) - w.ms) <= 15, `the stages of a ${w.ms} ms walk add up to ${stageSum(w.stages)}: ${JSON.stringify(w.stages)}`);
	}
	assert.ok(oldest < 30_000, `the verdict file was ${oldest} ms old`);
	assert.ok(statSync(statusFile(dir)).size < 64 * 1024, `status.json is ${statSync(statusFile(dir)).size} bytes`);
	assert.equal(MARKS.selfMaxMb, 150);
});
