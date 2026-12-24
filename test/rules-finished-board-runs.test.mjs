// The finished-board-runs rule: a folder of a board run that is over goes, a live run's folder and a folder no run
// names stay, and a repository folder is looked into one level. Real files and a real records file under a made-up root.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { boardOwner } from "../src/owners/board.mjs";
import { RULES_DIR, createRegistry } from "../src/rules.mjs";
import { board } from "./_lib/plant.mjs";

const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());

const NAME = "finished-board-runs";
const DAY = 86_400_000;

/** Finds and judges: `{ name: verdict }` for every candidate, with `parent` (a repository folder) in front of it. */
async function sweep(boards, root) {
	const { rule, marks } = registry.current().rules.get(NAME);
	const found = await rule.find({ boards }, marks);
	const owner = boardOwner({ boards });
	const out = {};
	for (const c of found) {
		const rel = c.path.slice(realpathSync(root).length + 1).replace("worktrees/", "");
		out[rel] = await judge(NAME, { ...c, now: Date.now() + 20 * DAY, look: { cwds: [], procs: [], openPaths: [], owners: [async (i) => owner(i)] } });
	}
	return out;
}

const newRoot = () => realpathSync(mkdtempSync(join(tmpdir(), "board-runs-")));

test("finished-board-runs: loads and is on", () => {
	assert.deepEqual(registry.current().refused.filter((r) => r.file.startsWith(NAME)), []);
	assert.equal(registry.current().rules.get(NAME).rule.on, true);
});

test("finished-board-runs: finds nothing with no board set", async () => {
	const { rule, marks } = registry.current().rules.get(NAME);
	assert.deepEqual(await rule.find({}, marks), []);
});

test("finished-board-runs: sorts runs: a finished one goes, a live and a waiting one stay", async () => {
	const root = newRoot();
	const boards = [board(root, { "run-done": "done", "run-failed": "failed", "run-live": "running", "run-wait": "waiting" })];
	const v = await sweep(boards, root);
	assert.equal(v["run-done"].keep, undefined);
	assert.equal(v["run-failed"].keep, undefined);
	assert.ok(v["run-live"].keep, "a live run keeps its folder");
	assert.ok(v["run-wait"].keep, "a waiting run is paused, not over");
});

test("finished-board-runs: a folder no run names is kept, and a repository folder is looked into", async () => {
	const root = newRoot();
	const boards = [board(root, { "run-old": "done", "run-now": "running" })];
	mkdirSync(join(root, "worktrees", "stray"));
	mkdirSync(join(root, "worktrees", "repo-a", "run-old"), { recursive: true });
	mkdirSync(join(root, "worktrees", "repo-a", "run-now"), { recursive: true });
	const v = await sweep(boards, root);
	assert.equal(v.stray, undefined, "a folder no run names, holding no run, is never a candidate");
	assert.equal(v["repo-a/run-old"].keep, undefined);
	assert.ok(v["repo-a/run-now"].keep);
});

test("finished-board-runs: a linked git worktree is left to the worktrees rule", async () => {
	const root = newRoot();
	const boards = [board(root, { "run-done": "done" })];
	writeFileSync(join(root, "worktrees", "run-done", ".git"), "gitdir: /nowhere\n");
	assert.deepEqual(await sweep(boards, root), {});
});

test("finished-board-runs: a board whose records file is missing finds nothing", async () => {
	const root = newRoot();
	mkdirSync(join(root, "worktrees", "run-done"), { recursive: true });
	const { rule, marks } = registry.current().rules.get(NAME);
	assert.deepEqual(await rule.find({ boards: [{ db: join(root, "none.db"), worktrees: join(root, "worktrees") }] }, marks), []);
});
