// The engine removes the folders that may go within its memory mark: the whole engine runs in a process of its own, with
// the node options `swarmjanitor run` gives it. One test plants 3,000 folders that all may go, as the idle folders of a
// swarm's temp folder do: one walk removes every one of them within the memory budget and is not stopped. A second stops
// such a walk at its first removal: the walk had judged no more than one batch beyond what it removed. These two live
// apart from engine-memory.test.mjs so that each file ends inside the test timeout of the whole run on a slow runner.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { GOING_MAX } from "../src/slow.mjs";

const BUDGET_MB = 120;
const CHILD = new URL("./_lib/engine-child.mjs", import.meta.url).pathname;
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
