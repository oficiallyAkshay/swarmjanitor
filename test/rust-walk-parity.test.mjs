/**
 * The Rust walk (rust/src/find.rs) finds the same candidates as Node's findCodeRepos, over a tree of 50,000 folders.
 * Both sides build the same tree (the layout below is copied in rust/tests/walk_port.rs) and both compare their answer
 * to rust/tests/fixtures/walk-50k.json, so the two engines are held to one answer. Run with UPDATE=1 to rewrite it.
 */
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { test } from "node:test";
import { findCodeRepos } from "../src/worktrees-find.mjs";

const GOLDEN = new URL("../rust/tests/fixtures/walk-50k.json", import.meta.url);

/** Builds the layout and returns how many folders it made (the root counts). */
export function buildTree(root) {
	let n = 1;
	const dir = (p) => (mkdirSync(p), n++);
	for (let g = 0; g < 100; g++) {
		const gp = join(root, `g${String(g).padStart(3, "0")}`);
		dir(gp);
		if (g % 10 === 3) dir(join(gp, ".git"));
		if (g % 10 === 7) writeFileSync(join(gp, ".git"), "gitdir: /nowhere\n");
		for (let p = 0; p < 4; p++) {
			const pp = join(gp, `p${p}`);
			dir(pp);
			if (p === 0) dir(join(pp, ".git"));
			if (p === 1) writeFileSync(join(pp, ".git"), "gitdir: /nowhere\n");
		}
		dir(join(gp, "node_modules"));
		dir(join(gp, ".dot"));
		const bulk = join(gp, "bulk");
		dir(bulk);
		const k = 490 + (g === 99 ? 89 : 0);
		for (let i = 0; i < k; i++) dir(join(bulk, `c${i}`));
	}
	return n;
}

test("Node and Rust find the same candidates over 50,000 folders", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-parity-"));
	try {
		assert.equal(buildTree(root), 50_000);
		const r = findCodeRepos([root]);
		const rel = (l) => l.map((p) => relative(root, p)).sort();
		const got = { found: rel(r.found), plain: rel(r.plain), refused: r.refused };
		if (process.env.UPDATE) writeFileSync(GOLDEN, `${JSON.stringify(got, null, 1)}\n`);
		assert.deepEqual(got, JSON.parse(readFileSync(GOLDEN, "utf8")));
		assert.ok(got.found.length > 90 && got.plain.length > 90);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
