// The worktrees rule: every keep reason keeps its worktree while a twin goes, what lets one go (its session over, or
// no owner and the idle days), the verdict cache, and a registry that cannot be read. Real files and real git (a bare
// repository stands in for the live remote); only the process lists are handed in. The clock is set past the idle
// days that anything nothing can prove either way waits for.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { RULES_DIR, loadRules } from "../src/rules.mjs";
import { JUDGE_KINDS } from "../src/judge.mjs";
import worktrees from "../src/rules/worktrees.mjs";
import { git } from "./_lib/git.mjs";
import { base, ctxOf, goes, judged, keptReason, lookOf, register, scene } from "./_lib/worktrees-scene.mjs";

register([worktrees]);
const ruleJudged = (fx, look, opts = {}) => judged(worktrees, ctxOf(fx, opts.ctx), look, opts);

test("worktrees: the rule loads, judges the worktree kind and is named by shape", async () => {
	const { rules, refused } = await loadRules(RULES_DIR, JUDGE_KINDS);
	assert.deepEqual(refused.filter((r) => /worktrees|plain-copies|session-scratch/.test(r.file)), []);
	const rule = rules.find((r) => r.name === "worktrees");
	assert.equal(rule.judge, "worktree");
	assert.equal(rule.act, "remove");
	assert.equal("names" in rule, false);
});

test("proof-first: proven copies go, with no age limit in the rule", async () => {
	const fx = scene();
	const done = fx.wt("done");
	fx.writeRegistry();
	const v = await ruleJudged(fx, lookOf(fx));
	assert.ok(goes(v, done.path), keptReason(v, done.path));
	assert.match(v[done.path].remove, /clean, and the repository keeps its commits/);
});

const worktreeKeeps = (async () => {
	const fx = scene();
	const k = {};
	for (const n of ["registry", "live-session", "app-session", "locked", "cwd", "open-file", "changed", "untracked", "ignored", "nested-repo", "link-out", "dangling-link", "unreadable", "twin"]) k[n] = fx.wt(n);
	k.detached = fx.wt("detached", { detached: true });
	k["default-branch"] = fx.wt("default-branch", { branch: "main" });
	fx.list("registry", k.registry.path);
	fx.writeRegistry();
	fx.session(k["app-session"].path, false);
	git(fx.repo, "worktree", "lock", k.locked.path);
	writeFileSync(join(k.changed.path, "a.txt"), "changed\n");
	writeFileSync(join(k.untracked.path, "new.txt"), "new\n");
	writeFileSync(join(k.ignored.path, "notes.log"), "keep me\n");
	// Inside an ignored cache folder, where the status scan does not look.
	mkdirSync(join(k["nested-repo"].path, "node_modules", "dep"), { recursive: true });
	git(join(k["nested-repo"].path, "node_modules", "dep"), "init", "-q");
	mkdirSync(join(k["link-out"].path, "node_modules"), { recursive: true });
	symlinkSync(fx.root, join(k["link-out"].path, "node_modules", "outside"));
	mkdirSync(join(k["dangling-link"].path, "node_modules"), { recursive: true });
	symlinkSync(join(fx.root, "nothing-here"), join(k["dangling-link"].path, "node_modules", "broken"));
	mkdirSync(join(k.unreadable.path, "node_modules", "locked-away"), { recursive: true });
	chmodSync(join(k.unreadable.path, "node_modules", "locked-away"), 0o000);
	const look = lookOf(fx, { cwds: [k.cwd.path], openPaths: [join(k["open-file"].path, "open-file.txt")], procs: [{ command: `claude --add-dir ${k["live-session"].path}` }] });
	return { fx, k, v: await ruleJudged(fx, look) };
})();

for (const [name, why] of [
	["registry", /registry/],
	["live-session", /live process names it/],
	["app-session", /unarchived app session/],
	["locked", /locked/],
	["cwd", /process is inside/],
	["open-file", /file open/],
	["detached", /no ref holds/],
	["default-branch", /default branch/],
	["changed", /uncommitted/],
	["untracked", /untracked/],
	["ignored", /ignored files/],
	["nested-repo", /nested repository/],
	["link-out", /link out/],
	["dangling-link", /link out/],
	["unreadable", /could not be checked/],
]) {
	test(`worktree-keep-reasons: ${name} keeps the worktree, its twin goes`, async () => {
		const { k, v } = await worktreeKeeps;
		assert.ok(existsSync(join(k[name].path, ".git")), `${name} removed`);
		assert.match(keptReason(v, k[name].path), why);
		assert.ok(goes(v, k.twin.path), keptReason(v, k.twin.path));
	});
}

