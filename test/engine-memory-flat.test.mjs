// The engine's memory between walks stays flat: the whole engine runs in a process of its own, with the node options
// `swarmjanitor run` gives it, its fast loop every second, on a planted tree of 40,000 candidates beside 4,000 session
// history folders. It walks 6 times, each a whole walk 5 seconds after the last (a session's end walks only the sessions' folders). Before each walk the Mac changes as a busy one does:
// 1,500 folders go and 1,500 new ones come (so each walk judges 1,500 again and drops as many kept verdicts), 40 new
// history folders come and 200 transcripts grow. After each walk the test waits for 3 of the engine's self lines and
// takes the last one's resident memory as the level between walks. The test fails on the engine's own stop line, on a
// level after any later walk more than 8 MB over the level after the first, and on a level more than 25 MB over the
// engine's memory at its start, before its first walk (the kept verdicts of 40,000 folders are about 10 MB of that).
// With a plain collection after each walk in place of the packing one (packHeap), the engine started at 52 MB and the
// levels were 76, 84, 87, 89, 88 and 88 MB; with the packing one they are 67, 68, 69, 70, 70 and 70 MB.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { appendFileSync, mkdirSync, mkdtempSync, rmdirSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { claudeScratchName } from "../src/owners/transcripts.mjs";

const FOLDERS = 40_000;
const CHURN = 1500;
const WALKS = 6;
const HISTORY = 4000;
const SETTLE_LINES = 3;
const GROW_MAX_MB = 8;
const OVER_START_MAX_MB = 25;
const CHILD = new URL("./_lib/engine-child.mjs", import.meta.url).pathname;

const folder = (root, i) => join(root, `desk-test-${String(i).padStart(6, "0")}`);

/** One history folder with one transcript of a session that worked in a folder of `root`. */
function plantHistory(root, n) {
	const history = join(homedir(), ".claude/projects", claudeScratchName(join(root, `work-${n}`)));
	mkdirSync(history, { recursive: true });
	growTranscript(root, n);
}

function growTranscript(root, n) {
	const file = join(homedir(), ".claude/projects", claudeScratchName(join(root, `work-${n}`)), `made-up-${n}.jsonl`);
	const lines = [];
	for (let k = 0; k < 20; k++) lines.push(`${JSON.stringify({ type: "assistant", sessionId: `made-up-${n}`, cwd: folder(root, n % FOLDERS), text: `ran in ${join(root, `other-${n}-${k}`, "src")} ${"x".repeat(300)}` })}\n`);
	appendFileSync(file, lines.join(""));
}

test("engine-memory-flat: the engine's memory between walks does not grow over 6 walks of a changing tree of 40,000 candidates", { timeout: 150_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "flat-"));
	for (let i = 0; i < FOLDERS; i++) mkdirSync(folder(root, i));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	let histories = 0;
	for (; histories < HISTORY; histories++) plantHistory(root, histories);
	// A whole walk comes 5 seconds after the last one ended: the 3 self lines the test waits for take about 3.
	const marks = { selfEveryMs: 1000, procsEveryMs: 1000, slowEveryMs: 5000, walkRestMs: 0 };
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none"), ENGINE_CHILD_MARKS: JSON.stringify(marks) }, stdio: ["ignore", "pipe", "inherit"] });
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	const walks = [];
	const levels = [];
	let stop;
	let startMb;
	let fast = 0;
	let settle = 0;
	/** What a busy Mac does between two walks. */
	const change = (pass) => {
		for (let i = (pass - 1) * CHURN; i < pass * CHURN; i++) rmdirSync(folder(root, i));
		for (let i = FOLDERS + (pass - 1) * CHURN; i < FOLDERS + pass * CHURN; i++) mkdirSync(folder(root, i));
		for (let k = 0; k < 40; k++) plantHistory(root, histories++);
		for (let k = 0; k < 200; k++) growTranscript(root, (pass * 211 + k * 17) % HISTORY);
	};
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			if (o.stop) {
				stop = o;
				break;
			}
			if (o.loop === "fast") fast++;
			// The canary self-test also walks, over its own 2 planted candidates: only the walks of the whole tree count.
			if (o.loop === "slow" && o.candidates >= FOLDERS) {
				walks.push(o);
				settle = SETTLE_LINES;
			}
			if (!o.self) continue;
			startMb ??= o.self.rssMb;
			if (settle === 0 || --settle > 0) continue;
			levels.push(o.self.rssMb);
			if (levels.length === WALKS) break;
			change(levels.length);
		}
	} finally {
		child.kill("SIGTERM");
	}
	await exited;
	t.diagnostic(`start ${startMb} MB; between walks ${levels.join(", ")} MB; ${fast} fast loops; walks checked ${walks.map((w) => w.checked).join(", ")}`);
	assert.equal(stop, undefined, `the engine stopped: ${stop?.stop}`);
	assert.equal(levels.length, WALKS);
	for (const w of walks) assert.ok(w.candidates >= FOLDERS && !w.stopped && !w.error, JSON.stringify(w));
	// Each walk after the first had new folders to judge, and the fast loop ran between the walks.
	for (const w of walks.slice(1, WALKS)) assert.ok(w.checked >= CHURN, JSON.stringify(w));
	assert.ok(fast >= WALKS, `${fast} fast loops`);
	const grew = Math.max(...levels) - levels[0];
	assert.ok(grew <= GROW_MAX_MB, `memory between walks grew by ${grew} MB after the first walk: ${levels.join(", ")} MB`);
	const over = Math.max(...levels) - startMb;
	assert.ok(over <= OVER_START_MAX_MB, `memory between walks was ${over} MB over the ${startMb} MB at the start: ${levels.join(", ")} MB`);
});
