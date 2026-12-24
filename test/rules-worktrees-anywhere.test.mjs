// Linked worktrees outside `.claude/worktrees/`, and the plain copies beside a repository: what goes after the restart
// or the idle days, and every reason one stays. Real git with a bare repository as the live remote; the process lists
// are handed in. The clock is set ahead, so fixtures made now count as idle.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import plainCopies from "../src/rules/plain-copies.mjs";
import worktrees from "../src/rules/worktrees.mjs";
import { defaultRepoRoots } from "../src/worktrees-find.mjs";
import { git } from "./_lib/git.mjs";
import { DAY, LATER, ctxOf, goes, judged, keptReason, lookOf, register } from "./_lib/worktrees-scene.mjs";

register([worktrees, plainCopies]);

/** One repository under a code folder with a live remote and an empty `.claude/worktrees`; worktrees are made beside it. */
function scene() {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "anywhere-")));
	const code = join(root, "code");
	const repo = join(code, "repo");
	const remote = join(root, "remote.git");
	execFileSync("git", ["init", "-q", "--bare", "-b", "trunk", remote]);
	mkdirSync(repo, { recursive: true });
	git(repo, "init", "-q", "-b", "trunk");
	writeFileSync(join(repo, ".gitignore"), "node_modules/\n*.log\n");
	writeFileSync(join(repo, "a.txt"), "a\n");
	git(repo, "add", ".");
	git(repo, "commit", "-q", "-m", "init");
	git(repo, "remote", "add", "origin", remote);
	git(repo, "push", "-q", "origin", "trunk");
	mkdirSync(join(repo, ".claude", "worktrees"), { recursive: true });
	const sessions = join(root, "sessions");
	mkdirSync(sessions);
	mkdirSync(join(root, "history"));
	const fx = { root, code, repo, remote, sessions, history: join(root, "history"), registry: join(root, "git-worktrees.json") };
	fx.wt = (name, { push = true, detached = false } = {}) => {
		const path = join(root, `${name}-wt.noindex`, "x");
		if (detached) git(repo, "worktree", "add", "-q", "--detach", path, "trunk");
		else git(repo, "worktree", "add", "-q", "-b", name, path, "trunk");
		writeFileSync(join(path, `${name}.wt.txt`), `${name}\n`);
		git(path, "add", ".");
		git(path, "commit", "-q", "-m", name);
		if (push) git(path, "push", "-q", "origin", detached ? `HEAD:refs/heads/${name}` : name);
		return path;
	};
	fx.session = (cwd, isArchived) => writeFileSync(join(sessions, `local_${isArchived}.json`), JSON.stringify({ cwd, isArchived }));
	fx.writeRegistry = (entries = {}, baseRepo = repo) => {
		const worktrees = { pool: { name: "pool", path: join(repo, ".claude", "worktrees", "gone"), baseRepo }, ...entries };
		writeFileSync(fx.registry, JSON.stringify({ schemaVersion: 2, worktrees }));
	};
	fx.writeRegistry();
	return fx;
}

const run = (fx, look = lookOf(fx), opts = {}) => judged(worktrees, ctxOf(fx, opts.ctx), look, opts);
const branchExists = (repo, branch) => git(repo, "branch", "--list", branch) !== "";

test("worktrees-anywhere: an idle, clean, pushed worktree goes and its branch stays; a detached one goes too", async () => {
	const fx = scene();
	const named = fx.wt("named");
	const detached = fx.wt("detached", { detached: true });
	mkdirSync(join(named, "node_modules"));
	const v = await run(fx);
	assert.ok(goes(v, named), keptReason(v, named));
	assert.ok(goes(v, detached), keptReason(v, detached));
	assert.ok(branchExists(fx.repo, "named"));
	assert.ok(existsSync(join(fx.repo, "a.txt")), "the main checkout stays");
	assert.deepEqual(Object.keys(v).sort(), [detached, named].sort());
});