test("worktree-keep-reasons: the main checkout is never a candidate", async () => {
	const { fx, v } = await worktreeKeeps;
	assert.equal(fx.repo in v, false);
});

test("worktree-keep-reasons: unreadable app session records keep every worktree", async () => {
	const fx = scene();
	const a = fx.wt("a");
	fx.writeRegistry();
	fx.session(a.path, true);
	writeFileSync(join(fx.sessions, "bad.json"), "{");
	const v = await ruleJudged(fx, lookOf(fx));
	assert.match(keptReason(v, a.path), /session records/);
});

test("worktree-keep-reasons: a process list that cannot be read keeps every worktree", async () => {
	const fx = scene();
	const a = fx.wt("a");
	fx.writeRegistry();
	for (const look of [{ cwds: null }, { openPaths: null }, { procs: null }]) {
		const v = await ruleJudged(fx, { ...lookOf(fx), ...look });
		assert.notEqual(v[a.path].keep, undefined, JSON.stringify(look));
	}
});

test("worktree-over-or-idle: an archived session's copy goes at once, an unowned one after the restart or idle days, pushed or not", async () => {
	const fx = scene();
	const archived = fx.wt("archived", { push: false });
	const unowned = fx.wt("unowned", { push: false });
	const unarchived = fx.wt("unarchived");
	fx.session(archived.path, true);
	fx.session(unarchived.path, false);
	fx.writeRegistry();
	const now = await ruleJudged(fx, lookOf(fx), { now: Date.now() });
	assert.ok(goes(now, archived.path), keptReason(now, archived.path));
	assert.match(keptReason(now, unowned.path), /changed since the last restart and within the idle days/);
	const later = await ruleJudged(fx, lookOf(fx, { lowSpace: true }));
	assert.ok(goes(later, unowned.path), keptReason(later, unowned.path));
	assert.match(keptReason(later, unarchived.path), /unarchived app session/, "a paused session's copy went");
});

test("worktree-asks-no-remote: untracked files stay under the low mark too, and no remote is asked", async () => {
	const fx = scene();
	const clean = fx.wt("clean");
	const untracked = fx.wt("untracked");
	writeFileSync(join(untracked.path, "new.txt"), "new\n");
	fx.writeRegistry();
	const log = [];
	const v = await ruleJudged(fx, lookOf(fx, { lowSpace: true }), { ctx: { log } });
	assert.ok(goes(v, clean.path) && !goes(v, untracked.path));
	assert.deepEqual(log.filter((argv) => argv.includes("ls-remote")), []);
});

test("worktree-verdict-cache: a kept dirty copy is not scanned again until its checkout changes", async () => {
	const { openCache } = await import("../src/cache.mjs");
	const fx = scene();
	const a = fx.wt("a");
	writeFileSync(join(a.path, "new.txt"), "new\n");
	fx.writeRegistry();
	const cache = openCache(join(fx.root, "verdicts"));
	const scans = async () => {
		const log = [];
		const v = await ruleJudged(fx, lookOf(fx), { ctx: { log, cache } });
		assert.equal(keptReason(v, a.path), "uncommitted or untracked files");
		return log.filter((argv) => argv.includes("status")).length;
	};
	assert.equal(await scans(), 1);
	assert.equal(await scans(), 0);
	git(a.path, "add", "new.txt");
	assert.equal(await scans(), 1);
});

test("branch-and-lock: a locked copy stays, the proven copy goes, and the rule asks git for no unlock or branch delete", async () => {
	const fx = scene();
	const done = fx.wt("done");
	const locked = fx.wt("locked");
	git(fx.repo, "worktree", "lock", locked.path);
	fx.writeRegistry();
	const log = [];
	const v = await ruleJudged(fx, lookOf(fx, { lowSpace: true }), { ctx: { log } });
	assert.ok(goes(v, done.path), keptReason(v, done.path));
	assert.match(keptReason(v, locked.path), /locked/);
	assert.deepEqual(log.filter((argv) => argv.includes("unlock") || argv.includes("-D") || argv.includes("--force")), []);
	assert.match(git(fx.repo, "worktree", "list", "--porcelain"), /\nlocked/);
});

