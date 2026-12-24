// The temp-entries and private-tmp-folders rules: which entries of the user temp folder and of the shared /tmp go and
// which stay, with the reason. Carried over from Trash Panda's test/temp-entries.test.mjs. Real files and real git
// under a made-up root that comes through ctx, so no test reads the real temp folder or the real /private/tmp.
// The pause, batches and fseventsd stop of the old pass are the engine's now, and are tested there.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { test } from "node:test";
import { HELD_OPEN, IN_USE, JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { platform } from "../src/platform/index.mjs";
import { RULES_DIR, createRegistry } from "../src/rules.mjs";

const DAY = 86_400_000;
const HOUR = 3_600_000;
const LATER = Date.now() + 8 * DAY;
const newRoot = () => realpathSync(mkdtempSync(join(tmpdir(), "rules-temp-")));

const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());

// What the person lists: names that start with "job-", and nothing unlisted.
const LIST = { prefixes: "job-", unlisted: false };
const FAILED = "a check or the removal failed";

/**
 * Finds with the rule's own find under `root` (as both roots, so one scene serves both rules), judges each candidate on
 * `look`, and counts: `goes` the names that may go, `kept` the reasons, `found` every candidate's name, `verdicts` by name.
 */
async function sweep(name, root, { ctx = {}, marks = {}, look = {}, now = LATER } = {}) {
	const { rule, marks: base } = registry.current().rules.get(name);
	const found = await rule.find({ tempRoot: root, tempRootRe: /./, sharedTempRoot: root, sharedTempRe: /./, bootMs: LATER, alive: () => false, skip: [], ...ctx }, { ...base, ...marks });
	const out = { goes: [], kept: {}, found: found.map((c) => basename(c.path)), verdicts: {} };
	for (const c of found) {
		const v = await judge(name, { ...c, look: { procs: [], openPaths: [], owners: undefined, ...look }, now });
		out.verdicts[c.name] = v;
		if (v.keep === undefined) out.goes.push(c.name);
		else out.kept[v.error ? FAILED : v.keep] = (out.kept[v.error ? FAILED : v.keep] ?? 0) + 1;
	}
	out.goes.sort();
	return out;
}
const user = (root, over) => sweep("temp-entries", root, over);
const shared = (root, over) => sweep("private-tmp-folders", root, over);

function scene(names) {
	const root = newRoot();
	const at = (n) => join(root, n);
	for (const n of names) {
		mkdirSync(at(n));
		writeFileSync(join(at(n), "f"), "x");
	}
	return { root, at };
}

// Past the 30 days an unlisted entry must be idle by default.
const unlisted = (root, over = {}) => user(root, { now: Date.now() + 31 * DAY, ...over });
const sh = (cwd, ...args) => execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-C", cwd, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

/** A bare remote outside the temp folder, holding one commit. */
function remote() {
	const outside = newRoot();
	const bare = join(outside, "remote.git");
	const seed = join(outside, "seed");
	sh(outside, "init", "--bare", bare);
	sh(outside, "clone", bare, seed);
	writeFileSync(join(seed, "a"), "a");
	sh(seed, "add", "a");
	sh(seed, "commit", "-m", "a");
	sh(seed, "push", "origin", "HEAD:main");
	return { bare, seed };
}
const clone = (bare, at) => (sh(dirname(at), "clone", bare, at), at);
const commit = (dir, name) => {
	writeFileSync(join(dir, name), name);
	sh(dir, "add", name);
	sh(dir, "commit", "-m", name);
};

test("rules-temp: both rules load, are on, and have the old tool's defaults", () => {
	const view = registry.current();
	assert.deepEqual(view.refused.filter((r) => /^(temp-entries|private-tmp-folders)/.test(r.file)), []);
	const [a, b] = ["temp-entries", "private-tmp-folders"].map((n) => view.rules.get(n));
	assert.deepEqual([a.on, a.rule.act, a.marks], [true, "remove", { prefixes: "", unlisted: true, idleDays: 7, perPass: 1000 }]);
	assert.deepEqual([b.on, b.rule.act, b.marks], [true, "remove", { idleDays: 7 }]);
});

