// The process list and classify pass reads `ps -E` text, a line of which holds a process's whole environment. The test
// starts a process of its own with the node options `swarmjanitor run` gives it, parses 3,000 processes of about 20 KB
// each (56 MB of text), and fails when the parse lifts the highest resident memory more than 16 MB. Measured on Linux
// (a proxy, not a Mac number): 1 MB of growth.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";

const BUDGET_MB = 16;
const CHILD = new URL("./_lib/owners-memory-child.mjs", import.meta.url).pathname;

test("owners-memory: parsing the environments of 3,000 processes grows the highest memory by at most 16 MB", { timeout: 60_000 }, () => {
	const out = JSON.parse(execFileSync(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, "3000"], { encoding: "utf8" }));
	assert.equal(out.owners, 3000);
	assert.ok(out.growthMb <= BUDGET_MB, `the parse lifted the highest memory by ${out.growthMb} MB (budget ${BUDGET_MB})`);
});
