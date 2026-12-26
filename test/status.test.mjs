// The status file for the light Mac app (src/status.mjs): after a slow-loop walk, per agent, session and kind, the
// folders clearable now, waiting for the backstop, never clearable, and kept for now.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { useRules } from "../src/judge.mjs";
import { folderFinders } from "../src/rules.mjs";
import { slowPass } from "../src/slow.mjs";
import { STATUS_LIST_MAX, loadStore, saveStore, sizeStore, stateOf, statusFile, statusRows, writeStatus } from "../src/status.mjs";

const folderRule = (name, find) => ({ name, about: "a test folder", subject: "folder", owner: "session", rebuildable: false, act: "remove", marks: {}, idle: () => null, find });

/** An owner reader named like the real ones, answering by the folder's last name. */
const reader = (name, answers) => Object.assign(({ path }) => answers[path.split("/").pop()] ?? "not mine", { reader: name });

test("status-rows: each folder lands in its agent, session and kind row, in its state", async () => {
	const root = mkdtempSync(join(tmpdir(), "status-"));
	const made = {};
	for (const n of ["over", "alive", "fresh", "guarded", "open", "loose"]) {
		made[n] = join(root, n);
		mkdirSync(made[n]);
		writeFileSync(join(made[n], "file"), "x");
	}
	const rule = folderRule("built", () => ["over", "alive", "fresh", "guarded", "open"].map((n) => ({ path: made[n], id: n === "fresh" ? undefined : `s-${n}` })));
	const view = { rules: new Map([[rule.name, { rule, on: true, marks: {} }]]) };
	useRules(() => view);
	try {
		const owners = [reader("desktop", { over: "yes", alive: ["no", "its session runs"], guarded: "yes", open: "yes" })];
		const look = () => ({ owners, cwds: [], openPaths: [], procs: [], protected: [made.guarded] });
		const finders = folderFinders(view, { ctx: { backstopRoots: [root] }, look });
		const status = statusRows();
		const cache = openCache(mkdtempSync(join(tmpdir(), "cache-")));
		const walk = () => slowPass({ finders, cache, openFiles: async () => [join(made.open, "file")], onSeen: status.seen });
		await walk();
		const row = (agent, session, kind) => status.rows().find((r) => r.agent === agent && r.session === session && r.kind === kind);
		assert.deepEqual(row("desktop", "s-over", "built").clearable, [made.over]);
		assert.deepEqual(row("desktop", "s-alive", "built").kept, [made.alive]);
		assert.deepEqual(row("desktop", "s-guarded", "built").never, [made.guarded]);
		// No owner known and changed just now: it waits for the backstop.
		assert.deepEqual(row(null, null, "built").backstop, [made.fresh]);
		assert.deepEqual(row(null, null, "no-rule-folder").backstop, [made.loose]);
		// Open files are read before the judge: in use, so kept, under its session with no agent read.
		assert.deepEqual(row(null, "s-open", "built").kept, [made.open]);

		// A second walk serves the kept verdicts from the cache, and they keep their rows.
		const again = statusRows();
		await slowPass({ finders, cache, openFiles: async () => [join(made.open, "file")], onSeen: again.seen });
		assert.deepEqual(again.rows(), status.rows());

		writeStatus(root, status.rows(), new Date(0));
		const file = JSON.parse(readFileSync(statusFile(root), "utf8"));
		assert.equal(file.at, "1970-01-01T00:00:00.000Z");
		assert.deepEqual(file.rows, status.rows());
	} finally {
		useRules(null);
	}
});

test("status-state: the judge's questions map to the four states", () => {
	assert.equal(stateOf({ remove: "x" }), "clearable");
	assert.equal(stateOf({ keep: "it is protected (/p)", question: 5 }), "never");
	assert.equal(stateOf({ keep: "not a plain directory", question: 6 }), "never");
	assert.equal(stateOf({ keep: "used within the last hour", question: 7 }), "kept");
	assert.equal(stateOf({ keep: "its rule is off" }), "kept");
	// The canary's folders carry no rule and are left out.
	const s = statusRows();
	s.seen({ path: "/c" }, {});
	assert.deepEqual(s.rows(), []);
});

test("status-small: a row lists at most STATUS_LIST_MAX folders a state, and counts them all", () => {
	const s = statusRows();
	for (let i = 0; i < 5000; i++) s.seen({ path: `/t/f${i}`, rule: "no-rule-folder" }, { keep: "its owner cannot be read", question: 1 });
	s.seen({ path: "/t/go", rule: "no-rule-folder" }, {});
	const [row] = s.rows();
	assert.deepEqual(row.counts, { clearable: 1, backstop: 0, never: 0, kept: 5000 });
	assert.equal(row.kept.length, STATUS_LIST_MAX);
	assert.deepEqual(row.kept.slice(0, 2), ["/t/f0", "/t/f1"]);
	assert.deepEqual(row.clearable, ["/t/go"]);
});