test("an entry changed since the last restart and within the idle days stays", async () => {
	const { root, at } = scene(["job-a", "job-b"]);
	const soon = Date.now() + HOUR;
	const young = await user(root, { marks: LIST, now: soon, ctx: { bootMs: Date.now() - HOUR } });
	assert.deepEqual([young.goes, young.kept], [[], { "changed too recently": 2 }]);
	// A restart since it was made lets it go.
	assert.deepEqual((await user(scene(["job-d"]).root, { marks: LIST, now: soon, ctx: { bootMs: Date.now() + HOUR } })).goes, ["job-d"]);
	// So do the idle days, with no restart since: the one mark.
	const old = { now: Date.now() + 2 * DAY, ctx: { bootMs: Date.now() - 30 * DAY } };
	assert.deepEqual((await user(scene(["job-c"]).root, { marks: { ...LIST, idleDays: 1 }, ...old })).goes, ["job-c"]);
	assert.deepEqual((await user(scene(["job-e"]).root, { marks: { ...LIST, idleDays: 3 }, ...old })).goes, []);
	// A content date set back does not make it old: its last change is now.
	utimesSync(at("job-a"), new Date("2020-01-01"), new Date("2020-01-01"));
	assert.deepEqual((await user(root, { marks: LIST, now: soon, ctx: { bootMs: Date.now() - HOUR } })).goes, []);
	// A content date after the restart keeps it, though its birth is old.
	utimesSync(at("job-b"), new Date(LATER - HOUR), new Date(LATER - HOUR));
	const eight = await user(root, { marks: LIST, ctx: { bootMs: LATER - 2 * HOUR } });
	assert.deepEqual(eight.goes, ["job-a"], "the old twin goes");
	assert.deepEqual(eight.kept, { "changed too recently": 1 });
});

test("an entry with a recent write deep inside stays", async () => {
	const { root, at } = scene(["job-a", "job-b"]);
	mkdirSync(join(at("job-a"), "sub"));
	writeFileSync(join(at("job-a"), "sub", "run.log"), "x");
	utimesSync(join(at("job-a"), "sub", "run.log"), new Date(LATER - HOUR), new Date(LATER - HOUR));
	assert.deepEqual((await user(root, { marks: LIST, ctx: { bootMs: LATER - 2 * HOUR } })).goes, ["job-b"], "the old twin goes");
});

test("an unlisted prefix is not a candidate, and with nothing listed nothing is found", async () => {
	const { root } = scene(["job-a", "other-job-a", "JOB-a2", "com.apple.x", "TemporaryItems"]);
	const r = await user(root, { marks: LIST });
	assert.deepEqual([r.found, r.goes], [["job-a"], ["job-a"]], "only the listed one is found, and it goes");
	// Nothing listed: nothing is looked at.
	assert.deepEqual((await user(root, { marks: { prefixes: "", unlisted: false } })).found, []);
	// A prefix that matches everything or leaves the folder is not one.
	assert.deepEqual((await user(root, { marks: { prefixes: ":a/b:\\x", unlisted: false } })).found, []);
	// Several are listed on one string, split on a colon.
	assert.deepEqual((await user(root, { marks: { prefixes: "job-:JOB-", unlisted: false } })).found.sort(), ["JOB-a2", "job-a"]);
});

test("an entry with an open file stays", async () => {
	const { root, at } = scene(["job-a", "job-b", "job-ab"]);
	const r = await user(root, { marks: LIST, look: { openPaths: [join(at("job-a"), "deep", "f"), "/elsewhere/job-b/f"] } });
	assert.deepEqual(r.goes, ["job-ab", "job-b"], "a name it is a prefix of still goes");
	assert.deepEqual(r.kept, { [HELD_OPEN]: 1 });
	assert.ok(IN_USE.has(HELD_OPEN));
	// Open files that cannot be read keep everything.
	const unread = await user(root, { marks: LIST, look: { openPaths: null } });
	assert.deepEqual([unread.goes, unread.kept], [[], { "open files could not be checked": 3 }]);
});

