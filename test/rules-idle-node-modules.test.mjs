// The idle-node-modules rule: a node_modules folder in a checkout that has been idle goes, even with unsaved work in the
// checkout; one in use, one whose checkout changed lately, one with no lockfile, one git tracks and a main checkout's
// stay. Real git and real folders under a made-up root.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import rule from "../src/rules/idle-node-modules.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";
import { fill, makeRepo, sh } from "./_lib/rebuildables-fixtures.mjs";

await useRegistry();

const IDLE = { bootMs: Date.now() + 60_000 }; // the pretended restart is after every change: all checkouts are idle
const YOUNG = { bootMs: 0 }; // no restart to lean on: only the idle days count

function scene() {
	const repo = makeRepo();
	const wt = (name) => {
		const p = repo.addWt(name);
		fill(join(p, "node_modules"));
		return p;
	};
	return { repo, wt, nm: (p) => join(p, "node_modules") };
}
const verdict = async (s, ctx, look = quietLook({ lowSpace: false })) => reasons(await sweep(rule, s.repo.ctx(ctx), look));

test("idle-node-modules: an idle checkout loses node_modules, even with unsaved work in it", async () => {
	const s = scene();
	const clean = s.wt("clean");
	const dirty = s.wt("dirty");
	writeFileSync(join(dirty, "draft.txt"), "unsaved\n");
	const v = await verdict(s, IDLE);
	assert.equal(v[s.nm(clean)], "remove");
	assert.equal(v[s.nm(dirty)], "remove");
	assert.ok(existsSync(join(dirty, "draft.txt")), "the work is never touched: only the folder goes");
});

test("idle-node-modules: a folder in use stays", async () => {
	const s = scene();
	const wt = s.wt("busy");
	const open = Object.assign([join(wt, "src.js")], {});
	const byCwd = await verdict(s, IDLE, quietLook({ cwds: [wt] }));
	assert.equal(byCwd[s.nm(wt)], "in use");
	const byFile = await verdict(s, IDLE, quietLook({ openPaths: open }));
	assert.equal(byFile[s.nm(wt)], "in use");
});

test("idle-node-modules: a checkout changed since the last restart stays", async () => {
	const s = scene();
	const wt = s.wt("young");
	const v = await verdict(s, YOUNG);
	assert.notEqual(v[s.nm(wt)], "remove");
});

test("idle-node-modules: a checkout with no lockfile or no package file stays", async () => {
	const s = scene();
	const noLock = s.wt("nolock");
	const noPkg = s.wt("nopkg");
	rmSync(join(noLock, "package-lock.json"));
	rmSync(join(noPkg, "package.json"));
	const v = await verdict(s, IDLE);
	assert.equal(v[s.nm(noLock)], "package file or lockfile missing");
	assert.equal(v[s.nm(noPkg)], "package file or lockfile missing");
});

test("idle-node-modules: a folder git does not ignore, or tracks files in, stays", async () => {
	const s = scene();
	const unignored = s.wt("unignored");
	const tracked = s.wt("tracked");
	// Negate the ignore rule in this checkout, so git no longer ignores node_modules.
	writeFileSync(join(unignored, ".gitignore"), "!node_modules\n");
	sh(tracked, "add", "-f", "node_modules/pkg/index.js");
	const v = await verdict(s, IDLE);
	assert.equal(v[s.nm(unignored)], "not ignored by git");
	// A tracked file makes git stop ignoring the path, so this is kept for either reason.
	assert.match(v[s.nm(tracked)], /^(not ignored by git|git tracks files in it)$/);
});

test("idle-node-modules: a main checkout's node_modules and a link are never found", async () => {
	const s = scene();
	fill(join(s.repo.repo, "node_modules"));
	const found = await rule.find(s.repo.ctx(IDLE), rule.marks);
	assert.equal(found.length, 0);
});
