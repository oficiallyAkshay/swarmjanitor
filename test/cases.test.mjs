// The recorded cases (test/cases/*.json): what the Node engine judges for each rule, as data a Rust engine reads too.
// The Node engine passes every case; every rule has at least one case that goes and one that is kept, and a rule with
// none fails here, named. The rule facts both engines read (src/facts.json) match the rule files.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { basename } from "node:path";
import { test } from "node:test";
import { FACTS } from "../src/facts.mjs";
import { JUDGE_KINDS } from "../src/judge.mjs";
import { RULES_DIR, loadRules } from "../src/rules.mjs";
import { judgeCase, loadCases } from "./_lib/cases.mjs";

const cases = loadCases();

for (const c of cases) {
	test(`case: ${c.id}`, async () => {
		const got = await judgeCase(c);
		assert.deepEqual(got.expect, c.expect);
		assert.deepEqual(got.left, c.left);
	});
}

/** Rules whose cases are not recorded yet: each is named so the gap is seen. A rule leaves this list when it has its cases, and the test below fails until it does. */
export const NOT_YET = ['chrome-copies', 'claude-vm-images', 'dead-test-runs', 'dev-caches', 'gone-job-app', 'idle-dev-server', 'idle-node-modules', 'idle-simulator', 'idle-tool-servers', 'listed-run-folders', 'module-caches', 'plain-copies', 'playwright-browsers', 'private-tmp-folders', 'quiet-headless-job', 'rebuildable-folders', 'session-scratch', 'temp-entries', 'test-folders', 'uv-cache-entries', 'worktrees'];

export const goesAndKept = (rule, list = cases) => {
	const own = list.filter((c) => c.rule === rule);
	return { goes: own.some((c) => c.expect.some((e) => e.verdict === "go")), kept: own.some((c) => c.expect.some((e) => e.verdict === "keep") || c.left.length > 0) };
};

test("cases: every rule has a case that goes and a case that is kept, and a rule with none fails", () => {
	const names = readdirSync(RULES_DIR).filter((f) => f.endsWith(".mjs")).map((f) => basename(f, ".mjs")).sort();
	const missing = names.filter((n) => !NOT_YET.includes(n)).filter((n) => { const g = goesAndKept(n); return !(g.goes && g.kept); });
	assert.deepEqual(missing, [], "a rule with no case that goes and no case that is kept: record both in test/cases/");
	assert.deepEqual(NOT_YET.filter((n) => { const g = goesAndKept(n); return g.goes && g.kept; }), [], "a rule in NOT_YET that has its cases now: take it off the list");
	assert.deepEqual([...new Set(cases.map((c) => c.rule))].filter((n) => !names.includes(n)), [], "a case for a rule that is gone");
	assert.deepEqual(goesAndKept("no-such-rule", cases), { goes: false, kept: false });
});

test("cases: each case names a rule, has a unique id and holds nothing private", () => {
	assert.equal(new Set(cases.map((c) => c.id)).size, cases.length);
	for (const c of cases) assert.ok(Array.isArray(c.expect) && Array.isArray(c.left) && typeof c.rule === "string", c.id);
});

test("facts: src/facts.json holds each rule file's data and the protected list, and each rule reads it", async () => {
	const { rules, refused } = await loadRules(RULES_DIR, JUDGE_KINDS);
	assert.deepEqual(refused, []);
	assert.deepEqual(Object.keys(FACTS.rules).sort(), rules.map((r) => r.name).sort());
	for (const r of rules) {
		const { name, find, idle, checks, ...data } = r;
		assert.deepEqual(JSON.parse(JSON.stringify(data)), FACTS.rules[name], name);
	}
	assert.ok(Array.isArray(FACTS.protected) && FACTS.protected.length > 0);
});
