// The space an act line reports is the folder's listed size (src/act.mjs `logAct`). On a Mac, a folder of cloned
// files (APFS `cp -c`) lists each clone in full while the disk gets back only the blocks no other file shares. This
// check runs on the real disk, so it runs only on a Mac; the Linux disk cannot make a cloned file.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { folderPrint, removeFolder } from "../src/act.mjs";
import { diskSpace, duBytes } from "../src/platform/darwin.mjs";

const MB = 1024 * 1024;
const SIZE = 64 * MB;
const CLONES = 4;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** The free bytes once they stop moving: two readings 500 ms apart agree to within 4 MB, else null. */
async function settledFree() {
	for (let i = 0; i < 20; i++) {
		const a = diskSpace().freeBytes;
		await sleep(500);
		const b = diskSpace().freeBytes;
		if (Math.abs(a - b) < 4 * MB) return b;
	}
	return null;
}

test("a folder of cloned files lists its full size, and the disk gets back only the blocks nothing else shares", { skip: process.platform !== "darwin" && "needs APFS clones" }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "clone-free-"));
	t.after(() => rmSync(root, { recursive: true, force: true }));
	const keep = join(root, "keep");
	const gone = join(root, "gone");
	mkdirSync(keep);
	mkdirSync(gone);
	// One file made of random bytes (they cannot compress), cloned into the folder that goes; the original stays.
	writeFileSync(join(keep, "original"), execFileSync("head", ["-c", String(SIZE), "/dev/urandom"], { maxBuffer: 2 * SIZE }));
	for (let i = 0; i < CLONES; i++) execFileSync("cp", ["-c", join(keep, "original"), join(gone, `clone${i}`)]);
	execFileSync("sync");

	const before = await settledFree();
	if (before === null) return t.skip("the disk is too busy to read a free-space change");
	const result = await removeFolder({ path: gone, check: async () => ({}) }, folderPrint(gone), { size: duBytes });
	assert.equal(result.removed, true);
	// The act line's figure is the listed size: every clone counted in full.
	assert.ok(result.bytes >= CLONES * SIZE, `listed ${result.bytes / MB} MB`);
	execFileSync("sync");
	const after = await settledFree();
	if (after === null) return t.skip("the disk is too busy to read a free-space change");
	// The disk gets back none of the shared blocks: far less than the listed size.
	assert.ok(after - before < result.bytes / 2, `the disk gained ${(after - before) / MB} MB of the ${result.bytes / MB} MB listed`);
});
