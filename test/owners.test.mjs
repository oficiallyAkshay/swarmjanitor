/**
 * test/owners.test.mjs — the owner readers every rule and the judge ask
 * (src/owners/): board runs, the process list, and the set that loads them all.
 * The desktop, headless and command readers have their own cases in
 * test/judge.test.mjs.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { boardOwner, runFolder } from "../src/owners/board.mjs";
import { loadOwners, newAnswers } from "../src/owners/index.mjs";
import { processOwner } from "../src/owners/process.mjs";
import { mentionIndex, shortScratchesOf } from "../src/owners/transcripts.mjs";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";

const { DatabaseSync } = process.getBuiltinModule("node:sqlite");

// The board's runs table, as the board writes it (only the columns the reader reads matter).
function makeBoard(root, runs) {
	const db = join(root, "work.db");
	const worktrees = join(root, "wt");
	mkdirSync(worktrees, { recursive: true });
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, ticket TEXT NOT NULL, job TEXT NOT NULL, lane TEXT, state TEXT NOT NULL, claim_until INTEGER, started INTEGER NOT NULL, ended INTEGER)");
	d.exec("DELETE FROM runs");
	const add = d.prepare("INSERT INTO runs (id, ticket, job, state, started) VALUES (?, ?, 'build', ?, 1)");
	for (const [id, state] of runs) add.run(id, id.split("#")[0], state);
	d.close();
	return { db, worktrees };
}

test("board: a live or waiting run keeps its worktree, an ended one is over, an unknown or vanished one is not mine", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-board-"));
	const board = makeBoard(root, [
		["ABC-1#100-1", "running"],
		["ABC-2#200-2", "waiting"],
		["ABC-3#300-3", "done"],
		["ABC-4#400-4", "cancelled"],
	]);
	const wt = (repo, id) => join(board.worktrees, repo, runFolder(id));
	const ask = boardOwner({ boards: [board] });
	assert.equal(runFolder("ABC-1#100-1"), "ABC-1-100-1");
	assert.deepEqual(ask({ path: wt("app", "ABC-1#100-1") }), ["no", "its board run is live"]);
	assert.deepEqual(ask({ path: join(wt("app", "ABC-1#100-1"), "src", "x") }), ["no", "its board run is live"]);
	assert.deepEqual(ask({ path: wt("app", "ABC-2#200-2") }), ["no", "its board run is live"], "a waiting run is paused, not over");
	assert.equal(ask({ path: wt("app", "ABC-3#300-3") }), "yes");
	assert.equal(ask({ path: wt("app", "ABC-4#400-4") }), "yes");
	assert.equal(ask({ path: wt("app", "ABC-9#900-9") }), "not mine", "no run of that name");
	assert.equal(ask({ path: join(root, "elsewhere") }), "not mine", "outside the board's worktrees");
	// The run's row is gone from the board's records: never taken as over.
	makeBoard(root, [["ABC-1#100-1", "running"]]);
	assert.equal(boardOwner({ boards: [board] })({ path: wt("app", "ABC-3#300-3") }), "not mine");
});

test("board: a records file that cannot be read throws, so every item is kept", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-board-bad-"));
	writeFileSync(join(root, "work.db"), "not a database");
	assert.throws(() => boardOwner({ boards: [{ db: join(root, "work.db"), worktrees: join(root, "wt") }] }));
	assert.throws(() => boardOwner({ boards: [{ db: join(root, "none.db"), worktrees: join(root, "wt") }] }));
});

const procs = [
	{ pid: 1, ppid: 0, command: "/sbin/launchd" },
	{ pid: 50, ppid: 1, command: "claude -p build" },
	{ pid: 51, ppid: 50, command: "chrome --headless=new" },
	{ pid: 60, ppid: 1, command: "chrome --headless=new" },
	{ pid: 61, ppid: 60, command: "chrome --type=renderer" },
	{ pid: 70, ppid: 999, command: "node test-runner" },
];

test("process: an orphaned process is over by the process list alone; a live parent keeps; a gone process is not mine", () => {
	const ask = processOwner({ procs });
	assert.deepEqual(ask({ pid: 51 }), ["no", "its parent process runs"]);
	assert.deepEqual(ask({ pid: 60 }), ["yes", "its parent process is gone"]);
	assert.deepEqual(ask({ pid: 61 }), ["no", "its parent process runs"], "a child of an orphan goes with its tree, not alone");
	assert.deepEqual(ask({ pid: 70 }), ["yes", "its parent process is gone"]);
	assert.deepEqual(ask({ pid: 51, sessionPid: 50 }), ["no", "its parent process runs"]);
	assert.deepEqual(ask({ pid: 51, sessionPid: 40 }), ["yes", "its session process is gone"]);
	assert.equal(ask({ pid: 404 }), "not mine", "a process that vanished is never over");
	assert.throws(() => processOwner({ procs: null }), /process list/);
});

test("process: a failed record reader never blocks memory relief", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-proc-"));
	const answers = newAnswers();
	// The record readers fail (an unreadable board), so the record set is null...
	const owners = loadOwners({ boards: [{ db: join(root, "none.db"), worktrees: root }], headlessDir: root, historyDir: root, sessionsDir: join(root, "records"), registryPath: null, cache: openCache(join(root, "cache")), alive: () => false, answers });
	assert.equal(owners, null);
	assert.deepEqual(answers.unreadable, ["board"]);
	// ...while the process list alone still names the orphan.
	assert.deepEqual(processOwner({ procs })({ pid: 60 }), ["yes", "its parent process is gone"]);
});

test("owners: the loaded set asks board runs beside the desktop and headless readers, each counted", async () => {
	const root = mkdtempSync(join(tmpdir(), "sj-set-"));
	const board = makeBoard(root, [["ABC-5#500-5", "done"]]);
	const answers = newAnswers();
	const owners = loadOwners({ boards: [board], headlessDir: root, historyDir: root, sessionsDir: join(root, "records"), registryPath: null, cache: openCache(join(root, "cache")), alive: () => false, answers });
	assert.deepEqual(
		owners.map((o) => o.reader),
		["desktop", "headless", "board"],
	);
	const path = join(board.worktrees, "app", runFolder("ABC-5#500-5"));
	const said = await Promise.all(owners.map((o) => o({ path })));
	assert.deepEqual(said, ["not mine", "not mine", "yes"]);
	assert.equal(answers.readers.board.over, 1);
	// No boards set: the reader is left out.
	assert.deepEqual(
		loadOwners({ headlessDir: root, historyDir: root, sessionsDir: join(root, "records"), registryPath: null, cache: openCache(join(root, "cache2")), alive: () => false }).map((o) => o.reader),
		["desktop", "headless"],
	);
});

test("headless: a session folder that cannot be listed gives no owners, so every item is kept", { skip: (process.platform === "win32" || process.getuid?.() === 0) && "the folder stays readable" }, () => {
	const root = mkdtempSync(join(tmpdir(), "owners-"));
	const headlessDir = join(root, "sessions");
	mkdirSync(headlessDir);
	chmodSync(headlessDir, 0o000);
	try {
		const answers = newAnswers();
		assert.equal(loadOwners({ headlessDir, historyDir: root, sessionsDir: join(root, "records"), registryPath: null, cache: openCache(join(root, "cache")), alive: () => false, answers }), null);
		assert.deepEqual(answers.unreadable, ["headless"]);
	} finally {
		chmodSync(headlessDir, 0o700);
	}
});

test("owners: each look lists the transcripts again, so one made after an engine's first walk still keeps the folder it names", { skip: process.platform === "win32" && "paths in transcripts are slashes" }, async () => {
	const root = mkdtempSync(join(tmpdir(), "sj-relist-"));
	const wt = join(root, "w", "job");
	const history = join(root, "projects", "-w");
	mkdirSync(wt, { recursive: true });
	mkdirSync(history, { recursive: true });
	writeFileSync(join(root, "7.json"), JSON.stringify({ pid: 7, sessionId: "over", cwd: wt, entrypoint: "sdk-cli" }));
	writeFileSync(join(history, "over.jsonl"), `${JSON.stringify({ cwd: wt })}\n`);
	// The engine holds one cache for as long as it runs; each walk loads the readers again.
	const cache = openCache(join(root, "cache"));
	const look = () => loadOwners({ headlessDir: root, historyDir: join(root, "projects"), sessionsDir: join(root, "records"), registryPath: null, cache, alive: () => false });
	const headless = (owners) => owners.find((o) => o.reader === "headless");
	assert.equal(await headless(look())({ path: wt }), "yes", "only its own transcript names it");
	writeFileSync(join(history, "other.jsonl"), `${JSON.stringify({ cwd: wt })}\n`);
	assert.equal(await headless(look())({ path: wt }), "not mine", "another session's transcript, made since the first look, names it");
});

test("owners: a transcript line longer than one read piece is read whole, and only what was added is read next time", () => {
	const root = mkdtempSync(join(tmpdir(), "sj-long-"));
	const file = join(root, "-w", "one.jsonl");
	mkdirSync(join(root, "-w"));
	const line = (n, pad = 0) => `${JSON.stringify({ sessionId: "one", pad: "x".repeat(pad), scratchpadDirectory: `/t/s/${n}/scratchpad` })}\n`;
	// The first number is behind 700,000 characters on its own line; the last line has no end yet.
	writeFileSync(file, `${line(11, 700_000)}${line(22)}${line(33).slice(0, -1)}`);
	const cache = openCache(join(root, "cache"));
	assert.deepEqual(shortScratchesOf({ historyDir: root, cache }, "one", ["/w"]), { own: "22", all: ["11", "22"] });
	writeFileSync(file, `${line(11, 700_000)}${line(22)}${line(33)}${line(44, 300_000)}`);
	assert.deepEqual(shortScratchesOf({ historyDir: root, cache }, "one", ["/w"]), { own: "44", all: ["11", "22", "33", "44"] });
	assert.equal(cache.data.short[file].at, Buffer.byteLength(line(11, 700_000) + line(22) + line(33) + line(44, 300_000)));
});

test("owners: the names and numbers kept from transcripts hold none of the text they were read from", () => {
	setFlagsFromString("--expose-gc");
	const gc = runInNewContext("gc");
	const root = mkdtempSync(join(tmpdir(), "sj-held-"));
	const cache = openCache(join(root, "cache"));
	mkdirSync(join(root, "-w"));
	// 40 transcripts of 1 MB each, every one naming one folder under /w/many and one short scratch number.
	const FILES = 40;
	// Names and numbers longer than 12 characters: a shorter piece is copied anyway.
	const number = (i) => String(1_000_000_000_000_000 + i);
	for (let i = 0; i < FILES; i++) {
		const pad = JSON.stringify({ sessionId: `s${i}`, pad: "x".repeat(1_000_000) });
		writeFileSync(join(root, "-w", `s${i}.jsonl`), `${pad}\n${JSON.stringify({ sessionId: `s${i}`, cwd: `/w/many/a-long-folder-name-${i}`, scratchpadDirectory: `/t/s/${number(i)}/scratchpad` })}\n`);
	}
	gc();
	const before = process.memoryUsage().heapUsed;
	const named = mentionIndex({ historyDir: root, cache }, [{ dir: "/w/many", depth: 1 }]);
	// A folder no transcript names: every transcript is read.
	assert.equal(named("/w/many/never-named", 0), false);
	assert.equal(named("/w/many/a-long-folder-name-3", 0), true);
	for (let i = 0; i < FILES; i++) assert.deepEqual(shortScratchesOf({ historyDir: root, cache }, `s${i}`, ["/w"]).all, [number(i)]);
	gc();
	const grew = (process.memoryUsage().heapUsed - before) / 2 ** 20;
	// Text held by a kept name would be about 40 MB.
	assert.ok(grew < 8, `the heap grew ${grew.toFixed(1)} MB`);
	// The index is still in use: what it holds counts.
	assert.ok(named);
});
