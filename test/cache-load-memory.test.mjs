// The engine's start reads a cache of 90,000 kept verdicts in the older flat format (the one a restart on an old cache
// meets) without a burst: the verdicts are moved into the tree a piece at a time, never held flat and by folder at once.
// The test starts a process of its own with the node options `swarmjanitor run` gives it, opens a planted flat cache of
// 92,000 verdicts and fails when that read lifts the process's highest resident memory more than 34 MB. Measured on
// Linux (a proxy, not a Mac number): 40 MB of growth when the flat object was held beside the tree, 30 MB streamed.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";

const VERDICTS = 92_000;
const BUDGET_MB = 34;
const CHILD = new URL("./_lib/cache-load-child.mjs", import.meta.url).pathname;

test("cache-load-memory: reading a flat cache of 92,000 verdicts grows the highest memory by at most 34 MB", { timeout: 60_000 }, () => {
	const dir = mkdtempSync(join(tmpdir(), "cache-load-"));
	const rows = [];
	for (let i = 0; i < VERDICTS; i++) {
		const path = JSON.stringify(`/made-up/many/desk-test-${String(i).padStart(6, "0")}`);
		rows.push(i % 9 ? `${path}:[0,${1_800_000_000_000 + i}]` : `${path}:{"print":"1797900000000.1:1797900000000.2:${1_300_000_000 + i}","keep":"a git checkout with no remote","at":1797900000000}`);
	}
	writeFileSync(join(dir, "cache.json"), `{"format":3,"records":{},"seen":{},"short":{},"mentions":{},"keeps":[],"verdicts":{${rows.join(",")}}}`);
	const out = JSON.parse(execFileSync(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir], { encoding: "utf8" }));
	assert.equal(out.verdicts, VERDICTS);
	assert.ok(out.growthMb <= BUDGET_MB, `reading the cache lifted the highest memory by ${out.growthMb} MB (budget ${BUDGET_MB})`);
});
