// The engine stays under its own memory mark on a Mac with 92,000 slow-loop candidates (the dev Mac's count): the whole
// engine runs in a process of its own, with the node options `swarmjanitor run` gives it, the folder rules that read
// only this test's home and scratch folder, and the real open-file list, on a planted tree of 92,000 folders and 100
// session scratch folders, and its own watch stops it with code 75 the second its memory passes 150 MB. It walks three
// times (the canary's walk and two session ends), is stopped, and starts again on the cache it saved, as after a
// restart. The test fails on a stop line in either engine, on a start after the restart over 110 MB, on a walk that
// does not see every folder, on a repeat walk or the walk after the restart (the cache warm) that judges them again or
// takes over 5 seconds, on a slow line that does not time each stage, on a verdict file left older than 30 seconds
// during the walks, and on a status file that grows with the folder count.
// A second test starts the engine as a restart finds it on a busy Mac: on a cache file of 12 MB that holds 100,000 kept
// verdicts, 45,000 of them of planted folders, which 15 planted rules find, so the walk saves the cache as it goes as a
// live walk does. It reads the engine's resident memory from outside, 5 times a second, and fails when the start and
// one whole walk take it past the budget.
// A third test plants 3,000 folders that all may go, as the idle folders of a swarm's temp folder do: one walk removes
// every one of them within the same budget and is not stopped. A fourth stops such a walk at its first removal: the walk
// had judged no more than one batch beyond what it removed.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { closeSync, mkdirSync, mkdtempSync, openSync, readdirSync, statSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS, MARKS } from "../src/engine.mjs";
import { stageSum, verdictFile } from "../src/daemon.mjs";
import { GOING_MAX } from "../src/slow.mjs";
import { statusFile } from "../src/status.mjs";

const FOLDERS = 92_000;
const SCRATCH = 100;
// The rules whose finders read only this test's home and Claude's scratch folder (the temp rules read the Mac's own).
const FOLDER_RULES = ["session-scratch", "worktrees", "plain-copies", "idle-node-modules", "rebuildable-folders", "module-caches", "dev-caches", "uv-cache-entries"];
const CHILD = new URL("./_lib/engine-child.mjs", import.meta.url).pathname;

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

// The engine with a 12 MB cache must start and walk well under its 150 MB mark: at the mark it stops itself.
const BUDGET_MB = 120;
const KEPT = 100_000;
const PLANTED = 45_000;
const RULES = 15;

test("engine-memory-restart: an engine that starts on a 12 MB cache of 100,000 verdicts walks 45,000 planted candidates within its memory budget", { timeout: 150_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "kept-"));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	// A folder name long enough that the cache file holds 12 MB whatever the length of this machine's temporary folder.
	const tail = "-".padEnd(Math.max(1, 105 - (root.length + 17)), "x");
	// The cache an earlier engine left: a keep for a recent change for most folders, a whole verdict for one in 10, each
	// of them asked again by this walk (the time is up, the print differs). The folders past PLANTED are gone.
	const fd = openSync(join(dir, "cache.json"), "w");
	const keep = { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 };
	writeSync(fd, `{"format":3,"records":{},"seen":{},"short":{},"mentions":{},"keeps":[${JSON.stringify({ look: "an-older-look", rule: "no-rule-folder", verdict: keep })}],"verdicts":{`);
	for (let i = 0; i < KEPT; i++) {
		const path = join(root, `desk-test-${String(i).padStart(6, "0")}${tail}`);
		if (i < PLANTED) mkdirSync(path);
		const verdict = i % 10 ? [0, 1_700_000_000_000 + i] : { print: `${i}:1:2`, keep: "a git checkout with no remote", question: 4, at: 1_700_000_000_000 };
		writeSync(fd, `${i ? "," : ""}${JSON.stringify(path)}:${JSON.stringify(verdict)}`);
	}
	writeSync(fd, "}}");
	closeSync(fd);
	const cacheMb = statSync(join(dir, "cache.json")).size / 2 ** 20;
	// Each planted rule finds its own 3,000 of the planted folders.
	const rulesDir = mkdtempSync(join(tmpdir(), "rules-"));
	const each = PLANTED / RULES;
	for (let r = 0; r < RULES; r++) {
		const find = `async find() { return Array.from({ length: ${each} }, (_, i) => ({ path: ${JSON.stringify(`${root}/desk-test-`)} + String(${r * each} + i).padStart(6, "0") + ${JSON.stringify(tail)} })); }`;
		writeFileSync(join(rulesDir, `planted-${String(r).padStart(2, "0")}.mjs`), `export default { name: "planted-${r}", about: "planted folders", subject: "folder", owner: "session", rebuildable: false, act: "remove", on: true, marks: {}, ${find}, idle: () => null };\n`);
	}
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, rulesDir], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	let peak = 0;
	const watch = setInterval(() => execFile("/bin/ps", ["-o", "rss=", "-p", String(child.pid)], (_, out) => (peak = Math.max(peak, Number.parseInt(out, 10) / 1024 || 0))), 200);
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	const lines = [];
	let walk;
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			if (o.stop || (walk = o.loop === "slow" ? o : undefined)) break;
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	await exited;
	const start = lines.find((o) => o.self)?.self.rssMb;
	t.diagnostic(`cache ${cacheMb.toFixed(1)} MB; resident memory ${start} MB at the start, peak ${Math.round(peak)} MB; the walk of ${walk?.candidates} candidates (${walk?.checked} asked) took ${walk?.ms} ms`);
	assert.equal(lines.find((o) => o.stop), undefined);
	assert.ok(cacheMb >= 11, `the cache is ${cacheMb} MB`);
	assert.ok(walk.candidates >= PLANTED && !walk.stopped && !walk.error, JSON.stringify(walk));
	assert.ok(peak > 0 && peak <= BUDGET_MB, `resident memory reached ${Math.round(peak)} MB, over the budget of ${BUDGET_MB} MB`);
});

