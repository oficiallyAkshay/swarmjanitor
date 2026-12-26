// The maker of each item (src/makers.mjs): the app, its company, its type, its source, its agent and its session, taken
// from what the engine reads, `unknown` when nothing shows it, and never sent to metrics.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { logAct } from "../src/act.mjs";
import { FIELDS, MAKER_TYPES, TYPES, UNKNOWN, countable, gitSource, makerOf, unknownShare } from "../src/makers.mjs";
import { createMetrics } from "../src/metrics.mjs";
import { RULES_DIR } from "../src/rules.mjs";
import { createReport } from "../src/report.mjs";
import { git } from "./_lib/git.mjs";

const scratch = (name) => mkdtempSync(join(tmpdir(), `makers-${name}-`));
const noSource = () => UNKNOWN;

test("makers: every type has its own case, with all six fields", () => {
	const cases = {
		"test folder": { rule: "test-folders", path: "/t/runs/123-suite" },
		"work folder": { rule: "worktrees", path: "/w/checkout", agent: "desktop", session: "s-1" },
		"session scratch": { rule: "session-scratch", path: "/tmp/claude-501/abc", agent: "headless", session: "s-2" },
		"package cache": { rule: "dev-caches", path: "/data/caches/.npm/_cacache" },
		"browser copy": { rule: "playwright-browsers", path: "/data/caches/Library/Caches/ms-playwright/chromium-1" },
		process: { subject: "process", rule: "orphan-test-run", command: "/usr/local/bin/node runner.js" },
	};
	assert.deepEqual(Object.keys(cases).sort(), [...TYPES].sort());
	for (const [type, item] of Object.entries(cases)) {
		const m = makerOf(item, { source: noSource });
		assert.deepEqual(Object.keys(m), FIELDS);
		assert.equal(m.type, type);
	}
});

test("makers: the app and company come from the list, and an unknown stays unknown", () => {
	const known = makerOf({ rule: "playwright-browsers", path: "/x/ms-playwright/chromium-1" }, { source: noSource });
	assert.equal(known.app, "Playwright");
	assert.equal(known.company, "Microsoft");
	const desktop = makerOf({ rule: "worktrees", path: "/w/a", agent: "desktop", session: "s-9" }, { source: noSource });
	assert.deepEqual([desktop.app, desktop.company, desktop.agent, desktop.session], ["Claude", "Anthropic", "desktop", "s-9"]);
	const reader = makerOf({ rule: "worktrees", path: "/w/a", agent: "command 2" }, { source: noSource });
	assert.equal(reader.agent, "command");
	const none = makerOf({ rule: "temp-entries", path: "/tmp/a-folder" }, { source: noSource });
	assert.deepEqual([none.app, none.company, none.agent, none.session, none.source], Array(5).fill(UNKNOWN));
	assert.equal(makerOf({ rule: "not-a-rule", path: "/tmp/b" }, { source: noSource }).type, UNKNOWN);
	assert.equal(countable(none).known, false);
	assert.equal(countable(known).known, true);
});

test("makers: every rule file has a type from the list", () => {
	for (const f of readdirSync(RULES_DIR).filter((n) => n.endsWith(".mjs"))) {
		const rule = f.slice(0, -4);
		assert.ok(TYPES.includes(MAKER_TYPES[rule]), `${rule} has no type`);
	}
});

test("makers: the source is the folder's git remote without a sign-in part, and unknown without one", () => {
	const dir = scratch("src");
	git(dir, "init", "-q");
	assert.equal(gitSource(dir), UNKNOWN);
	git(dir, "remote", "add", "origin", "https://user:pw@example.test/acme/widgets.git");
	assert.equal(gitSource(dir), "example.test/acme/widgets");
	git(dir, "remote", "set-url", "origin", "git@example.test:acme/gadgets.git");
	assert.equal(gitSource(dir), "example.test/acme/gadgets");
	// a linked worktree reads the shared config
	git(dir, "commit", "-q", "--allow-empty", "-m", "x");
	const wt = join(scratch("wt"), "w");
	git(dir, "worktree", "add", "-q", wt);
	assert.equal(gitSource(wt), "example.test/acme/gadgets");
	assert.equal(gitSource(join(dir, "missing")), UNKNOWN);
	assert.equal(makerOf({ rule: "plain-copies", path: dir }).source, "example.test/acme/gadgets");
});

