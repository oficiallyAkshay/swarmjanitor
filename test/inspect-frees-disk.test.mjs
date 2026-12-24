// The bytes a folder's walk counts are the bytes its removal frees on the disk: free space read before and after
// removing the folder moves by what the walk counted, within 10 percent. A file that keeps a name outside the folder
// is counted nothing and frees nothing. A clone-sharing disk (a Mac's APFS) cannot be made here; see the ticket.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { linkSync, mkdirSync, mkdtempSync, rmSync, statfsSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { inspect } from "../src/judge.mjs";

const blob = Buffer.alloc(1024 * 1024, 7);

test("inspect: the counted bytes match the free space a removal gives back, within 10 percent", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-frees-"));
	try {
		const free = () => {
			const s = statfsSync(root);
			return s.bavail * s.bsize;
		};
		const tree = join(root, "tree");
		mkdirSync(tree);
		for (let i = 0; i < 40; i++) writeFileSync(join(tree, `f${i}`), blob);
		writeFileSync(join(tree, "a"), blob);
		linkSync(join(tree, "a"), join(tree, "b"));
		writeFileSync(join(tree, "sparse"), "");
		truncateSync(join(tree, "sparse"), 50 * 1024 * 1024);
		mkdirSync(join(root, "outside"));
		writeFileSync(join(root, "outside", "x"), Buffer.alloc(10 * 1024 * 1024, 3));
		linkSync(join(root, "outside", "x"), join(tree, "x"));
		execFileSync("sync");
		const counted = inspect(tree, Number.POSITIVE_INFINITY, process.getuid(), false).bytes;
		const before = free();
		rmSync(tree, { recursive: true });
		execFileSync("sync");
		const freed = free() - before;
		assert.ok(counted >= 41 * blob.length, `counted ${counted}`);
		assert.ok(Math.abs(counted - freed) <= freed * 0.1, `counted ${counted} bytes, the disk gave back ${freed}`);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
