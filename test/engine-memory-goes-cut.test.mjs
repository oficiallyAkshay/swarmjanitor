// The cut test of the engine-memory group: its own file keeps its own time cap (see engine-memory.test.mjs).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { test } from "node:test";
import { GOING_MAX } from "../src/slow.mjs";
import { GOING, goingWalk } from "./_lib/engine-memory.mjs";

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
