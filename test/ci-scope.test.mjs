import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { scope } from "../ops/ci-scope.mjs";

test("words and pictures take no Mac", () => {
	assert.equal(scope(["README.md", "AGENTS.md", "LICENSE", "docs/rust.md", "docs/rust-experiments/a.md", ".github/notes/scorecard.svg"]), "none");
	assert.equal(scope([]), "none");
});

test("Rust code, with or without its document, takes the Rust checks only", () => {
	assert.equal(scope(["rust/src/walk.rs"]), "rust");
	assert.equal(scope(["docs/rust.md", "rust/Cargo.lock", "rust/tests/fixtures/walk-50k.json"]), "rust");
});

test("everything else, and any path no rule names, takes every check", () => {
	for (const path of ["src/facts.json", "bin/swarmjanitor.mjs", "mac/Package.swift", "test/walk.test.mjs", "ops/ci-scope.mjs", "package.json", "docs/api/openapi.json", ".github/workflows/ci.yml", "scripts/new.md", "rusty/a.rs", "new-folder/a"]) {
		assert.equal(scope([path]), "all", path);
		assert.equal(scope(["rust/src/walk.rs", "README.md", path]), "all", path);
	}
});

test("the command reads NUL-separated paths, a path with a line break or quote included", () => {
	const run = (input) => spawnSync(process.execPath, [fileURLToPath(new URL("../ops/ci-scope.mjs", import.meta.url))], { input, encoding: "utf8" }).stdout;
	assert.equal(run("rust/src/a.rs\0docs/rust.md\0"), "rust\n");
	assert.equal(run("docs/a\nb.md\0src/\"x\".mjs\0"), "all\n");
	assert.equal(run(""), "none\n");
});
