// One judge asks every candidate the same questions in order, and the first keep wins (src/judge.mjs): can its owner
// be read, is its owner alive, is it in use, does it hold work saved nowhere else, is it protected, is it safe to
// touch, is it idle past its mark, can it be rebuilt. Each question deciding keep has a test here, and so has each
// verdict: waste goes, a rebuildable thing goes only under pressure, busy work with a live owner is paused and never
// ended, and a process no rule matches is only named.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { backstopRoots } from "../src/daemon.mjs";
import { platform } from "../src/platform/index.mjs";
import { judge, useRules } from "../src/judge.mjs";
import { folderFinders, processPass } from "../src/rules.mjs";
import { slowPass } from "../src/slow.mjs";

const DAY = 24 * 60 * 60 * 1000;
const LATER = Date.now() + 31 * DAY;
const uid = process.getuid();

const folderRule = (name, more = {}) => ({ name, about: "a test folder", subject: "folder", owner: "session", rebuildable: false, act: "remove", marks: {}, idle: () => null, find: () => [], ...more });
const processRule = (name, more = {}) => ({ name, about: "a test process", subject: "process", owner: "parent", rebuildable: false, act: "end", marks: {}, idle: () => null, find: () => [], ...more });

/** The judge runs these rules, all switched on. */
function withRules(...rules) {
	const view = { rules: new Map(rules.map((rule) => [rule.name, { rule, on: true, marks: rule.marks }])) };
	useRules(() => view);
	return view;
}

const folder = (name = "f") => {
	const path = join(mkdtempSync(join(tmpdir(), "one-judge-")), name);
	mkdirSync(path);
	writeFileSync(join(path, "file"), "x");
	return path;
};
const look = (said = "yes", more = {}) => ({ owners: [() => said], cwds: [], openPaths: [], procs: [], ...more });
const ask = (kind, path, l, now = Date.now()) => judge(kind, { path, look: l, now });

test("one-judge: each question keeps a folder, in order, with its reason", async () => {
	withRules(folderRule("f"), folderRule("busy", { idle: () => "used within the last hour" }));
	try {
		const path = folder();
		// 1 The owner cannot be read.
		assert.deepEqual(await ask("f", path, { ...look(), owners: null }), { keep: "its owner cannot be read: session records unreadable", question: 1 });
		// 2 The owner is alive.
		assert.deepEqual(await ask("f", path, look(["no", "its session runs"])), { keep: "its owner is alive: its session runs", question: 2 });
		// 3 In use: a file open inside, a process inside, a lock.
		assert.deepEqual(await ask("f", path, look("yes", { openPaths: [join(path, "file")] })), { keep: "a process has a file open inside", question: 3 });
		assert.equal((await ask("f", path, look("yes", { cwds: null }))).question, 3, "a list that could not be read keeps");
		const locked = folder();
		writeFileSync(join(locked, "SingletonLock"), "");
		assert.deepEqual(await ask("f", locked, look()), { keep: "a lock is held inside", question: 3 });
		// A package manager's lockfile is no lock.
		const listed = folder();
		writeFileSync(join(listed, "yarn.lock"), "");
		assert.equal((await ask("f", listed, look())).act, "remove");
		// 4 Work saved nowhere else: a git checkout with no remote.
		const repo = folder();
		execFileSync("git", ["init", "-q", join(repo, "copy")]);
		assert.deepEqual(await ask("f", repo, look()), { keep: "a git checkout with no remote", question: 4 });
		// 5 Protected by the list in config; a list that cannot be read keeps.
		assert.deepEqual(await ask("f", path, look("yes", { protected: [path] })), { keep: `it is protected (${path})`, question: 5 });
		assert.deepEqual(await ask("f", path, look("yes", { protected: "not a list" })), { keep: "the protected list cannot be read", question: 5 });
		// 6 Not safe to touch: a link is no plain folder.
		const link = join(path, "..", "link");
		symlinkSync(path, link);
		assert.deepEqual(await ask("f", link, look()), { keep: "not a plain directory", question: 6 });
		// 7 Not idle past its mark: the rule's own, or the backstop when no owner is known.
		assert.deepEqual(await ask("busy", path, look()), { keep: "used within the last hour", question: 7 });
		// The backstop keep also names when it can lift (one-judge-lifts-at).
		const { liftsAt, liftsAtLow, ...backstop } = await ask("f", path, look("not mine"));
		assert.deepEqual(backstop, { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 });
		assert.ok(liftsAt > Date.now());
		// Low space would lift it 6 days sooner: a day after the change, not 7.
		assert.equal(Math.round(liftsAt - liftsAtLow), 6 * DAY);
	} finally {
		useRules(null);
	}
});

