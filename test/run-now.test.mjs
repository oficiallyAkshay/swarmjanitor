// The one action of the API (src/run-now.mjs): a normal pass started now.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { RUN_REASON, createRunNow } from "../src/run-now.mjs";

/** An engine stand-in: `runSlow` starts a pass that runs until `end()`, as the engine's does (`slowSince` is set at once). */
function fakeEngine(verdict = "cool") {
	const passes = [];
	const engine = {
		state: { verdict, slowSince: null },
		runSlow: (reason) => {
			if (engine.state.slowSince !== null) return;
			engine.state.slowSince = Date.now();
			passes.push(reason);
		},
	};
	return { engine, passes, end: () => (engine.state.slowSince = null) };
}

test("run-now: one start makes one normal pass, under its own reason", () => {
	const { engine, passes } = fakeEngine();
	const run = createRunNow({ engine });
	assert.equal(run.ask(), "started");
	assert.deepEqual(passes, [RUN_REASON]);
});

test("run-now: two starts at once make one pass, and the second says a pass runs", async () => {
	const { engine, passes, end } = fakeEngine();
	const run = createRunNow({ engine });
	const answers = await Promise.all([run.ask(), run.ask()].map((a) => Promise.resolve(a)));
	assert.deepEqual(answers, ["started", "running"]);
	assert.equal(passes.length, 1);
	// Once the pass is over a new start makes a new pass.
	end();
	assert.equal(run.ask(), "started");
	assert.equal(passes.length, 2);
});

test("run-now: a hot Mac starts nothing and says it waits; the pass starts once, when the Mac is cool", () => {
	const { engine, passes } = fakeEngine("hot");
	const run = createRunNow({ engine });
	assert.deepEqual([run.ask(), run.ask()], ["waits", "waits"]);
	assert.deepEqual(passes, []);
	run.verdict("hot");
	assert.deepEqual(passes, []);
	engine.state.verdict = "cool";
	run.verdict("cool");
	run.verdict("cool");
	assert.deepEqual(passes, [RUN_REASON]);
	assert.equal(run.waiting, false);
});

test("run-now: a pass that runs answers before the heat does", () => {
	const { engine, passes } = fakeEngine();
	const run = createRunNow({ engine });
	run.ask();
	engine.state.verdict = "hot";
	assert.equal(run.ask(), "running");
	assert.equal(passes.length, 1);
});
