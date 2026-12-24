// The test-folders rule: a <pid>-<name> folder in a listed test folder goes once its process is gone and nothing has a
// file open inside; one whose process runs, one with a file open, a link and an unlisted folder stay.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import rule from "../src/rules/test-folders.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";

await useRegistry();

const GONE = 4_000_001;
const dir = () => realpathSync(mkdtempSync(join(tmpdir(), "rules-test-folders-")));
const mk = (root, name) => {
	mkdirSync(join(root, name));
	writeFileSync(join(root, name, "f"), "x");
	return join(root, name);
};
const marks = (root) => ({ ...rule.marks, testDirs: root });
async function run(root, ctx, look = quietLook()) {
	return reasons(await sweep({ ...rule, find: (x) => rule.find(x, marks(root)) }, { alive: (p) => p === process.pid, ...ctx }, look));
}

test("test-folders: a folder of a gone process goes; one of a running process stays", async () => {
	const root = dir();
	const gone = mk(root, `${GONE}-run`);
	const live = mk(root, `${process.pid}-run`);
	const v = await run(root, {});
	assert.equal(v[gone], "remove");
	assert.match(v[live], /is running/);
});

test("test-folders: a folder with a file open inside stays", async () => {
	const root = dir();
	const gone = mk(root, `${GONE}-run`);
	const v = await run(root, {}, quietLook({ openPaths: [join(gone, "f")] }));
	assert.equal(v[gone], "a process has a file open inside");
});

test("test-folders: nothing is listed by default, so nothing is found", async () => {
	assert.deepEqual(rule.find({}, { testDirs: "" }), []);
});

test("test-folders: a name with no pid, and a link, are not removed", async () => {
	const root = dir();
	mk(root, "plain-run");
	const target = dir();
	symlinkSync(target, join(root, `${GONE}-link`));
	const v = await run(root, {});
	assert.equal(v[join(root, "plain-run")], undefined);
	assert.equal(v[join(root, `${GONE}-link`)], "a link");
});

test("test-folders: a listed folder that is a link or missing is not read", async () => {
	const real = dir();
	mk(real, `${GONE}-run`);
	const link = join(dir(), "listed");
	symlinkSync(real, link);
	assert.deepEqual(rule.find({}, { testDirs: link }), []);
	assert.deepEqual(rule.find({}, { testDirs: join(real, "missing") }), []);
	assert.deepEqual(rule.find({}, { testDirs: "relative/path" }), []);
});