test("one-judge: waste goes on every run, a rebuildable thing only under pressure", async () => {
	withRules(folderRule("f"), folderRule("build", { rebuildable: true }));
	try {
		const path = folder();
		// Owner gone: waste, at once, however fresh.
		const gone = await ask("f", path, look());
		assert.equal(gone.act, "remove");
		assert.equal(gone.waste, true);
		assert.match(gone.remove, /its owner is gone, nothing uses it/);
		// No owner known, idle past the backstop: waste.
		const idle = await ask("f", path, look("not mine"), LATER);
		assert.equal(idle.waste, true);
		assert.match(idle.remove, /no owner is known and it is idle past the backstop/);
		// 8 Rebuildable with no owner known: kept with no pressure, goes under pressure, and is not waste.
		assert.deepEqual(await ask("build", path, look("not mine"), LATER), { keep: "it can be rebuilt, and space is not low", question: 8 });
		const pressed = await ask("build", path, look("not mine", { lowSpace: true }), LATER);
		assert.equal(pressed.waste, false);
		// A rebuildable thing whose owner is alive still goes under pressure, and only then.
		assert.equal((await ask("build", path, look(["no", "its session runs"]))).question, 8);
		assert.match((await ask("build", path, look(["no", "its session runs"], { lowSpace: true }))).remove, /it can be rebuilt and there is pressure/);
		// A rebuildable thing whose owner is gone is waste.
		assert.equal((await ask("build", path, look())).waste, true);
	} finally {
		useRules(null);
	}
});

test("one-judge: a check that fails or cannot run keeps", async () => {
	withRules(
		folderRule("throws", {
			idle: () => {
				throw new Error("idle could not be read");
			},
		}),
		folderRule("f"),
	);
	try {
		const kept = await ask("throws", folder(), look());
		assert.equal(kept.keep, "idle could not be read");
		assert.equal(kept.question, 7);
		const gone = await ask("f", join(tmpdir(), "no-such-folder"), look());
		assert.ok(gone.keep !== undefined && gone.error, "a folder that vanished keeps");
	} finally {
		useRules(null);
	}
});

test("one-judge: a process with a live owner is paused when CPU is hot and never ended, even when rebuildable", async () => {
	withRules(processRule("p"), processRule("rp", { rebuildable: true }));
	try {
		const procs = [
			{ pid: 400, ppid: 1, uid },
			{ pid: 401, ppid: 400, uid, command: "/x/worker --job" },
			{ pid: 402, ppid: 999, uid, command: "/x/worker --orphan" },
			{ pid: 403, ppid: 999, uid: uid + 1, command: "/x/worker" },
			{ pid: 404, ppid: 999, command: "/x/worker" },
		];
		const p = (pid, l = {}, kind = "p") => judge(kind, { ...procs.find((x) => x.pid === pid), pid, look: { procs, ...l }, now: Date.now() });
		// 1 No process list: the owner cannot be read.
		assert.deepEqual(await judge("p", { pid: 401, uid, look: { procs: null } }), { keep: "its owner cannot be read: the process list is unknown", question: 1 });
		// 2 Gone from the list: never taken as over.
		assert.deepEqual(await p(777), { keep: "the process is no longer in the list", question: 2 });
		// 5 Protected by name.
		assert.deepEqual(await p(402, { protected: ["worker --orphan"] }), { keep: "it is protected (worker --orphan)", question: 5 });
		// 6 Another user's, or a user that cannot be read.
		assert.deepEqual(await p(403), { keep: "a process of another user", question: 6 });
		assert.deepEqual(await p(404), { keep: "its user cannot be read", question: 6 });
		// A live owner: kept while CPU is cool, paused while it is hot, rebuildable or not; never ended.
		assert.deepEqual(await p(401), { keep: "its owner is alive: its parent process runs", question: 6 });
		for (const kind of ["p", "rp"]) {
			const hot = await p(401, { cpuHot: true, memHot: true }, kind);
			assert.equal(hot.act, "pause");
			assert.match(hot.pause, /paused, never ended/);
		}
		// Memory hot alone keeps it; a memory spell past its pause mark pauses it, so the spell ends.
		assert.equal((await p(401, { memHot: true })).question, 6);
		const long = await p(401, { memHot: true, memLong: true });
		assert.equal(long.act, "pause");
		assert.match(long.pause, /memory has stayed hot: paused, never ended/);
		// Owner gone: the rule's act.
		const orphan = await p(402);
		assert.equal(orphan.act, "end");
		assert.match(orphan.remove, /its owner is gone/);
	} finally {
		useRules(null);
	}
});

