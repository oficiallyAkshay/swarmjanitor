// The walk's finder makes its items one at a time as the walk reads them: a rule that finds 92,000 folders never has
// 92,000 made items (each with its print and check) held at once. The test starts a process of its own with the node
// options `swarmjanitor run` gives it, reads the finder of one planted rule that finds 92,000 folders, and fails when
// that read lifts the process's highest resident memory more than 24 MB. Measured on Linux (a proxy, not a Mac number):
// 35 MB of growth when the items were made as one list, 15 MB one at a time.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";

const FOLDERS = 92_000;
const BUDGET_MB = 24;
const CHILD = new URL("./_lib/finder-memory-child.mjs", import.meta.url).pathname;

test("finder-memory: reading the finder of a rule that finds 92,000 folders grows the highest memory by at most 24 MB", { timeout: 60_000 }, () => {
	const out = JSON.parse(execFileSync(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, String(FOLDERS)], { encoding: "utf8" }));
	assert.equal(out.read, FOLDERS);
	assert.ok(out.growthMb <= BUDGET_MB, `reading the finder lifted the highest memory by ${out.growthMb} MB (budget ${BUDGET_MB})`);
});
