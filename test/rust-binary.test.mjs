// The Rust engine is in preview: the Node engine neither reads nor starts its binary, so it works the same with the
// binary built or missing. Only src/setup.mjs (the build and its own launchd job) may name it.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { probePath } from "../src/probe.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const binary = join(root, "rust/target/release/swarmjanitor-rs");

const files = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)]));

test("no Node source but the setup file names the Rust binary or its folder", () => {
	for (const file of [...files(join(root, "src")), ...files(join(root, "bin"))]) {
		if (file === join(root, "src/setup.mjs")) continue;
		const text = readFileSync(file, "utf8");
		assert.ok(!/swarmjanitor-rs|rust\/target/.test(text), `${file} names the Rust binary`);
	}
});

test("the engine finds the same probe with the Rust binary there and missing", () => {
	const answer = () => JSON.stringify(probePath({}, (p) => existsSync(p)));
	try {
		const missing = answer();
		mkdirSync(join(root, "rust/target/release"), { recursive: true });
		writeFileSync(binary, "#!/bin/sh\nexit 1\n", { mode: 0o755 });
		assert.equal(answer(), missing);
	} finally {
		rmSync(binary, { force: true });
	}
});