test("a folder that holds the folder of a running process stays", async () => {
	const { root, at } = scene(["job-live", "job-dead", "job-plain"]);
	mkdirSync(join(at("job-live"), "4242-x"));
	mkdirSync(join(at("job-dead"), "4243-x"));
	const r = await user(root, { marks: LIST, ctx: { alive: (pid) => pid === 4242 } });
	assert.deepEqual(r.goes, ["job-dead", "job-plain"]);
	assert.deepEqual(r.kept, { "holds the folder of a running process": 1 });
});

test("a link stays, a folder with a link inside goes, and no target is touched", async () => {
	const { root, at } = scene(["job-dir"]);
	const outside = newRoot();
	writeFileSync(join(outside, "precious"), "keep");
	symlinkSync(outside, at("job-link"));
	symlinkSync(join(outside, "gone"), at("job-broken"));
	symlinkSync(outside, join(at("job-dir"), "inner-link"));
	writeFileSync(at("job-file"), "x");
	const r = await user(root, { marks: LIST });
	// A link, socket or pipe is never an entry that may go; a file and a folder with a link inside do.
	assert.deepEqual(r.goes, ["job-dir", "job-file"]);
	assert.deepEqual(r.kept, { "a link, socket or pipe": 2 });
	assert.ok(existsSync(join(outside, "precious")));
});

test("an entry that is gone before its turn is kept, never taken for one that goes", async () => {
	const { root, at } = scene(["job-a", "job-b"]);
	const { rule, marks } = registry.current().rules.get("temp-entries");
	const found = await rule.find({ tempRoot: root, tempRootRe: /./, bootMs: LATER, skip: [] }, { ...marks, ...LIST });
	rmSync(at("job-a"), { recursive: true });
	const vs = await Promise.all(found.map((c) => judge("temp-entries", { ...c, look: { procs: [], openPaths: [] }, now: LATER })));
	assert.deepEqual(vs.map((v) => v.keep === undefined), [false, true]);
	assert.equal(vs[0].error.code, "ENOENT");
});

test("only the user's own temp folder is found in", async () => {
	const { root, at } = scene(["job-a"]);
	const real = { tempRoot: root, bootMs: LATER, skip: [] };
	const { rule, marks } = registry.current().rules.get("temp-entries");
	const find = (ctx) => rule.find({ ...real, ...ctx }, { ...marks, ...LIST });
	assert.equal((await find({ tempRootRe: /./ })).length, 1, "the test root is found with a loose shape");
	// The real shape: a folder that is not the user's temp folder is never swept.
	assert.deepEqual(await find({}), []);
	assert.deepEqual(await find({ tempRootRe: /./, uid: (process.getuid?.() ?? 0) + 1 }), [], "a folder another user owns");
	assert.deepEqual(await find({ tempRootRe: /./, tempRoot: null }), [], "no user temp folder");
	assert.deepEqual(await find({ tempRootRe: /./, tempRoot: join(root, "none") }), [], "an unreadable one");
	assert.ok(existsSync(at("job-a")));
	assert.match("/private/var/folders/ab/xyz/T", platform.TEMP_ROOT_RE);
	assert.doesNotMatch("/private/var/folders/ab/xyz/T/inner", platform.TEMP_ROOT_RE);
	assert.equal(platform.userTempDir({ execFileSyncImpl: () => "/var/folders/ab/xyz/T/\n" }), "/var/folders/ab/xyz/T");
	assert.equal(platform.userTempDir({ execFileSyncImpl: () => "\n" }), null);
	assert.equal(platform.userTempDir({ execFileSyncImpl: () => { throw new Error("no getconf"); } }), null);
});

