// The swarmjanitor command: its version on macOS, the refusal and exit 78 on any other system.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const run = (system) => spawnSync(process.execPath, [BIN], { encoding: "utf8", timeout: 30_000, env: { ...process.env, SWARMJANITOR_PLATFORM: system } });

test("cli-name: the package and its command are named swarmjanitor", () => {
	assert.equal(pkg.name, "swarmjanitor");
	assert.deepEqual(Object.keys(pkg.bin), ["swarmjanitor"]);
});

test("cli-version: on macOS the command prints its name and version", () => {
	const r = run("darwin");
	assert.equal(r.status, 0, r.stderr);
	assert.equal(r.stdout, `swarmjanitor ${pkg.version}\n`);
});

test("cli-refusal: on a system with no part the command prints the refusal and exits 78", () => {
	const r = run("linux");
	assert.equal(r.status, 78);
	assert.equal(r.stdout, "");
	assert.equal(r.stderr, "swarmjanitor: not supported on linux yet\n");
});
