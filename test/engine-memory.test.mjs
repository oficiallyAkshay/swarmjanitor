// The engine stays under its own memory mark on a Mac with 75,000 slow-loop candidates: the whole engine runs in a
// process of its own, with the node options `swarmjanitor run` gives it, on a planted tree of 75,000 folders, and its own watch stops it with code 75 the second its
// memory passes 150 MB. The test fails on that stop line, on a walk that does not see every folder, on a second walk
// that judges them again or takes over 5 seconds, on a verdict file left older than 30 seconds during the walk, and on a
// status file that grows with the folder count.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, statSync } from "node:fs";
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