const GOING = 3000;

/** Runs the engine on `folders` planted folders that all may go until `done(line)`, then stops it. Gives its log lines, the folders' root and its peak resident memory in MB. */
async function goingWalk(folders, done) {
	const root = mkdtempSync(join(tmpdir(), "going-"));
	for (let i = 0; i < folders; i++) mkdirSync(join(root, `desk-test-${String(i).padStart(6, "0")}`));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, "", "gone"], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	let peak = 0;
	const watch = setInterval(() => execFile("/bin/ps", ["-o", "rss=", "-p", String(child.pid)], (_, out) => (peak = Math.max(peak, Number.parseInt(out, 10) / 1024 || 0))), 200);
	const exited = new Promise((r) => child.on("exit", r));
	const lines = [];
	let asked = false;
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			// A stopped engine still writes its walk's line: the read ends with the walk, or with the engine.
			if (o.loop === "slow") break;
			// One signal: a second one would end the engine before it wrote that line.
			if (!asked && (asked = done(o))) child.kill("SIGTERM");
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	await exited;
	return { lines, root, peak };
}

test("engine-memory-goes: one walk removes 3,000 folders that may go, within its memory budget, and is not stopped", { timeout: 150_000 }, async (t) => {
	const { lines, root, peak } = await goingWalk(GOING, () => false);
	const walk = lines.find((o) => o.loop === "slow");
	t.diagnostic(`peak ${Math.round(peak)} MB; the walk of ${walk?.candidates} candidates removed ${walk?.relief?.acted} in ${walk?.ms} ms`);
	assert.equal(lines.find((o) => o.stop), undefined);
	assert.ok(walk && !walk.stopped && !walk.error, JSON.stringify(walk));
	assert.deepEqual([walk.goes, walk.rules, walk.relief.acted], [GOING, { "no-rule-folder": GOING }, GOING]);
	assert.deepEqual(readdirSync(root), []);
	assert.ok(peak > 0 && peak <= BUDGET_MB, `resident memory reached ${Math.round(peak)} MB, over the budget of ${BUDGET_MB} MB`);
});

test("engine-memory-goes-cut: a walk stopped at its first removal had judged at most one batch more than it removed", { timeout: 150_000 }, async (t) => {
	const folders = 2 * GOING_MAX + 500;
	const { lines, root } = await goingWalk(folders, (o) => o.act?.done === true);
	const walk = lines.find((o) => o.loop === "slow");
	const removed = folders - readdirSync(root).length;
	t.diagnostic(`stopped after ${walk?.candidates} candidates; ${removed} removed`);
	assert.ok(walk?.stopped, JSON.stringify(walk ?? lines.at(-1)));
	assert.ok(removed >= 1 && walk.relief.acted === removed, JSON.stringify(walk));
	// The canary's planted folders are candidates too, at most 3.
	assert.ok(walk.candidates - removed <= GOING_MAX + 3, `${walk.candidates} candidates judged, ${removed} removed`);
});