test("rules-temp-per-pass: a pass takes at most perPass unlisted entries and the next passes go on through the folder; listed ones come each pass", async () => {
	const names = ["job-a", "u1", "u2", "u3", "u4", "u5"];
	const { root } = scene(names);
	const { rule, marks } = registry.current().rules.get("temp-entries");
	const find = async () => (await rule.find({ tempRoot: root, tempRootRe: /./, bootMs: LATER, skip: [] }, { ...marks, prefixes: "job-", perPass: 2 })).map((c) => c.name);
	const seen = new Set();
	for (let i = 0; i < 3; i++) {
		const got = await find();
		assert.equal(got[0], "job-a", "the listed entry comes first, each pass");
		assert.equal(got.length, 3, "one listed and perPass unlisted");
		for (const n of got.slice(1)) seen.add(n);
	}
	assert.deepEqual([...seen].sort(), ["u1", "u2", "u3", "u4", "u5"], "three passes reach every unlisted entry");
	const all = await rule.find({ tempRoot: root, tempRootRe: /./, bootMs: LATER, skip: [] }, { ...marks, prefixes: "job-" });
	assert.equal(all.length, names.length, "under the default mark a small folder comes whole");
});

// ─── unlisted entries ──────────────────────────────────────────────────────

test("a temp checkout of a session that is over goes at once; one of a session not over stays", async () => {
	const { bare } = remote();
	const root = newRoot();
	clone(bare, join(root, "copy"));
	const ask = (answer) => user(root, { now: Date.now() + HOUR, ctx: { bootMs: Date.now() - HOUR }, look: { owners: [() => answer] } });
	assert.deepEqual((await ask("not mine")).kept, { "changed too recently": 1 });
	assert.deepEqual((await ask(["no", "paused"])).kept, { paused: 1 });
	assert.deepEqual((await ask("yes")).goes, ["copy"]);
	// Session records that cannot be read keep it.
	assert.deepEqual((await user(root, { look: { owners: null } })).kept, { "session records unreadable": 1 });
});

test("an old unlisted file or folder goes; one changed since the restart and within the idle days stays", async () => {
	const { root, at } = scene(["build-x", "job-a"]);
	writeFileSync(at("loose.log"), "x");
	const young = await unlisted(root, { now: Date.now() + 2 * DAY, ctx: { bootMs: Date.now() - HOUR } });
	assert.deepEqual([young.goes, young.kept], [[], { "changed too recently": 3 }]);
	assert.equal(readdirSync(root).length, 3);
	const old = await unlisted(root);
	assert.deepEqual([old.goes, old.kept], [["build-x", "job-a", "loose.log"], {}]);
	// Off: nothing unlisted is looked at.
	assert.deepEqual((await unlisted(root, { marks: { unlisted: false } })).found, []);
});

test("an unlisted entry with an app's own name stays, and a listed prefix is the person's word that it is a leftover", async () => {
	const names = [".hidden", "com.apple.x", "org.x", "net.x", "io.x", "notion.x", "group.x", "claude-501", "homed", "TemporaryItems"];
	const { root } = scene(names);
	const r = await unlisted(root);
	assert.deepEqual([r.goes, r.kept], [[], { "an app's own name": names.length }]);
	assert.equal(readdirSync(root).length, names.length);
	// Listed, an app's own name goes: the person said so.
	assert.deepEqual((await unlisted(root, { marks: { prefixes: "com.", unlisted: false } })).goes, ["com.apple.x"]);
});

