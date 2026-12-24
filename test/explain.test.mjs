// `swarmjanitor explain` names an item's rule, owner, verdict and why; `preview` lists what a run would do and
// does nothing (src/explain.mjs). Both ask the same rules and judge the loops ask.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { explainFolder, explainProcess, formatExplain, formatPreview, preview } from "../src/explain.mjs";
import { useRules } from "../src/judge.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const uid = process.getuid();

const folder = (root, name) => {
	const path = join(root, name);
	mkdirSync(path);
	writeFileSync(join(path, "file"), "x");
	return path;
};

/** One folder rule that finds `paths`, one process rule that finds pid 4242; the judge runs both. */
function setup(paths) {
	const folderRule = { name: "test-folders", about: "a test folder", subject: "folder", owner: "session", rebuildable: false, act: "remove", marks: {}, idle: () => null, find: () => paths.map((path) => ({ path })) };
	const processRule = { name: "test-orphans", about: "a test process", subject: "process", owner: "parent", rebuildable: false, act: "end", marks: {}, idle: () => null, find: ({ processes }) => processes.filter((p) => p.pid === 4242) };
	const view = { rules: new Map([folderRule, processRule].map((rule) => [rule.name, { rule, on: true, marks: {} }])), protected: [] };
	useRules(() => view);
	return view;
}

/** The session reader: the folder named `alive` has a live session, every other one is over. */
const reader = Object.assign(({ path }) => (path.endsWith("alive") ? ["no", "its session runs"] : "yes"), { reader: "desktop" });
const look = () => ({ owners: [reader], cwds: [], openPaths: [], procs: [] });
const procs = [
	{ pid: 4242, ppid: 999_999, uid, started: 0, command: "/opt/tool/orphan --serve" },
	{ pid: 500, ppid: 1, uid: uid + 1, started: 0, command: "/usr/sbin/otherd" },
	{ pid: 600, ppid: 4242, uid, started: Date.now(), command: "/opt/tool/child" },
];
const noOpen = async () => [];

test("explain-folder: prints the rule, owner, verdict and why of a folder that goes and one that is kept", async () => {
	const root = mkdtempSync(join(tmpdir(), "explain-"));
	const goes = folder(root, "done");
	const kept = folder(root, "alive");
	const view = setup([goes, kept]);
	try {
		const a = await explainFolder(goes, { view, look, openFiles: noOpen });
		assert.equal(a.rule, "test-folders");
		assert.equal(a.owner, "desktop");
		assert.equal(a.verdict, "clearable");
		assert.match(a.why, /^rule test-folders: a test folder; its owner is gone/);
		const b = await explainFolder(kept, { view, look, openFiles: noOpen });
		assert.deepEqual({ ...b, target: null }, { subject: "folder", target: null, rule: "test-folders", owner: "desktop", verdict: "kept", why: "its owner is alive: its session runs", question: 2 });
		assert.equal(formatExplain(b), `folder: ${kept}\nrule: test-folders\nowner: desktop\nverdict: kept\nwhy: its owner is alive: its session runs (question 2)\n`);
		// Held open: question 3, as the slow loop asks it.
		const held = await explainFolder(goes, { view, look, openFiles: async () => [join(goes, "file")] });
		assert.deepEqual([held.verdict, held.question], ["kept", 3]);
		// A folder no rule finds, and one no rule may reach.
		assert.equal((await explainFolder(join(root, "elsewhere"), { view, look, openFiles: noOpen })).verdict, "not a candidate");
		const never = await explainFolder(join(process.env.HOME, "Downloads"), { view, look, openFiles: noOpen });
		assert.equal(never.verdict, "never");
		assert.match(never.why, /^no rule reaches/);
	} finally {
		useRules(null);
	}
});

test("explain-process: a process a rule finds, one no rule finds, and one of another user", async () => {
	const view = setup([]);
	try {
		const a = await explainProcess(4242, { view, processes: procs, look: { launchdJobs: async () => new Set() } });
		assert.deepEqual(a, { subject: "process", target: "4242 (orphan)", rule: "test-orphans", owner: "parent process 999999", verdict: "clearable", why: "rule test-orphans: a test process; its owner is gone" });
		const child = await explainProcess(600, { view, processes: procs, look: { launchdJobs: async () => new Set() } });
		assert.deepEqual([child.rule, child.verdict, child.why], ["no-rule-process", "kept", "its owner is alive: its parent process runs"]);
		const other = await explainProcess(500, { view, processes: procs, look: { launchdJobs: async () => new Set() } });
		assert.deepEqual([other.rule, other.verdict], [null, "never"]);
		assert.equal((await explainProcess(7, { view, processes: procs, look: { launchdJobs: async () => new Set() } })).why, "no such process");
	} finally {
		useRules(null);
	}
});

test("preview: lists what a run would do and does nothing", async () => {
	const root = mkdtempSync(join(tmpdir(), "preview-"));
	const goes = folder(root, "done");
	const kept = folder(root, "alive");
	const view = setup([goes, kept]);
	try {
		const rows = await preview(view, { processes: procs, look, processLook: { launchdJobs: async () => new Set() }, openFiles: noOpen });
		assert.deepEqual(
			rows.map((r) => [r.act, r.subject, r.target, r.rule]),
			[
				["end", "process", "4242 (orphan)", "test-orphans"],
				["remove", "folder", goes, "test-folders"],
			],
		);
		assert.match(rows[1].why, /its owner is gone/);
		assert.ok(existsSync(goes), "preview removed nothing");
		assert.match(formatPreview(rows), /^A run now would make 2 acts; preview made none:\nend process 4242 \(orphan\) \[test-orphans\]: /);
		assert.equal(formatPreview([]), "A run now would do nothing.\n");
	} finally {
		useRules(null);
	}
});

test("cli-explain: the commands run on this Mac and print their lines", () => {
	const root = mkdtempSync(join(tmpdir(), "cli-explain-"));
	const env = { ...process.env, HOME: root };
	const e = spawnSync(process.execPath, [BIN, "explain", root], { encoding: "utf8", env, timeout: 60_000 });
	assert.equal(e.status, 0, e.stderr);
	assert.match(e.stdout, /^folder: .*\nrule: .*\nowner: .*\nverdict: .*\nwhy: .*\n$/);
	const p = spawnSync(process.execPath, [BIN, "explain", String(process.pid)], { encoding: "utf8", env, timeout: 60_000 });
	assert.equal(p.status, 0, p.stderr);
	assert.match(p.stdout, new RegExp(`^process: ${process.pid} \\(node[^)]*\\)\\nrule: no-rule-process\\n`));
	const v = spawnSync(process.execPath, [BIN, "preview"], { encoding: "utf8", env, timeout: 120_000 });
	assert.equal(v.status, 0, v.stderr);
	assert.match(v.stdout, /^A run now would (do nothing\.|make \d+ acts?; preview made none:)\n/);
	assert.equal(spawnSync(process.execPath, [BIN, "explain"], { env }).status, 64);
});

test("explain-backstop: a folder no owner reader knows, changed lately, waits for the backstop", async () => {
	const root = mkdtempSync(join(tmpdir(), "explain-backstop-"));
	const unknown = folder(root, "orphan");
	const view = setup([unknown]);
	try {
		const none = () => ({ owners: [() => "not mine"], cwds: [], openPaths: [], procs: [] });
		const e = await explainFolder(unknown, { view, look: none, openFiles: noOpen });
		assert.equal(e.verdict, "backstop");
	} finally {
		useRules(null);
	}
});