test("status-bytes: a row sums the bytes the walk measured, and counts the folders it measured", () => {
	const s = statusRows();
	s.seen({ path: "/t/a", rule: "built" }, { bytes: 100 });
	s.seen({ path: "/t/b", rule: "built" }, { bytes: 50 });
	s.seen({ path: "/t/c", rule: "built" }, {});
	s.seen({ path: "/t/d", rule: "built" }, { keep: "its rule is off" });
	const [row] = s.rows();
	assert.deepEqual(row.bytes, { clearable: 150, backstop: 0, never: 0, kept: 0 });
	assert.deepEqual(row.sized, { clearable: 2, backstop: 0, never: 0, kept: 0 });
	assert.deepEqual(row.counts, { clearable: 3, backstop: 0, never: 0, kept: 1 });
});

test("status-store: a partial walk merges into the last status, keeps sizes and owners, and drops folders that are gone", () => {
	const root = mkdtempSync(join(tmpdir(), "status-store-"));
	const make = (n) => {
		const p = join(root, n);
		mkdirSync(p);
		return p;
	};
	const [a, b, c] = ["a", "b", "c"].map(make);
	const store = loadStore(root);
	const first = statusRows({ store });
	first.seen({ path: a, rule: "worktrees", id: "s-a" }, { agent: "desktop", bytes: 500 });
	first.seen({ path: b, rule: "built" }, { keep: "in use", question: 3 });
	first.seen({ path: c, rule: "built" }, { keep: "its owner is alive", question: 2, agent: "desktop", session: "s-c" });
	saveStore(root, store);
	writeStatus(root, first.rows({ full: true }));

	// A later walk reads the store back and sees only `a`, now with no size and no reader.
	rmSync(c, { recursive: true });
	const next = loadStore(root);
	const part = statusRows({ store: next });
	part.seen({ path: a, rule: "worktrees", id: "s-a" }, { keep: "in use", question: 3 });
	const rows = part.rows();
	const row = (kind) => rows.find((r) => r.kind === kind);
	// `a` keeps the size and agent an earlier walk measured; `b` is kept from the last status; `c` is gone.
	assert.deepEqual([row("worktrees").agent, row("worktrees").session, row("worktrees").bytes.kept, row("worktrees").sized.kept], ["desktop", "s-a", 500, 1]);
	assert.deepEqual(row("built").kept, [b]);
	assert.equal(rows.flatMap((r) => r.kept).includes(c), false);
	// Sizes the report measured fill the folders it names; an unknown path is ignored.
	sizeStore(next, new Map([[b, 70], [join(root, "nope"), 9]]));
	assert.equal(statusRows({ store: next }).rows().find((r) => r.kind === "built").bytes.kept, 70);
	// A full walk drops every folder it did not see.
	assert.equal(part.rows({ full: true }).some((r) => r.kind === "built"), false);
	// With no reader, a worktree is its own session by its folder name.
	const bare = statusRows();
	bare.seen({ path: join(root, "wt-1"), rule: "worktrees" }, {});
	assert.equal(bare.rows()[0].session, "wt-1");
});

test("status-why: each listed folder records the judge's own reason, and a bare flag records none", () => {
	const s = statusRows();
	s.seen({ path: "/a", rule: "built" }, { remove: "its session is over" });
	s.seen({ path: "/b", rule: "built" }, { remove: true });
	s.seen({ path: "/c", rule: "built" }, { keep: "it holds unsaved work", question: 4 });
	const [row] = s.rows();
	assert.deepEqual(row.reasons, ["its session is over", "it holds unsaved work"]);
	assert.deepEqual(row.why.clearable, [0, null]);
	assert.deepEqual(row.why.kept, [1]);
});

test("a live rule id and a board root name the agent and session of a folder", () => {
	const s = statusRows({ boardRoots: ["/boards/b1/wt"] });
	s.seen({ path: "/x/scratch-1", rule: "session-scratch" }, { remove: true });
	s.seen({ path: "/boards/b1/wt/run-7", rule: "finished-board-runs" }, { remove: true });
	s.seen({ path: "/boards/b1/wt/repo/run-8", rule: "worktrees" }, { remove: true });
	s.seen({ path: "/other/run-9", rule: "closed-ticket-folders" }, { remove: true });
	s.seen({ path: "/cache/uv/x", rule: "uv-cache-entries" }, { remove: true });
	const get = (p) => s.rows().find((r) => r.clearable.includes(p));
	const pair = (p) => [get(p).agent, get(p).session];
	assert.deepEqual(pair("/x/scratch-1"), [null, "scratch-1"]);
	assert.deepEqual(pair("/boards/b1/wt/run-7"), ["board", "run-7"]);
	assert.deepEqual(pair("/boards/b1/wt/repo/run-8"), ["board", "run-8"]);
	assert.deepEqual(pair("/other/run-9"), ["board", "run-9"]);
	assert.deepEqual(pair("/cache/uv/x"), [null, null]);
});
