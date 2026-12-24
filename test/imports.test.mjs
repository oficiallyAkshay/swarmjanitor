import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { readLaunchdPids } from "../src/virama.mjs";

const SRC = new URL("../src", import.meta.url).pathname;
const modules = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? modules(join(dir, e.name)) : e.name.endsWith(".mjs") ? [join(dir, e.name)] : []));

test("imports: every module under src loads, so a removed export something still uses fails here", async () => {
	const files = modules(SRC);
	assert.ok(files.length > 40);
	for (const f of files) await import(pathToFileURL(f).href);
});

test("imports: readLaunchdPids reads launchctl list through the one parser and drops a line with no label", async () => {
	const out = "PID\tStatus\tLabel\n123\t0\tcom.example.job\n-\t0\tcom.example.idle\n5\tgarbage\n";
	assert.deepEqual([...(await readLaunchdPids(async () => out))], [123]);
});
