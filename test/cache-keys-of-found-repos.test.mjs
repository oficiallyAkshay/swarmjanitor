import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { findCodeRepos, plainCopies } from "../src/worktrees-find.mjs";

// The Node engine keys a verdict by the path of an item a rule finds (a linked worktree, a plain copy, a scratch
// folder), never by the path of a repository's own checkout. A harness that asks the cache about the checkouts
// `findCodeRepos` found reads "cached 0" however full the cache is.
test("a repository the finder found is never an item the engine caches a verdict for", async () => {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "sj-keys-")));
	mkdirSync(join(root, "repoA", ".git"), { recursive: true });
	mkdirSync(join(root, "copyB"), { recursive: true });
	const { found, plain } = findCodeRepos([root]);
	assert.deepEqual(found, [join(root, "repoA")]);
	assert.deepEqual(plain, [join(root, "copyB")]);
	// The checkout is known, so it is no copy of itself; the plain folder is judged only if it copies a known repo.
	const scan = { repos: [], codeRepos: found.map((p) => ({ realRepo: p })), plain: [join(root, "repoA")], execImpl: null };
	assert.deepEqual(await plainCopies(scan, { idleDays: 1 }), []);
});
