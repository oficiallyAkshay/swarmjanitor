import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { RULES_DIR, loadRules } from "../src/rules.mjs";
import { lookPrint } from "../src/slow.mjs";

const src = readFileSync(new URL("../rust/src/rules.rs", import.meta.url), "utf8");

/** The rows of FOLDER_RULES in rust/src/rules.rs, read as the rules print Node makes. */
function rustRows() {
	const body = src.slice(src.indexOf("pub const FOLDER_RULES"), src.indexOf("];", src.indexOf("pub const FOLDER_RULES")));
	const rows = [];
	for (const m of body.matchAll(/\(\s*"([^"]+)",\s*(true|false),\s*"([^"]+)",\s*(None|Some\("[^"]+"\)),\s*&\[([^\]]*)\]\s*,?\s*\)/g)) {
		const marks = {};
		for (const k of m[5].matchAll(/\("([^"]+)",\s*Mark::(Num|Bool|Str)\(([^)]*)\)\)/g)) {
			marks[k[1]] = k[2] === "Num" ? Number(k[3]) : k[2] === "Bool" ? k[3] === "true" : JSON.parse(k[3]);
		}
		rows.push([m[1], m[2] === "true", m[3], m[4] === "None" ? null : m[4].slice(6, -2), marks]);
	}
	return rows;
}

test("the Rust rules table holds the defaults of every folder rule, in the registry's order", async () => {
	const { rules } = await loadRules(RULES_DIR, []);
	const node = rules.filter((r) => r.subject === "folder").map((r) => [r.name, r.on, r.owner ?? null, r.judge ?? null, r.marks ?? null]);
	assert.ok(node.length > 10);
	assert.deepEqual(rustRows(), node);
});

test("the Rust test's expected print is what lookPrint gives for the default rules", async () => {
	const { rules } = await loadRules(RULES_DIR, []);
	const rp = rules.filter((r) => r.subject === "folder").map((r) => [r.name, r.on, r.owner ?? null, r.judge ?? null, r.marks ?? null]);
	const want = /NODE_DEFAULT_PRINT: &str = "([^"]+)"/.exec(src)[1];
	assert.equal(lookPrint({ owners: [], procs: [] }, [rp, 177000]), want);
});