test("registry: a missing registry, an unknown schema or an unreadable one turns the rule off", async () => {
	const fx = scene();
	const a = fx.wt("a");
	fx.writeRegistry();
	assert.ok(goes(await ruleJudged(fx, lookOf(fx)), a.path));
	assert.deepEqual(await worktrees.find(ctxOf(fx, { registryPath: "/nonexistent/git-worktrees.json" }), worktrees.marks), []);
	const unknown = join(fx.root, "reg.json");
	writeFileSync(unknown, JSON.stringify({ schemaVersion: 3, worktrees: {} }));
	assert.deepEqual(await worktrees.find(ctxOf(fx, { registryPath: unknown }), worktrees.marks), []);
	const broken = join(fx.root, "broken.json");
	writeFileSync(broken, "{");
	assert.deepEqual(await worktrees.find(ctxOf(fx, { registryPath: broken }), worktrees.marks), []);
	assert.deepEqual(await worktrees.find(ctxOf(fx, { registryPath: null }), worktrees.marks), []);
});

test("repo-roots: the same checks apply to repositories under repoRoots, which default to the known repositories' parent folders", async () => {
	assert.equal(worktrees.marks.repoRoots, "");
	const fx = scene();
	fx.writeRegistry();
	// A second repository the registry does not name, under a code folder.
	const codeRoot = join(fx.root, "code");
	const other = join(codeRoot, "group", "other");
	mkdirSync(other, { recursive: true });
	git(other, "init", "-q", "-b", "trunk");
	writeFileSync(join(other, "a.txt"), "a\n");
	git(other, "add", ".");
	git(other, "commit", "-q", "-m", "init");
	git(other, "remote", "add", "origin", fx.remote);
	const wtRoot = join(other, ".claude", "worktrees");
	mkdirSync(wtRoot, { recursive: true });
	const add = (name) => {
		const path = join(wtRoot, name);
		git(other, "worktree", "add", "-q", "-b", `other/${name}`, path, "trunk");
		writeFileSync(join(path, `${name}.txt`), name);
		git(path, "add", ".");
		git(path, "commit", "-q", "-m", name);
		return { path, branch: `other/${name}` };
	};
	const done = add("done");
	const dirty = add("dirty");
	writeFileSync(join(dirty.path, "new.txt"), "new");
	const locked = add("locked");
	git(other, "worktree", "lock", locked.path);
	// An empty list (the mark "none") turns the search off: a repository outside every root is not visited.
	const none = await ruleJudged(fx, lookOf(fx), { marks: { repoRoots: "none" } });
	assert.equal(done.path in none, false, "a repository outside every root was visited with no roots set");
	const linked = join(fx.root, "linked-code");
	symlinkSync(codeRoot, linked);
	const missing = join(fx.root, "missing-code");
	const v = await ruleJudged(fx, lookOf(fx), { marks: { repoRoots: [codeRoot, missing, linked].join(":") } });
	assert.ok(goes(v, done.path), keptReason(v, done.path));
	assert.match(keptReason(v, dirty.path), /untracked/);
	assert.match(keptReason(v, locked.path), /locked/);
	const { scanRepos } = await import("../src/worktrees-find.mjs");
	const scan = await scanRepos(ctxOf(fx), { repoRoots: [codeRoot, missing, linked].join(":") });
	assert.ok(scan.refused.some((x) => x.includes(missing)) && scan.refused.some((x) => x.includes(linked)), JSON.stringify(scan.refused));
	const off = await worktrees.find(ctxOf(fx, { registryPath: join(fx.root, "no-registry.json") }), { ...worktrees.marks, repoRoots: codeRoot });
	assert.deepEqual(off, []);
});

test("worktrees: a home that holds no repository path keeps it out of every search", async () => {
	const fx = scene();
	fx.writeRegistry();
	fx.wt("a");
	assert.deepEqual(await worktrees.find(ctxOf(fx, { home: base("other-home-") }), worktrees.marks), []);
});

test("one-scan: the worktrees and plain-copies rules of one walk share one scan of the repositories; the next walk scans again", async () => {
	const fx = scene();
	fx.writeRegistry();
	fx.wt("a");
	const { scanRepos } = await import("../src/worktrees-find.mjs");
	const ctx = ctxOf(fx);
	const one = scanRepos(ctx, worktrees.marks);
	assert.equal(scanRepos(ctx, { ...worktrees.marks }), one);
	assert.notEqual(scanRepos(ctx, { ...worktrees.marks, repoRoots: "none" }), one);
	assert.notEqual(scanRepos(ctxOf(fx), worktrees.marks), one);
	assert.equal((await one).ok, true);
});
