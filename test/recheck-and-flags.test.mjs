/**
 * test/recheck-and-flags.test.mjs — two ways a real apply removed nothing:
 * the check before a delete passes no cache and must still judge (not throw),
 * and a folder the system forbids unlinking stays kept, not counted as an error.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { cleanCopy, inspect, systemProtected, systemProtectedMany } from "../src/judge.mjs";

const execFileP = promisify(execFile);

test("cleanCopy: with no cache (the check before a delete) a clean copy judges clean, no throw", async () => {
	const dir = realpathSync(mkdtempSync(join(tmpdir(), "tp-recheck-")));
	try {
		execFileSync("git", ["-C", dir, "init", "-q"]);
		const why = await cleanCopy({ path: dir, execImpl: execFileP, cache: undefined, now: Date.now() });
		assert.equal(why, null);
		writeFileSync(join(dir, "f"), "x");
		assert.match(String(await cleanCopy({ path: dir, execImpl: execFileP, cache: undefined, now: Date.now() })), /uncommitted/);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

test("inspect: a folder with file flags that forbid removal is kept", { skip: process.platform !== "darwin" }, () => {
	const dir = realpathSync(mkdtempSync(join(tmpdir(), "tp-flags-")));
	const sub = join(dir, "daemon");
	mkdirSync(sub);
	try {
		assert.equal(systemProtected(sub), false);
		execFileSync("/usr/bin/chflags", ["uchg", sub]);
		assert.equal(systemProtected(sub), true);
		assert.equal(inspect(sub, Number.POSITIVE_INFINITY, process.getuid()).keep, "the system protects it from removal");
	} finally {
		execFileSync("/usr/bin/chflags", ["nouchg", sub]);
		rmSync(dir, { recursive: true, force: true });
	}
});

test("systemProtectedMany: one find answers for many entries, and a chunk it cannot read is left out", { skip: process.platform !== "darwin" }, () => {
	const dir = realpathSync(mkdtempSync(join(tmpdir(), "tp-flags-many-")));
	const [held, free, file] = ["held", "free", "file"].map((n) => join(dir, n));
	mkdirSync(join(held, "deep"), { recursive: true });
	mkdirSync(free);
	writeFileSync(file, "x");
	const locked = join(held, "deep", "f");
	writeFileSync(locked, "x");
	execFileSync("/usr/bin/chflags", ["uchg", locked]);
	try {
		assert.deepEqual(Object.fromEntries(systemProtectedMany([held, free, file], 2)), { [held]: true, [free]: false, [file]: false });
		// The first chunk names a path that is gone: its entries are asked alone; the second chunk still answers.
		assert.deepEqual([...systemProtectedMany([join(dir, "gone"), free, held], 2)], [[held, true]]);
		assert.equal(inspect(free, Number.POSITIVE_INFINITY, process.getuid(), new Map([[free, true]])).keep, "the system protects it from removal");
	} finally {
		execFileSync("/usr/bin/chflags", ["nouchg", locked]);
		rmSync(dir, { recursive: true, force: true });
	}
});

test("systemProtectedMany: a flagged path deep inside marks its entry, and a chunk whose find fails is left out", () => {
	const find = (part) => {
		if (part.includes("/x/gone")) throw new Error("find could not read every entry");
		return part.includes("/x/held") ? "/x/held/deep/f\0/elsewhere/f\0" : "";
	};
	assert.deepEqual(Object.fromEntries(systemProtectedMany(["/x/held", "/x/free", "/x/file"], 2, find)), { "/x/held": true, "/x/free": false, "/x/file": false });
	assert.deepEqual([...systemProtectedMany(["/x/gone", "/x/free", "/x/held"], 2, find)], [["/x/held", true]]);
});