test("an unlisted entry of another user stays", async (t) => {
	if (!process.getuid) return t.skip("no uid to compare");
	const other = scene(["build-x"]);
	const realUid = lstatSync(other.root).uid;
	// No test can chown: the rule is told it is another user, who must own the folder it looks in.
	assert.deepEqual((await unlisted(other.root, { ctx: { uid: realUid + 1 } })).found, []);
	// Inside a folder the user owns, an entry of another user is kept by the judge.
	const { rule, marks } = registry.current().rules.get("temp-entries");
	const [c] = await rule.find({ tempRoot: other.root, tempRootRe: /./, bootMs: LATER, skip: [] }, marks);
	const v = await judge("temp-entries", { ...c, uid: realUid + 1, look: { procs: [], openPaths: [] }, now: Date.now() + 31 * DAY });
	assert.equal(v.keep, "owned by another user");
	assert.ok(existsSync(other.at("build-x")));
});

test("an unlisted link or pipe stays", { skip: process.platform === "win32" }, async () => {
	const root = newRoot();
	const outside = newRoot();
	symlinkSync(outside, join(root, "link"));
	execFileSync("mkfifo", [join(root, "pipe")]);
	const r = await unlisted(root);
	assert.deepEqual([r.goes, r.kept], [[], { "a link, socket or pipe": 2 }]);
	assert.equal(readdirSync(root).length, 2);
});

test("an unlisted entry that is open, named by a process or holds a running process's folder stays", async () => {
	const { root, at } = scene(["open", "named", "live", "gone"]);
	mkdirSync(join(at("live"), "4242-x"));
	const look = { openPaths: [join(at("open"), "f")], procs: [{ started: 0, command: `node server.js --data=${at("named")}/f` }] };
	const r = await unlisted(root, { ctx: { alive: (pid) => pid === 4242 }, look });
	assert.deepEqual(r.goes, ["gone"]);
	assert.deepEqual(r.kept, { "a process has it open or works inside": 1, "a live process names it": 1, "holds the folder of a running process": 1 });
	// A process list that cannot be read keeps everything unlisted.
	const failed = await unlisted(root, { look: { procs: null } });
	assert.deepEqual([failed.goes, failed.kept], [[], { "processes could not be checked": 4 }]);
});

test("an unlisted entry goes with a clean, pushed git checkout inside, and stays when work could be lost", async () => {
	const { bare } = remote();
	const root = newRoot();
	const make = (n) => (mkdirSync(join(root, n)), clone(bare, join(root, n, "repo")));
	make("clean");
	writeFileSync(join(make("untracked"), "new"), "x");
	commit(make("unpushed"), "u");
	const branch = make("branch");
	sh(branch, "checkout", "-b", "side");
	commit(branch, "s");
	sh(branch, "checkout", "main");
	const stash = make("stash");
	writeFileSync(join(stash, "a"), "changed");
	sh(stash, "stash");
	sh(make("noremote"), "remote", "remove", "origin");
	sh(make("unread"), "remote", "set-url", "origin", join(root, "missing"));
	sh(make("filter"), "config", "filter.x.clean", "false");
	mkdirSync(join(root, "broken", ".git"), { recursive: true });
	const r = await unlisted(root);
	assert.deepEqual(r.kept, {
		"a git checkout with local changes": 1,
		"a git checkout with commits no remote that still exists holds, or git could not say": 4,
		"a git checkout with no remote": 1,
		"git settings that run a command or point elsewhere": 1,
		// A git folder with no HEAD is kept by name, before any git run: git would only fail there, on every walk.
		"a git checkout whose git folder has no HEAD": 1,
	});
	assert.deepEqual(r.goes, ["clean"]);
	assert.equal(readdirSync(root).length, 9);
});

test("a checkout with an ignored file outside the caches stays, and one with only caches goes", async () => {
	const { bare, seed } = remote();
	writeFileSync(join(seed, ".gitignore"), ".env\nnode_modules/\n");
	sh(seed, "add", ".gitignore");
	sh(seed, "commit", "-m", "ignore");
	sh(seed, "push", "origin", "HEAD:main");
	const root = newRoot();
	const make = (n) => (mkdirSync(join(root, n)), clone(bare, join(root, n, "repo")));
	writeFileSync(join(make("secret"), ".env"), "KEY=1");
	const cached = make("cached");
	mkdirSync(join(cached, "node_modules"));
	writeFileSync(join(cached, "node_modules", "x"), "x");
	const r = await unlisted(root);
	assert.deepEqual([r.goes, r.kept], [["cached"], { "a git checkout with ignored files outside caches": 1 }]);
});

