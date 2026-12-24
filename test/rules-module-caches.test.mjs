// The module-caches rule: a hash-named folder (with a node_modules inside) in a listed module cache folder goes when no
// repository links to it, no lockfile hash names it and no process uses it; each of those keeps it. Nothing listed, no
// repository visited, or a link as the listed folder, finds nothing.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import rule from "../src/rules/module-caches.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";
import { fill, makeRepo } from "./_lib/rebuildables-fixtures.mjs";

await useRegistry();

function scene() {
	const repo = makeRepo();
	const listed = realpathSync(mkdtempSync(join(tmpdir(), "rules-module-caches-")));
	const cache = (name) => {
		fill(join(listed, name, "node_modules"));
		return join(listed, name);
	};
	return { repo, listed, cache };
}
const marks = (s) => ({ ...rule.marks, moduleCacheDirs: s.listed });
const run = async (s, look = quietLook(), ctx = s.repo.ctx()) => reasons(await sweep({ ...rule, find: (c) => rule.find(c, marks(s)) }, ctx, look));

test("module-caches: an unused hash-named cache goes", async () => {
	const s = scene();
	const gone = s.cache("dddddddd33333333");
	assert.equal((await run(s))[gone], "remove");
});

test("module-caches: a cache a worktree's node_modules links to stays", async () => {
	const s = scene();
	const linked = s.cache("abcdef0123456789");
	symlinkSync(join(linked, "node_modules"), join(s.repo.addWt("links"), "node_modules"));
	assert.equal((await run(s))[linked], "a repository links to it");
});

test("module-caches: a cache a lockfile hash names stays", async () => {
	const s = scene();
	const hash = createHash("sha256").update(readFileSync(join(s.repo.repo, "package-lock.json"))).digest("hex").slice(0, 16);
	const named = s.cache(hash);
	assert.equal((await run(s))[named], "a repository's lockfile hash needs it");
});

test("module-caches: a cache in use stays", async () => {
	const s = scene();
	const busy = s.cache("bbbbbbbb11111111");
	const open = s.cache("cccccccc22222222");
	const v = await run(s, quietLook({ cwds: [busy], openPaths: [join(open, "node_modules", "pkg", "index.js")] }));
	assert.equal(v[busy], "in use, or an install runs in it");
	assert.equal(v[open], "in use, or an install runs in it");
});

test("module-caches: with the lists unread, nothing goes", async () => {
	const s = scene();
	const c = s.cache("eeeeeeee44444444");
	const v = await run(s, quietLook({ openPaths: undefined }));
	assert.notEqual(v[c], "remove");
});

test("module-caches: a name that is no hash, a folder with no node_modules, nothing listed, no repository, and a linked listed folder find nothing", async () => {
	const s = scene();
	s.cache("not-a-hash");
	mkdirSync(join(s.listed, "ffffffff55555555"));
	assert.deepEqual(await rule.find(s.repo.ctx(), marks(s)), []);
	s.cache("dddddddd33333333");
	assert.deepEqual(await rule.find(s.repo.ctx(), { moduleCacheDirs: "" }), []);
	assert.deepEqual(await rule.find({ repos: [] }, marks(s)), []);
	const link = join(realpathSync(mkdtempSync(join(tmpdir(), "rules-module-caches-"))), "listed");
	symlinkSync(s.listed, link);
	assert.deepEqual(await rule.find(s.repo.ctx(), { moduleCacheDirs: link }), []);
});
