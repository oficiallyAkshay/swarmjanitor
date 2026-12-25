// The recorded readings (test/cases/heat/readings.json): the Node engine's watch, cpu spells and memory spells give
// the lines recorded there, which the Rust engine must give too (rust/tests/heat_cases.rs).

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { loadHeatCases, runHeatCase } from "./_lib/heat-cases.mjs";

const cases = loadHeatCases();

for (const c of cases) {
	test(`heat case: ${c.id}`, async () => {
		assert.deepEqual(await runHeatCase(c), c.expect);
	});
}

test("heat cases: ids are unique, and the cases hold a hot and a cool verdict, a cpu spell and a memory spell", () => {
	assert.equal(new Set(cases.map((c) => c.id)).size, cases.length);
	const lines = cases.flatMap((c) => c.expect.lines.map((l) => l.line));
	for (const v of ["hot", "cool"]) assert.ok(lines.some((l) => l.verdict === v), v);
	assert.ok(lines.some((l) => l.cpuSpell) && lines.some((l) => l.memorySpell));
});