// A bare clone keeps no remote-tracking refs, and the saved-work check reads the copy alone (no host is asked): no
// bare repository can be proven pushed, so every one stays.
test("a bare repository stays: from the copy alone git cannot say a remote holds its commits", async () => {
	const { bare } = remote();
	const root = newRoot();
	const make = (n) => (mkdirSync(join(root, n)), sh(root, "clone", "--bare", bare, join(root, n, "repo.git")), join(root, n, "repo.git"));
	make("pushed");
	const side = make("side");
	sh(side, "update-ref", "refs/heads/work", sh(side, "commit-tree", "-m", "w", "HEAD^{tree}", "-p", "HEAD"));
	sh(make("noremote"), "remote", "remove", "origin");
	sh(make("unread"), "remote", "set-url", "origin", join(root, "missing"));
	sh(make("filter"), "config", "filter.x.clean", "false");
	// Only the names of a repository: git cannot say, so it stays.
	for (const n of ["HEAD", "objects", "refs"]) mkdirSync(join(root, "shape", n), { recursive: true });
	const r = await unlisted(root);
	assert.deepEqual(r.goes, []);
	assert.deepEqual(r.kept, {
		"a git checkout with commits no remote that still exists holds, or git could not say": 3,
		"a git checkout with no remote": 1,
		"git settings that run a command or point elsewhere": 1,
		[FAILED]: 1,
	});
});

test("a remote inside the temp folder holds nothing", async () => {
	const { bare } = remote();
	const root = newRoot();
	sh(root, "clone", "--bare", bare, join(root, "mirror"));
	clone(join(root, "mirror"), join(root, "copy"));
	const r = await unlisted(root);
	assert.ok(existsSync(join(root, "copy")));
	assert.deepEqual(r.goes, [], "the bare mirror cannot be proven pushed either");
	assert.deepEqual(r.kept, { "a git checkout with commits no remote that still exists holds, or git could not say": 2 });
});

test("a linked worktree is for git to remove and its branch stays; a dirty one, or a clone with a worktree outside, stays", async () => {
	const { bare, seed } = remote();
	const root = newRoot();
	sh(seed, "worktree", "add", "-b", "done", join(root, "tree"));
	sh(seed, "worktree", "add", "-b", "dirty", join(root, "dirty"));
	writeFileSync(join(root, "dirty", "new"), "x");
	const main = clone(bare, join(root, "main"));
	sh(main, "worktree", "add", "-b", "out", join(newRoot(), "out"));
	const r = await unlisted(root);
	assert.deepEqual(r.goes, ["tree"]);
	assert.deepEqual(r.kept, { "a git checkout with local changes": 1, "a git checkout with a worktree outside it": 1 });
	// The verdict names the worktree git must remove first, so the repository is not left with a dead record.
	assert.deepEqual(r.verdicts.tree.worktrees.map((w) => w.dir), [join(root, "tree")]);
	assert.match(sh(seed, "worktree", "list"), /tree /, "nothing was removed by the judging");
});

// The leftover that failed on every run: an installer's folder of this user holding a root-owned file with the immutable flag.
test("a folder with an immutable file inside is kept with its reason, never counted as failed", { skip: process.platform !== "darwin" }, async () => {
	const { root, at } = scene(["MSau_1"]);
	const pkg = join(at("MSau_1"), "f");
	execFileSync("/usr/bin/chflags", ["uchg", pkg]);
	try {
		const r = await unlisted(root);
		assert.deepEqual([r.goes, r.kept], [[], { "the system protects it from removal": 1 }]);
		assert.ok(existsSync(pkg));
	} finally {
		execFileSync("/usr/bin/chflags", ["nouchg", pkg]);
	}
});