test("makers: each act line carries a maker, for a folder and for a process", async () => {
	const lines = [];
	const report = { act: (r) => lines.push(r) };
	const dir = scratch("act");
	mkdirSync(join(dir, "f"));
	const item = { path: join(dir, "f"), print: () => "x" };
	const rec = await logAct({ act: "remove", item, judged: null, rule: "test-folders", why: "w", verdict: { agent: "headless", session: "s-3" } }, { report, size: async () => 1 });
	assert.deepEqual(Object.keys(rec.maker), FIELDS);
	assert.deepEqual([rec.maker.agent, rec.maker.session, rec.maker.type], ["headless", "s-3", "test folder"]);
	const proc = { pid: 999999, startKey: "k", command: "/usr/bin/node a.js" };
	const held = await logAct({ act: "pause", proc, rule: "pause-bulk-work", why: "w" }, { report, processes: async () => [], alive: () => false });
	assert.equal(held.maker.type, "process");
	assert.equal(lines.length, 2);
});

test("makers: metrics see only a yes or no for the app, never a repository, session or path", async () => {
	const posts = [];
	let t = 0;
	const m = createMetrics({ dir: scratch("m"), on: true, version: "0.0.0", now: () => t, fetchImpl: async (u, init) => (posts.push(init.body), { ok: true }) });
	const maker = { app: "Playwright", company: "Microsoft", type: "browser copy", source: "example.test/secret-owner/secret-repo", agent: "desktop", session: "session-secret-77" };
	m.see({ act: { act: "remove", subject: "folder", target: "/data/hidden-path", rule: "x", done: true, maker } });
	m.see({ act: { act: "remove", subject: "folder", target: "/data/other-path", rule: "x", done: true, maker: { ...maker, app: UNKNOWN } } });
	t += 3_600_000;
	await m.flush();
	const body = posts.join("");
	for (const secret of ["secret-repo", "secret-owner", "session-secret", "secret-path", "hidden-path", "Playwright", "Microsoft"]) assert.ok(!body.includes(secret), `${secret} left`);
	const usage = JSON.parse(posts[0]).batch.find((e) => e.event === "usage_hourly");
	assert.equal(usage.properties.acts_known, 1);
	assert.equal(usage.properties.acts_unknown, 1);
});

test("makers: the share of cleared space with an unknown app is counted, and the day line gives it", async () => {
	assert.equal(unknownShare([{ freedBytes: 90, maker: { app: "Claude" } }, { freedBytes: 10, maker: { app: UNKNOWN } }]), 0.1);
	assert.equal(unknownShare([]), null);
	const lines = [];
	let t = 0;
	const report = createReport({ log: (l) => lines.push(l), notify: () => {}, now: () => t, sizes: async () => new Map(), marks: { dayMs: 1000, dayWaitMs: 0, diskEveryMs: 1e9, staysMs: 1e9, alertEveryMs: 1e9, holders: 5, heldMax: 10 } });
	report.act({ rule: "a", done: true, freedBytes: 75, maker: { app: "Claude" } });
	report.act({ rule: "a", done: true, freedBytes: 25, maker: { app: UNKNOWN } });
	report.sawFast({ kept: [], unmatched: [] });
	t = 2000;
	await report.tick({ diskLow: false, hot: false, freeBytes: 1e9 });
	await report.settled();
	const day = lines.find((l) => l.day)?.day;
	assert.equal(day.unknownShare, 0.25);
	assert.equal(day.acts.a.unknownBytes, 25);
});

test("makers: every developer cache folder and every rule that names its tool has an app", async () => {
	const { devCacheDirs } = await import("../src/platform/darwin.mjs");
	for (const path of devCacheDirs) {
		const m = makerOf({ rule: "dev-caches", path }, { source: noSource });
		assert.notEqual(m.app, UNKNOWN, `no app for a developer cache folder: ${path.split("/").slice(-2).join("/")}`);
	}
	const hf = makerOf({ rule: "dev-caches", path: "/h/.cache/huggingface" }, { source: noSource });
	assert.deepEqual([hf.app, hf.company], ["Hugging Face", "Hugging Face"]);
	const nm = (rule, path) => makerOf({ rule, path }, { source: noSource });
	assert.equal(nm("idle-node-modules", "/w/a/node_modules").app, "npm");
	assert.equal(nm("rebuildable-folders", "/w/a/.build").app, "Swift");
	assert.equal(nm("module-caches", "/c/abc123").app, "npm");
	assert.equal(nm("dead-test-runs", "/t/1234-run").app, "Node");
	assert.equal(nm("worktrees", "/w/checkout").app, "Git");
});

test("makers: a rule's own app never replaces the app an owner reader named", () => {
	const m = makerOf({ rule: "worktrees", path: "/w/checkout", agent: "desktop", session: "s-3" }, { source: noSource });
	assert.deepEqual([m.app, m.company], ["Claude", "Anthropic"]);
	const board = makerOf({ rule: "worktrees", path: "/w/checkout", agent: "board 1" }, { source: noSource });
	assert.equal(board.app, "Git");
	assert.equal(board.agent, "board");
	assert.equal(nm2("temp-entries", "/tmp/entry").app, UNKNOWN);
	function nm2(rule, path) {
		return makerOf({ rule, path }, { source: noSource });
	}
});
