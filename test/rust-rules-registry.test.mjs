// The Rust engine holds the rule registry's data in rust/src/rules-registry.json. It must equal what the Node
// registry loads, so a rule file that changes without it fails here.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { loadRules } from "../src/rules.mjs";

test("rust/src/rules-registry.json equals the rules src/rules.mjs loads", async () => {
	const { rules, refused } = await loadRules();
	assert.deepEqual(refused, []);
	const now = rules.map((r) => ({ name: r.name, subject: r.subject, owner: r.owner ?? null, judge: r.judge ?? null, on: r.on, marks: r.marks }));
	const held = JSON.parse(readFileSync(new URL("../rust/src/rules-registry.json", import.meta.url), "utf8"));
	assert.deepEqual(held, now);
	// the key order of the marks is part of the look print
	assert.deepEqual(held.map((r) => Object.keys(r.marks)), now.map((r) => Object.keys(r.marks)));
});
