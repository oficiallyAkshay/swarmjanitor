// The engine's entry modules load: a name one module imports from another that does not export it stops the engine
// before it writes a line, so its log goes stale and the proof of the freed space cannot be read.
import assert from "node:assert/strict";
import { test } from "node:test";

for (const file of ["../src/daemon.mjs", "../src/api.mjs", "../src/status.mjs", "../src/report.mjs"]) {
	test(`${file.slice(7)} loads with every imported name exported`, async () => {
		await assert.doesNotReject(import(file));
	});
}

test("the API reads the state list and the report file name from their modules", async () => {
	const { STATES } = await import("../src/status.mjs");
	const { reportFile } = await import("../src/report.mjs");
	assert.deepEqual(STATES, ["clearable", "backstop", "never", "kept"]);
	assert.equal(typeof reportFile, "function");
});
