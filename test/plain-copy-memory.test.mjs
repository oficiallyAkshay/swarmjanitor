// The check that a plain copy matches a pushed commit reads the repository's history as git prints it, a chunk at a time,
// and never holds it whole: against a repository of 300,000 commits and a copy that matches none of them (so the whole
// history is read), a process started with the node options `swarmjanitor run` gives it grows its highest resident memory
// by at most 24 MB. Measured on Linux (a proxy, not a Mac number): 66 MB of growth when the history was one text split into
// one list of lines, 1 MB a chunk at a time.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { commitOfTree } from "../src/judge.mjs";

const COMMITS = 300_000;
const BUDGET_MB = 24;
const lib = (name) => new URL(`./_lib/${name}`, import.meta.url).pathname;

test("plain-copy-memory: matching a copy against a 300,000-commit history grows the highest memory by at most 24 MB", { timeout: 120_000 }, () => {
	const root = mkdtempSync(join(tmpdir(), "plain-copy-"));
	execFileSync(process.execPath, [lib("plain-copy-memory-make.mjs"), root, String(COMMITS)]);
	const out = JSON.parse(execFileSync(process.execPath, [...ENGINE_NODE_FLAGS, lib("plain-copy-memory-child.mjs"), join(root, "repo"), join(root, "copy")], { encoding: "utf8" }));
	assert.equal(out.keep, "its files match no commit on the remote");
	assert.ok(out.growthMb <= BUDGET_MB, `matching the copy lifted the highest memory by ${out.growthMb} MB (budget ${BUDGET_MB})`);
});

test("plain-copy-memory: the commit of a tree is found, and a tree no commit has gives null", async () => {
	const root = mkdtempSync(join(tmpdir(), "plain-copy-"));
	execFileSync(process.execPath, [lib("plain-copy-memory-make.mjs"), root, "50"]);
	const repo = join(root, "repo");
	const log = execFileSync("git", ["-C", repo, "log", "--remotes", "--format=%T %H"], { encoding: "utf8" }).trim().split("\n");
	const [tree, commit] = log[20].split(" ");
	assert.equal(await commitOfTree(repo, tree), commit);
	assert.equal(await commitOfTree(repo, "0".repeat(40)), null);
	await assert.rejects(commitOfTree(join(root, "nowhere"), tree), /git log exited/);
});