test("one-judge: only an inSessions rule reaches under an open session, in a memory spell alone, as a rebuildable thing; never the session", async () => {
	withRules(processRule("p"), processRule("spare", { owner: "none", inSessions: true }));
	try {
		const procs = [
			{ pid: 500, ppid: 1, uid, command: "/opt/claude --resume" },
			{ pid: 501, ppid: 500, uid, command: "node /srv/spare-server.mjs" },
		];
		const p = (pid, l = {}, kind = "p") => judge(kind, { ...procs.find((x) => x.pid === pid), look: { procs, ...l }, now: Date.now() });
		const guarded = { keep: "on the protected list: open sessions", question: 5 };
		// Any other rule: the open session guards its tree, however long memory stays hot.
		assert.deepEqual(await p(501, { memHot: true, memSpell: true, memLong: true }), guarded);
		// The inSessions rule: guarded under CPU heat, and reached in a memory spell, rebuildable so it goes under pressure alone.
		assert.deepEqual(await p(501, { cpuHot: true, memHot: true }, "spare"), guarded);
		const reached = await p(501, { memHot: true, memSpell: true }, "spare");
		assert.deepEqual([reached.act, reached.waste, reached.rebuildable], ["end", false, true]);
		assert.match(reached.remove, /under open sessions, it can be rebuilt and memory is hot/);
		// The session itself is never reached.
		assert.deepEqual(await p(500, { memHot: true, memSpell: true }, "spare"), guarded);
	} finally {
		useRules(null);
	}
});

test("one-judge: a process no rule matches is only named, never ended or paused", async () => {
	const view = withRules(processRule("p", { find: ({ processes }) => processes.filter((x) => x.command === "matched") }));
	try {
		const processes = [
			{ pid: 400, ppid: 1, uid, command: "/x/parent" },
			{ pid: 401, ppid: 400, uid, command: "/x/child" },
			{ pid: 402, ppid: 999, uid, command: "/x/unknown-orphan" },
			{ pid: 403, ppid: 999, uid, command: "matched" },
			{ pid: 404, ppid: 999, uid: uid + 1, command: "/x/other-user" },
		];
		const r = await processPass(view, { processes, look: { cpuHot: true, launchdJobs: async () => new Set() } });
		assert.deepEqual(r.p.goes.map((g) => [g.pid, g.act]), [[403, "end"]]);
		const unmatched = r["no-rule-process"];
		assert.equal(unmatched.candidates, 3, "only this user's processes no rule found");
		assert.deepEqual(unmatched.goes.map((g) => [g.pid, g.act]), [[400, "name"], [402, "name"]]);
	} finally {
		useRules(null);
	}
});

test("one-judge: every folder in the temp, scratch and code folders is judged, even when no rule matches", async () => {
	const root = mkdtempSync(join(tmpdir(), "backstop-"));
	for (const n of ["by-rule", "no-rule", "com.example.app"]) mkdirSync(join(root, n));
	writeFileSync(join(root, "a-file"), "");
	const view = withRules(folderRule("f", { find: ({ backstopRoots: [r] }) => [{ path: join(r, "by-rule") }], idle: () => "kept by its rule" }));
	try {
		const ctx = { backstopRoots: [root] };
		const finders = folderFinders(view, { ctx, look: () => look() });
		const r = await slowPass({ finders, cache: openCache(mkdtempSync(join(tmpdir(), "cache-"))), openFiles: async () => [] });
		assert.equal(r.candidates, 3, "each folder once: the rule's, and the two no rule found");
		assert.deepEqual(r.goes.map((g) => [g.path, g.rule]), [[join(root, "no-rule"), "no-rule-folder"]]);
		// The same owner questions and backstop: no owner known and changed lately keeps.
		assert.equal((await ask("no-rule-folder", join(root, "no-rule"), look("not mine"))).question, 7);
		assert.equal((await ask("no-rule-folder", join(root, "no-rule"), look(["no", "its session runs"]))).question, 2);
		assert.equal((await ask("no-rule-folder", join(root, "com.example.app"), look())).keep, "an app's own name");
	} finally {
		useRules(null);
	}
});

