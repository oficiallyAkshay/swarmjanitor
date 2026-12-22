// The engine stays under its own memory mark on a Mac with 75,000 slow-loop candidates: the whole engine runs in a
// process of its own, with the node options `swarmjanitor run` gives it, on a planted tree of 75,000 folders, and its own watch stops it with code 75 the second its
// memory passes 150 MB. The test fails on that stop line, on a walk that does not see every folder, on a second walk
// that judges them again or takes over 5 seconds, on a verdict file left older than 30 seconds during the walk, and on a
// status file that grows with the folder count.
// A second test starts the engine as a restart finds it on a busy Mac: on a cache file of 12 MB that holds 100,000 kept
// verdicts, 45,000 of them of planted folders, which 15 planted rules find, so the walk saves the cache after each rule
// as a live walk does. It reads the engine's resident memory from outside, 5 times a second, and fails when the start and
// one whole walk take it past the budget.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { closeSync, mkdirSync, mkdtempSync, openSync, statSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS, MARKS } from "../src/engine.mjs";
import { noteSessionEnd, verdictFile } from "../src/daemon.mjs";
import { statusFile } from "../src/status.mjs";

const FOLDERS = 75_000;
const CHILD = new URL("./_lib/engine-child.mjs", import.meta.url).pathname;

test("engine-memory-75k: the engine walks 75,000 candidates twice under its memory mark, the second within 5 seconds, with a fresh verdict", { timeout: 10 * 60_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "many-"));
	for (let i = 0; i < FOLDERS; i++) mkdirSync(join(root, `desk-test-${String(i).padStart(6, "0")}`));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	const lines = [];
	let oldest = 0;
	const watch = setInterval(() => {
		try {
			oldest = Math.max(oldest, Date.now() - statSync(verdictFile(dir)).mtimeMs);
		} catch {}
	}, 1000);
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	const walks = () => lines.filter((o) => o.loop === "slow");
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			if (o.stop) break;
			// The canary's walk judges every folder: no owner can be read. The second walk, at a session's end, reuses that
			// keep, cached with the look's print, for every folder.
			// A process id above macOS's highest (99998) never lives: its session has ended.
			if (walks().length === 1 && o.loop === "slow") noteSessionEnd(dir, 99_999);
			if (walks().length === 2) break;
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	const code = await exited;
	const stop = lines.find((o) => o.stop);
	assert.ok(!stop || stop.stop === "signal", `the engine stopped: ${stop?.stop}`);
	assert.equal(code, 0);
	const [first, second] = walks();
	const peak = Math.max(0, ...lines.filter((o) => o.self).map((o) => o.self.peakMb ?? 0));
	t.diagnostic(`walks: ${first.ms} ms, then ${second.ms} ms (${second.cached} of ${second.candidates} cached); peak ${peak} MB on the self lines`);
	assert.ok(first.candidates >= FOLDERS, JSON.stringify(first));
	assert.ok(second.candidates >= FOLDERS, JSON.stringify(second));
	assert.ok(second.cached >= FOLDERS, JSON.stringify(second));
	assert.ok(second.ms <= 5000, `the second walk took ${second.ms} ms`);
	assert.ok(oldest < 30_000, `the verdict file was ${oldest} ms old`);
	assert.ok(statSync(statusFile(dir)).size < 64 * 1024, `status.json is ${statSync(statusFile(dir)).size} bytes`);
	assert.equal(MARKS.selfMaxMb, 150);
});

// The engine with a 12 MB cache must start and walk well under its 150 MB mark: at the mark it stops itself.
const BUDGET_MB = 120;
const KEPT = 100_000;
const PLANTED = 45_000;
const RULES = 15;

test("engine-memory-restart: an engine that starts on a 12 MB cache of 100,000 verdicts walks 45,000 planted candidates within its memory budget", { timeout: 10 * 60_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "kept-"));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	// The cache an earlier engine left: a keep for a recent change for most folders, a whole verdict for one in 10, each
	// of them asked again by this walk (the time is up, the print differs). The folders past PLANTED are gone.
	const fd = openSync(join(dir, "cache.json"), "w");
	const keep = { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 };
	writeSync(fd, `{"format":3,"records":{},"seen":{},"short":{},"mentions":{},"keeps":[${JSON.stringify({ look: "an-older-look", rule: "no-rule-folder", verdict: keep })}],"verdicts":{`);
	for (let i = 0; i < KEPT; i++) {
		const path = join(root, `desk-test-${String(i).padStart(6, "0")}`);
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
		const find = `async find() { return Array.from({ length: ${each} }, (_, i) => ({ path: ${JSON.stringify(`${root}/desk-test-`)} + String(${r * each} + i).padStart(6, "0") })); }`;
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
