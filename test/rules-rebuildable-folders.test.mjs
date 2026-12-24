// The rebuildable-folders rule: a node_modules or Swift .build folder in a linked worktree that git ignores goes when
// the worktree holds no unfinished work, nothing uses it and the package files are committed and unchanged; a folder
// in use, with unsaved work, with a changed or missing lockfile, an unowned one on a disk with room, and an idle
// node_modules (the idle-node-modules rule's) stay.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { appendFileSync, existsSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import rule from "../src/rules/rebuildable-folders.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";
import { fill, makeRepo } from "./_lib/rebuildables-fixtures.mjs";

await useRegistry();

const NOT_IDLE = { bootMs: 0 };
const run = async (repo, ctx = NOT_IDLE, look = quietLook()) => reasons(await sweep(rule, repo.ctx(ctx), look));
function scene(...names) {
	const repo = makeRepo();
	const wts = names.map((n) => {
		const p = repo.addWt(n);
		fill(join(p, "node_modules"));
		return p;
	});
	return { repo, wts, nm: (p) => join(p, "node_modules") };
}

test("rebuildable-folders: a clean, owned worktree with a committed lockfile loses node_modules; unsaved work and a changed lockfile keep it", async () => {
	const s = scene("clean", "dirty", "lock");
	const [clean, dirty, lock] = s.wts;
	writeFileSync(join(dirty, "draft.txt"), "unsaved\n");
	appendFileSync(join(lock, "package-lock.json"), "\n");
	const v = await run(s.repo);
	assert.equal(v[s.nm(clean)], "remove");
	assert.equal(v[s.nm(dirty)], "unfinished: local changes");
	assert.equal(v[s.nm(lock)], "unfinished: local changes");
	assert.ok(existsSync(join(dirty, "draft.txt")));
});

test("rebuildable-folders: a folder in use stays", async () => {
	const s = scene("busy", "open");
	const v = await run(s.repo, NOT_IDLE, quietLook({ cwds: [s.wts[0]], openPaths: [join(s.wts[1], "a.js")] }));
	assert.equal(v[s.nm(s.wts[0])], "in use");
	assert.equal(v[s.nm(s.wts[1])], "in use");
});

test("rebuildable-folders: a worktree the app does not own stays while space is not low, and goes when it is low", async () => {
	const s = scene("stray");
	const unowned = { ...NOT_IDLE, listedPaths: [] };
	const roomy = reasons(await sweep(rule, { ...s.repo.ctx(), ...unowned, listedPaths: [] }, quietLook({ lowSpace: false })));
	assert.equal(roomy[s.nm(s.wts[0])], "no owner and space is not low");
	const low = reasons(await sweep(rule, { ...s.repo.ctx(), listedPaths: [], ...NOT_IDLE }, quietLook({ lowSpace: true })));
	assert.equal(low[s.nm(s.wts[0])], "remove");
});

test("rebuildable-folders: a lockfile that is not committed keeps node_modules", async () => {
	const s = scene("nolock");
	rmSync(join(s.wts[0], "package-lock.json"));
	const v = await run(s.repo);
	assert.notEqual(v[s.nm(s.wts[0])], "remove");
});

test("rebuildable-folders: an idle checkout's node_modules is idle-node-modules's, not this rule's", async () => {
	const s = scene("idle");
	const v = await run(s.repo, { bootMs: Date.now() + 60_000 });
	assert.equal(v[s.nm(s.wts[0])], "idle: idle-node-modules decides it");
});

test("rebuildable-folders: the main checkout is never found", async () => {
	const s = scene("main-only");
	const found = await rule.find(s.repo.ctx(NOT_IDLE), rule.marks);
	assert.ok(found.every((c) => c.wt !== s.repo.repo));
});
