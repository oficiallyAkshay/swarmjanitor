// The going test of the engine-memory group: its own file keeps its own time cap (see engine-memory.test.mjs).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { test } from "node:test";
import { BUDGET_MB, GOING, goingWalk } from "./_lib/engine-memory.mjs";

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
