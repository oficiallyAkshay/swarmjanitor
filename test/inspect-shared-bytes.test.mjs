// The bytes a folder's walk reports are the bytes its removal frees: a file whose other names live outside the
// folder stays on the disk, so it counts nothing; a file whose every name is inside counts once.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { linkSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { inspect } from "../src/judge.mjs";

const walk = (p) => inspect(p, Number.POSITIVE_INFINITY, process.getuid(), false);
const blob = Buffer.alloc(1024 * 1024, 7);

test("inspect: a file shared with a name outside the folder counts nothing, one with all names inside counts once", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-shared-"));
	try {
		const kept = join(root, "kept");
		const plain = join(root, "plain");
		const inner = join(root, "inner");
		const shared = join(root, "shared");
		for (const d of [kept, plain, inner, shared]) mkdirSync(d);
		writeFileSync(join(plain, "f"), blob);
		writeFileSync(join(inner, "a"), blob);
		linkSync(join(inner, "a"), join(inner, "b"));
		writeFileSync(join(kept, "f"), blob);
		linkSync(join(kept, "f"), join(shared, "f"));
		const base = walk(root.concat("/empty-none").replace("/empty-none", "") + "/plain").bytes;
		assert.ok(base >= blob.length);
		assert.ok(Math.abs(walk(inner).bytes - base) < 16384, "two names inside count the file once");
		assert.ok(walk(shared).bytes < blob.length, "a name whose twin stays outside frees nothing");
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