test("one-judge-low-space: while space is low an unowned folder goes once unchanged for a day, not the idle days", async () => {
	withRules(folderRule("f"));
	try {
		const path = folder();
		const unowned = (more) => look("not mine", more);
		// Two days on, with room: it waits for the idle days (7).
		assert.equal((await ask("f", path, unowned(), Date.now() + 2 * DAY)).question, 7);
		// Two days on, space low: past the one-day backstop, it goes.
		assert.equal((await ask("f", path, unowned({ lowSpace: true }), Date.now() + 2 * DAY)).act, "remove");
		// Half a day on, space low: still changed within the day.
		// It lifts a day after its change, not the idle days.
		const { liftsAt, liftsAtLow, ...young } = await ask("f", path, unowned({ lowSpace: true }), Date.now() + DAY / 2);
		assert.deepEqual(young, { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 });
		assert.ok(liftsAt <= Date.now() + DAY, `lifts within a day, not ${(liftsAt - Date.now()) / DAY} days`);
		assert.equal(liftsAtLow, liftsAt);
		// What keeps for good still keeps under low space: work saved nowhere else.
		const repo = folder();
		execFileSync("git", ["init", "-q", join(repo, "copy")]);
		assert.deepEqual(await ask("f", repo, unowned({ lowSpace: true }), Date.now() + 2 * DAY), { keep: "a git checkout with no remote", question: 4 });
	} finally {
		useRules(null);
	}
});

test("one-judge: a young unowned folder is kept by the backstop before its tree is walked, an app's own name by its name", async () => {
	withRules(folderRule("f"));
	const root = mkdtempSync(join(tmpdir(), "young-"));
	mkdirSync(join(root, "com.example.app"));
	try {
		const repo = folder();
		execFileSync("git", ["init", "-q", join(repo, "copy")]);
		// Changed lately and no owner known: the backstop keeps it, whatever is inside.
		assert.equal((await ask("f", repo, look("not mine"))).keep, "no owner is known, and it changed since the last restart and within the idle days");
		// An app's own name is the reason, young or old.
		assert.deepEqual(await ask("no-rule-folder", join(root, "com.example.app"), look("not mine")), { keep: "an app's own name", question: 6 });
	} finally {
		useRules(null);
	}
});

test("one-judge: a file flag that forbids removal keeps a folder that may otherwise go, read last", { skip: process.platform !== "darwin" }, async () => {
	withRules(folderRule("f"));
	const path = folder();
	const held = join(path, "held");
	writeFileSync(held, "x");
	execFileSync("chflags", ["uchg", held]);
	try {
		assert.deepEqual(await ask("f", path, look()), { keep: "the system protects it from removal", question: 6 });
	} finally {
		execFileSync("chflags", ["nouchg", held]);
		useRules(null);
	}
});

test("one-judge: the backstop roots are the temp folder, the scratch folder and each code folder that is not a checkout", async () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	for (const p of ["worktrees/a/.git", "worktrees/b/.git", "repos/lone/.git", "repos/notes"]) mkdirSync(join(home, p), { recursive: true });
	assert.deepEqual(await backstopRoots(home), [tmpdir(), platform.scratchRoot(), join(home, "worktrees")]);
});

test("one-judge-flags-last: the file flags are read only for a folder about to go, after the idle question", { skip: process.platform !== "darwin" }, async () => {
	withRules(folderRule("busy", { idle: () => "used within the last hour" }), folderRule("f"));
	const path = folder();
	execFileSync("/usr/bin/chflags", ["uchg", join(path, "file")]);
	try {
		// Kept for being busy: its flags are never read (one find(1) a folder was most of a walk's time).
		assert.deepEqual(await ask("busy", path, look()), { keep: "used within the last hour", question: 7 });
		// About to go: the flags still keep it.
		assert.deepEqual(await ask("f", path, look()), { keep: "the system protects it from removal", question: 6 });
	} finally {
		execFileSync("/usr/bin/chflags", ["nouchg", join(path, "file")]);
	}
});

test("one-judge-lifts-at: the backstop keep names when it can lift, its change plus the idle days", async () => {
	withRules(folderRule("f"));
	const path = folder();
	const v = await ask("f", path, look("not mine"));
	assert.equal(v.question, 7);
	const at = Math.max(...[path, join(path, "file")].map((p) => { const st = statSync(p); return Math.max(st.mtimeMs, st.ctimeMs); }));
	assert.ok(v.liftsAt >= at + 7 * DAY - 1 && v.liftsAt <= at + 7 * DAY + 1, String(v.liftsAt - at));
});