test("worktrees-anywhere: a worktree no session owns goes after the idle days, and not before", async () => {
	const fx = scene();
	const fresh = fx.wt("fresh");
	const early = await run(fx, lookOf(fx), { now: Date.now() });
	assert.match(keptReason(early, fresh), /changed since the last restart and within the idle days/);
	// One file deep inside, changed later than the rest.
	mkdirSync(join(fresh, "node_modules", "dep"), { recursive: true });
	writeFileSync(join(fresh, "node_modules", "dep", "f"), "x");
	const touched = new Date(LATER - DAY);
	utimesSync(join(fresh, "node_modules", "dep", "f"), touched, touched);
	const again = await run(fx);
	assert.match(keptReason(again, fresh), /changed since the last restart and within the idle days/);
	const longer = await run(fx, lookOf(fx), { now: LATER + 8 * DAY, marks: { idleDays: 30 } });
	assert.match(keptReason(longer, fresh), /changed since the last restart and within the idle days/);
	assert.ok(goes(await run(fx, lookOf(fx), { now: LATER + 8 * DAY }), fresh));
});

test("worktrees-anywhere: each keep reason keeps its worktree while the twin goes", async () => {
	const fx = scene();
	const k = {};
	for (const n of ["changed", "untracked", "ignored", "nested", "locked", "cwd", "open-file", "named-by-process", "session", "registry", "twin"]) k[n] = fx.wt(n);
	const unpushed = fx.wt("unpushed", { push: false });
	k["unpushed-detached"] = fx.wt("unpushed-detached", { push: false, detached: true });
	writeFileSync(join(k.changed, "a.txt"), "changed\n");
	writeFileSync(join(k.untracked, "new.txt"), "new\n");
	writeFileSync(join(k.ignored, "notes.log"), "keep\n");
	mkdirSync(join(k.nested, "node_modules", "dep"), { recursive: true });
	git(join(k.nested, "node_modules", "dep"), "init", "-q");
	git(fx.repo, "worktree", "lock", k.locked);
	fx.session(join(k.session, "sub"), false);
	fx.writeRegistry({ mine: { name: "mine", path: k.registry, baseRepo: fx.repo } });
	const look = lookOf(fx, { cwds: [k.cwd], openPaths: [join(k["open-file"], "a.txt")], procs: [{ command: `node ${k["named-by-process"]}/server.js` }], lowSpace: true });
	// Low space eases nothing here and forces nothing.
	const v = await run(fx, look);
	const why = {
		changed: /uncommitted/,
		untracked: /untracked/,
		ignored: /ignored files/,
		nested: /nested repository/,
		locked: /locked/,
		cwd: /process is inside/,
		"open-file": /file open/,
		"named-by-process": /names it/,
		session: /unarchived app session/,
		registry: /registry/,
		"unpushed-detached": /no ref holds/,
	};
	for (const [name, pattern] of Object.entries(why)) assert.match(keptReason(v, k[name]), pattern, name);
	assert.ok(goes(v, k.twin), keptReason(v, k.twin));
	assert.ok(goes(v, unpushed), "its branch stays in the repository, so no remote is needed");
	assert.ok(branchExists(fx.repo, "unpushed"));
});

test("worktrees-anywhere: an archived session's worktree goes with no idle wait", async () => {
	const fx = scene();
	const a = fx.wt("a");
	fx.session(a, true);
	const v = await run(fx, lookOf(fx), { now: Date.now() });
	assert.ok(goes(v, a), keptReason(v, a));
});

test("worktrees-anywhere: the main checkout is never judged, even when the registry names a linked worktree as the repository", async () => {
	const fx = scene();
	const base = fx.wt("base");
	mkdirSync(join(base, ".claude", "worktrees"), { recursive: true });
	fx.writeRegistry({}, base);
	const v = await run(fx);
	assert.equal(fx.repo in v, false, "the main checkout was judged");
	assert.equal(base in v, false, "the repository the registry names was judged");
	assert.ok(existsSync(join(fx.repo, "a.txt")) && existsSync(base));
});

test("worktrees-anywhere: with the setting off nothing outside .claude/worktrees is found; repoRoots reaches a repository the registry does not name", async () => {
	const fx = scene();
	const a = fx.wt("a");
	const found = (ctx, marks) => worktrees.find(ctxOf(fx, ctx), { ...worktrees.marks, ...marks });
	assert.deepEqual(await found({}, { worktreesAnywhere: false }), []);
	assert.deepEqual((await found({}, {})).map((c) => c.path), [a]);
	// The registry names another repository, so only repoRoots reaches this one.
	fx.writeRegistry({}, join(fx.root, "elsewhere"));
	assert.deepEqual(await found({}, { repoRoots: "none" }), []);
	const v = await run(fx, lookOf(fx), { marks: { repoRoots: fx.code } });
	assert.ok(goes(v, a), keptReason(v, a));
});

