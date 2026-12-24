import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { listDir } from "../src/walk.mjs";

test("listDir lists names, entries, and gives [] for a missing folder", () => {
	const d = mkdtempSync(join(tmpdir(), "walk-"));
	mkdirSync(join(d, "sub"));
	writeFileSync(join(d, "f.txt"), "x");
	assert.deepEqual(listDir(d).sort(), ["f.txt", "sub"]);
	assert.deepEqual(listDir(d, { types: true }).filter((e) => e.isDirectory()).map((e) => e.name), ["sub"]);
	assert.deepEqual(listDir(join(d, "none")), []);
	assert.deepEqual(listDir(join(d, "f.txt"), { types: true }), []);
});

test("rebuildables.mjs reads folders through the walker, with no direct readdirSync", () => {
	const src = readFileSync(new URL("../src/rebuildables.mjs", import.meta.url), "utf8");
	assert.doesNotMatch(src, /readdirSync/);
	assert.match(src, /from "\.\/walk\.mjs"/);
});