test("a folder that holds a root-owned immutable file is kept with its reason", async (t) => {
	if (process.platform === "win32" || process.getuid?.() === 0) return t.skip("needs a user other than root");
	const { root, at } = scene(["MSau_2"]);
	const pkg = join(at("MSau_2"), "f");
	const sudo = (...args) => spawnSync("sudo", ["-n", ...args], { stdio: "ignore" }).status === 0;
	if (!sudo("chown", "0", pkg)) return t.skip("no sudo without a password");
	const flag = process.platform === "darwin" ? ["/usr/bin/chflags", "schg"] : ["chattr", "+i"];
	sudo(...flag, pkg);
	try {
		const r = await unlisted(root);
		assert.deepEqual([r.goes, r.kept], [[], { "holds a file of another user": 1 }]);
		assert.ok(existsSync(pkg));
	} finally {
		sudo(...(process.platform === "darwin" ? ["/usr/bin/chflags", "noschg"] : ["chattr", "-i"]), pkg);
		sudo("rm", "-rf", root);
	}
});

// ─── the shared /tmp ───────────────────────────────────────────────────────

test("the shared /tmp: an idle folder of this user goes; one in use, the scratch root and another user's folder stay", async () => {
	const { root, at } = scene(["idle-x", "busy-y", "scratch-home", "holder"]);
	const scratchRoot = join(at("scratch-home"), "claude-501");
	mkdirSync(scratchRoot);
	const userTemp = join(at("holder"), "T");
	mkdirSync(userTemp);
	// Loose folders only: a file and a link are not found.
	writeFileSync(at("note.txt"), "x");
	symlinkSync(root, at("link"));
	const own = await shared(root, { now: Date.now() + 31 * DAY, ctx: { skip: [scratchRoot, userTemp] }, look: { openPaths: [join(at("busy-y"), "f")] } });
	assert.deepEqual(own.found.sort(), ["busy-y", "idle-x"], "the scratch root, the user temp folder, files and links are not candidates");
	assert.deepEqual(own.goes, ["idle-x"]);
	assert.deepEqual(own.kept, { [HELD_OPEN]: 1 });
	assert.ok(existsSync(scratchRoot) && existsSync(userTemp));
	// The shared root is the system's: the folders of another user are never found.
	if (!process.getuid) return;
	const other = scene(["theirs"]);
	const r = await shared(other.root, { now: Date.now() + 31 * DAY, ctx: { uid: lstatSync(other.root).uid + 1 } });
	assert.deepEqual([r.found, r.goes], [[], []]);
	assert.ok(existsSync(other.at("theirs")));
	// Only /private/tmp itself is the shared folder.
	assert.deepEqual((await shared(root, { ctx: { sharedTempRe: undefined } })).found, []);
	assert.match("/private/tmp", platform.SHARED_TEMP_RE);
	assert.doesNotMatch("/private/tmp/x", platform.SHARED_TEMP_RE);
});

test("the shared /tmp is judged as the user temp folder is: an old one goes; young, git work and app names stay", async () => {
	const { bare } = remote();
	const root = newRoot();
	mkdirSync(join(root, "young"));
	mkdirSync(join(root, "com.vendor.app"));
	clone(bare, join(root, "copy"));
	commit(join(root, "copy"), "u");
	const now = Date.now() + 31 * DAY;
	const r = await shared(root, { now, ctx: { bootMs: LATER } });
	assert.deepEqual([r.goes, r.kept], [["young"], { "an app's own name": 1, "a git checkout with commits no remote that still exists holds, or git could not say": 1 }]);
	const y = await shared(root, { now: Date.now() + 2 * DAY, ctx: { bootMs: Date.now() - HOUR } });
	assert.deepEqual([y.goes, y.kept], [[], { "changed too recently": 2, "an app's own name": 1 }]);
});