test("worktrees-anywhere: with no repoRoots setting, a checkout beside a known repository is found and judged", async () => {
	const fx = scene();
	// A second checkout of the same remote beside the known one, which the registry does not name.
	const other = join(fx.code, "other");
	git(fx.code, "clone", "-q", fx.remote, other);
	const wt = join(fx.root, "other-wt.noindex", "x");
	git(other, "worktree", "add", "-q", "-b", "beside", wt);
	writeFileSync(join(wt, "beside.txt"), "beside\n");
	git(wt, "add", ".");
	git(wt, "commit", "-q", "-m", "beside");
	git(wt, "push", "-q", "origin", "beside");
	const none = await run(fx, lookOf(fx), { marks: { repoRoots: "none" } });
	assert.equal(wt in none, false, "an empty roots list still searched");
	const v = await run(fx);
	assert.ok(goes(v, wt), keptReason(v, wt));
	assert.equal(other in v, false, "the checkout itself was judged");
	assert.ok(existsSync(join(other, "a.txt")), "the checkout itself stays");
});

test("plain-copies: a plain copy that matches a pushed commit and is idle goes; one changed file keeps it, with its reason", async () => {
	const fx = scene();
	const copy = (name) => {
		const dir = join(fx.code, name);
		mkdirSync(join(dir, "node_modules", "dep"), { recursive: true });
		writeFileSync(join(dir, "node_modules", "dep", "index.js"), "x\n");
		writeFileSync(join(dir, ".gitignore"), "node_modules/\n*.log\n");
		writeFileSync(join(dir, "a.txt"), "a\n");
		return dir;
	};
	const same = copy("same-copy");
	const changed = copy("changed-copy");
	writeFileSync(join(changed, "a.txt"), "a, changed\n");
	const unrelated = join(fx.code, "notes");
	mkdirSync(unrelated);
	writeFileSync(join(unrelated, "a.txt"), "a\n");
	// A folder that cannot be read is no copy: it is never judged.
	const locked = join(fx.code, "locked");
	mkdirSync(locked);
	const canLock = process.getuid?.() !== 0;
	if (canLock) chmodSync(locked, 0);
	try {
		const ask = (opts) => judged(plainCopies, ctxOf(fx), lookOf(fx), opts);
		// Not idle yet: both stay.
		const young = await ask({ now: Date.now() });
		assert.match(keptReason(young, same), /changed since the last restart and within the idle days/);
		const v = await ask();
		assert.ok(goes(v, same), keptReason(v, same));
		assert.match(v[same].remove, /plain copy whose files all match commit/);
		assert.equal(keptReason(v, changed), "its files match no commit on the remote");
		assert.equal(unrelated in v, false, "a folder that is no copy was judged");
		assert.equal(fx.repo in v, false, "the known repository was judged");
		assert.equal(locked in v, false, "a folder that cannot be read was judged");
		assert.ok(existsSync(join(fx.repo, "a.txt")));
	} finally {
		if (canLock) chmodSync(locked, 0o755);
	}
});

test("plain-copies: a copy of a repository whose remote the rule cannot read, or a registry that cannot be read, finds nothing", async () => {
	const fx = scene();
	const dir = join(fx.code, "same-copy");
	mkdirSync(dir);
	writeFileSync(join(dir, "a.txt"), "a\n");
	writeFileSync(join(dir, ".gitignore"), "node_modules/\n*.log\n");
	assert.equal((await plainCopies.find(ctxOf(fx), plainCopies.marks)).length, 1);
	assert.deepEqual(await plainCopies.find(ctxOf(fx, { registryPath: join(fx.root, "none.json") }), plainCopies.marks), []);
	assert.deepEqual(await plainCopies.find(ctxOf(fx), { ...plainCopies.marks, repoRoots: "none" }), []);
});

test("worktrees-anywhere: the default roots are the known repositories' parent folders inside the home folder, never the home folder itself", () => {
	const home = mkdtempSync(join(tmpdir(), "tp-home-"));
	const real = realpathSync(home);
	const repos = [join(real, "code", "a"), join(real, "code", "b"), join(real, "top"), join(tmpdir(), "outside", "c")].map((realRepo) => ({ realRepo }));
	assert.deepEqual(defaultRepoRoots(repos, home), [join(real, "code")]);
	// A home folder that cannot be resolved is still compared by its literal path.
	const missing = join(real, "gone");
	assert.deepEqual(defaultRepoRoots([{ realRepo: join(missing, "code", "a") }, { realRepo: join(missing, "b") }], missing), [join(missing, "code")]);
});
