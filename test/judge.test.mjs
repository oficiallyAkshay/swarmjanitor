/**
 * test/judge.test.mjs — the one rule every finder relies on: a check that fails
 * or cannot run keeps the item (src/judge.mjs). Nothing here removes anything.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { folderTreeId, judge, mustGo, stillRemovable } from "../src/judge.mjs";
import { commandOwner } from "../src/owners/command.mjs";
import { desktopOwner } from "../src/owners/desktop.mjs";
import { headlessOwner } from "../src/owners/headless.mjs";

test("judge: an unknown kind, a thrown check and a probe that did not answer all keep", async () => {
	const path = mkdtempSync(join(tmpdir(), "tp-judge-"));
	assert.equal((await judge("nothing", { path })).keep, "no rule judges this kind");
	const gone = await judge("chrome", { path: join(path, "gone"), look: { openPaths: [], procs: [] } });
	assert.equal(gone.error.code, "ENOENT");
	const look = { cwds: null, openPaths: null, procs: null };
	assert.equal((await judge("vm", { path, look })).keep, "a process is inside, or that could not be checked");
	assert.equal(await stillRemovable("vm", { path, look }), false);
	await assert.rejects(mustGo("vm", { path, look }), /could not be checked/);
	assert.equal(await stillRemovable("vm", { path, look: { cwds: [], openPaths: [], procs: [] } }), true);
});

const DAY = 24 * 60 * 60 * 1000;

test("judge: scratch goes at once when its session is over, and after the idle days when nobody knows it", async () => {
	const path = mkdtempSync(join(tmpdir(), "tp-scratch-"));
	writeFileSync(join(path, "f"), "x");
	const look = (...owners) => ({ owners, cwds: [], openPaths: [], procs: [] });
	const ask = (l, now = Date.now() + 31 * DAY) => judge("scratch", { path, id: "s", realRoot: path, now, uid: process.getuid?.() ?? 0, look: l });
	assert.equal((await ask(look(() => "yes", () => ["no", "running"]))).keep, "running");
	assert.equal((await ask(look(() => "maybe"))).keep, "its session is not over");
	assert.equal((await ask(look(() => "not mine"), Date.now())).keep, "changed too recently");
	const atOnce = await ask(look(() => "yes"), Date.now());
	assert.match(atOnce.remove, /its session is over/);
	assert.ok(atOnce.bytes > 0 || process.platform === "win32", "the walk sizes the folder");
	assert.match((await ask(look(() => "not mine"))).remove, /since the last restart or for the idle days/);
	assert.match((await ask(look(() => "yes"))).remove, /its session is over/);
	assert.equal((await ask({ ...look(), owners: null })).keep, "session records unreadable");
});

test("owners: a paused desktop session keeps, an archived one is over, a deleted one is not", () => {
	const root = mkdtempSync(join(tmpdir(), "tp-owners-"));
	const sessionsDir = join(root, "records", "account");
	mkdirSync(sessionsDir, { recursive: true });
	const record = (name, rec) => writeFileSync(join(sessionsDir, `${name}.json`), JSON.stringify(rec));
	record("paused", { cliSessionId: "p", cwd: "/w/paused", isArchived: false });
	record("done", { cliSessionId: "d", cwd: "/w/done", isArchived: true });
	record("dropped", { cliSessionId: "x", cwd: "/w/dropped", isArchived: false });
	const cache = openCache(join(root, "cache"));
	const load = () => desktopOwner({ sessionsDir: join(root, "records"), registryPath: null, historyDir: root, cache });
	const first = load();
	assert.equal(first({ path: "/s/p", id: "p" })[0], "no");
	assert.equal(first({ path: "/w/done" }), "yes");
	assert.equal(first({ path: "/s/other", id: "other" }), "not mine");
	cache.save();
	rmSync(join(sessionsDir, "dropped.json"));
	assert.equal(load()({ path: "/s/x", id: "x" }), "not mine");
});

test("owners: a headless session is over when its process is gone; a command answers three ways", async () => {
	const root = mkdtempSync(join(tmpdir(), "tp-headless-"));
	const file = (pid, sessionId, entrypoint) => writeFileSync(join(root, `${pid}.json`), JSON.stringify({ pid, sessionId, cwd: `/w/${sessionId}`, entrypoint }));
	file(1, "live", "sdk-cli");
	file(2, "gone", "sdk-cli");
	file(3, "desktop", "claude-desktop");
	const cache = openCache(join(root, "cache"));
	const load = () => headlessOwner({ headlessDir: root, historyDir: root, cache, alive: (pid) => pid === 1 });
	const ask = load();
	assert.equal(ask({ path: "/s/live", id: "live" })[0], "no");
	assert.equal(ask({ path: "/s/gone", id: "gone" }), "yes");
	assert.equal(ask({ path: "/s/desktop", id: "desktop" }), "not mine");
	rmSync(join(root, "1.json"));
	assert.equal(load()({ path: "/s/live", id: "live" }), "yes", "its file went: the process is gone");
	const answer = (stdout) => commandOwner(["/bin/x"], { execImpl: async () => ({ stdout }) })({ path: "/p" });
	assert.equal(await answer("yes\n"), "yes");
	assert.equal(await answer("not mine"), "not mine");
	assert.equal((await answer("no"))[0], "no");
	await assert.rejects(answer("perhaps"), /no answer/);
});

test("owners: a short scratch number is over only for the last number a session's own lines name", () => {
	const root = mkdtempSync(join(tmpdir(), "tp-short-"));
	const sessionsDir = join(root, "records");
	mkdirSync(join(root, "-w"), { recursive: true });
	mkdirSync(sessionsDir);
	const session = (id, isArchived, ...numbers) => {
		writeFileSync(join(sessionsDir, `${id}.json`), JSON.stringify({ cliSessionId: id, cwd: "/w", isArchived }));
		writeFileSync(join(root, "-w", `${id}.jsonl`), `${numbers.map((n) => JSON.stringify({ sessionId: id, scratchpadDirectory: `/t/s/${n}/scratchpad` })).join("\n")}\n`);
	};
	session("one", true, "11");
	session("two", true, "22", "33");
	session("done", true, "44");
	session("paused", false, "55", "44");
	const ask = desktopOwner({ sessionsDir, registryPath: null, historyDir: root, cache: openCache(join(root, "cache")) });
	const about = (n) => [ask({ path: `/s/${n}`, id: n, shortScratch: n })].flat()[0];
	assert.deepEqual(["11", "22", "33", "44", "55"].map(about), ["yes", "not mine", "yes", "no", "no"]);
});

test("owners: an archived side chat proves nothing, in its own folder or its parent's", () => {
	const root = mkdtempSync(join(tmpdir(), "tp-side-"));
	const sessionsDir = join(root, "records");
	mkdirSync(sessionsDir);
	const rec = (id, extra) => writeFileSync(join(sessionsDir, `local_${id}.json`), JSON.stringify({ sessionId: `local_${id}`, cliSessionId: id, cwd: "/w/parent", isArchived: true, ...extra }));
	rec("side1", { spawnedFrom: { sessionId: "local_p", sideSession: true, btw: true } });
	rec("side2", { btwLoweredFrom: "medium" });
	rec("done", { cwd: "/w/done" });
	const ask = desktopOwner({ sessionsDir, registryPath: null, historyDir: root, cache: openCache(join(root, "cache")) });
	assert.equal(ask({ path: "/t/p/side1", id: "side1" }), "not mine");
	assert.equal(ask({ path: "/t/p/side2", id: "side2" }), "not mine");
	assert.equal(ask({ path: "/w/parent" }), "not mine", "the parent's folder is not over because a side chat there is archived");
	assert.equal(ask({ path: "/t/p/done", id: "done" }), "yes");
});

test("owners: a vanished record is not an archived one, and several at once keep everything", () => {
	const root = mkdtempSync(join(tmpdir(), "tp-vanish-"));
	const sessionsDir = join(root, "records", "account");
	mkdirSync(sessionsDir, { recursive: true });
	for (const n of ["a", "b", "c"]) writeFileSync(join(sessionsDir, `${n}.json`), JSON.stringify({ cliSessionId: n, cwd: `/w/${n}`, isArchived: false }));
	const cache = openCache(join(root, "cache"));
	const load = (c = cache) => desktopOwner({ sessionsDir: join(root, "records"), registryPath: null, historyDir: root, cache: c });
	load();
	cache.save();
	rmSync(join(sessionsDir, "a.json"));
	assert.equal(load(openCache(join(root, "cache")))({ path: "/s/a", id: "a" }), "not mine");
	const again = openCache(join(root, "cache"));
	rmSync(join(sessionsDir, "b.json"));
	rmSync(join(sessionsDir, "c.json"));
	writeFileSync(join(sessionsDir, "d.json"), JSON.stringify({ cliSessionId: "d", cwd: "/w/d", isArchived: false }));
	assert.throws(() => load(again), /vanished/);
});

test("owners: a helper that ran in a folder does not end its parent's", () => {
	const root = mkdtempSync(join(tmpdir(), "tp-helper-"));
	const wt = join(root, "parent");
	mkdirSync(wt);
	writeFileSync(join(root, "9.json"), JSON.stringify({ pid: 9, sessionId: "helper", cwd: wt, entrypoint: "sdk-cli" }));
	const ask = headlessOwner({ headlessDir: root, historyDir: join(root, "none"), cache: openCache(join(root, "cache")), alive: () => false });
	assert.equal(ask({ path: join(wt, "child") }), "not mine", "a folder inside its working directory");
	// Windows paths in transcripts have backslashes, which the reader does not follow: it keeps.
	if (process.platform !== "win32") assert.equal(ask({ path: wt }), "yes", "exactly its working directory, and no other transcript names it");
	assert.equal(ask({ path: "/x/helper", id: "helper" }), "yes", "its own folder");
});

test("folderTreeId: a folder's tree id is the one git stores for the same files; caches and empty folders are left out", { skip: process.platform === "win32" }, async () => {
	const { git } = await import("./_lib/git.mjs");
	const dir = mkdtempSync(join(tmpdir(), "tree-id-"));
	mkdirSync(join(dir, "src", "deep"), { recursive: true });
	writeFileSync(join(dir, "a.txt"), "a\n");
	writeFileSync(join(dir, "a-b.txt"), "order\n");
	writeFileSync(join(dir, "src", "deep", "x.js"), "x\n");
	writeFileSync(join(dir, "run.sh"), "#!/bin/sh\n");
	chmodSync(join(dir, "run.sh"), 0o755);
	symlinkSync("a.txt", join(dir, "link"));
	git(dir, "init", "-q");
	git(dir, "add", ".");
	const want = git(dir, "write-tree");
	// What git never stores: its own folder, a cache folder and an empty folder.
	mkdirSync(join(dir, "node_modules", "dep"), { recursive: true });
	writeFileSync(join(dir, "node_modules", "dep", "i.js"), "i\n");
	mkdirSync(join(dir, "empty"));
	const gitDir = join(dir, ".git");
	rmSync(gitDir, { recursive: true });
	assert.equal(folderTreeId(dir), want);
	writeFileSync(join(dir, "a.txt"), "changed\n");
	assert.notEqual(folderTreeId(dir), want);
	// A file git cannot store (a pipe) has no tree id: the judge keeps the folder.
	execFileSync("mkfifo", [join(dir, "pipe")]);
	assert.throws(() => folderTreeId(dir), /a file git cannot store/);
});

test("owners: an over headless session's own transcript does not name its folder; another session's does", { skip: process.platform === "win32" && "paths in transcripts are slashes" }, () => {
	const root = mkdtempSync(join(tmpdir(), "tp-own-"));
	const wt = join(root, "w", "job");
	const history = join(root, "projects", "-w");
	mkdirSync(wt, { recursive: true });
	mkdirSync(history, { recursive: true });
	writeFileSync(join(root, "7.json"), JSON.stringify({ pid: 7, sessionId: "over", cwd: wt, entrypoint: "sdk-cli" }));
	writeFileSync(join(history, "over.jsonl"), `${JSON.stringify({ cwd: wt })}\n`);
	const ask = () => headlessOwner({ headlessDir: root, historyDir: join(root, "projects"), cache: openCache(join(root, `cache-${Math.random()}`)), alive: () => false });
	const mine = ask();
	assert.equal(mine({ path: wt }), "yes", "only its own transcript names it");
	assert.equal(mine({ path: wt }), "yes", "asked again");
	writeFileSync(join(history, "other.jsonl"), `${JSON.stringify({ cwd: wt })}\n`);
	assert.equal(ask()({ path: wt }), "not mine");
});

test("judge-scratch-agent: a scratch folder whose session is over names the reader that knew it", async () => {
	const path = mkdtempSync(join(tmpdir(), "tp-scratch-agent-"));
	const over = Object.assign(() => "yes", { reader: "desktop" });
	const v = await judge("scratch", { path, id: "s", realRoot: path, now: Date.now(), uid: process.getuid?.() ?? 0, look: { owners: [over], cwds: [], openPaths: [], procs: [] } });
	assert.match(v.remove, /its session is over/);
	assert.equal(v.agent, "desktop");
});

test("judge: a check that throws keeps the item with a plain reason, never the error text", async () => {
	const path = mkdtempSync(join(tmpdir(), "tp-judge-throw-"));
	const v = await judge("chrome", { path, look: { openPaths: [], procs: [{ command: 5, started: 1 }] } });
	assert.ok(v.error instanceof Error);
	assert.match(v.keep, /^kept: the judge could not finish its check/);
	assert.ok(!v.keep.includes(v.error.message));
});
