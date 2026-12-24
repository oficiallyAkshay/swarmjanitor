// The listed-run-folders rule: a run folder inside a folder the person lists goes when it is old and unused (remove
// test), and stays when it is young or holds unpushed git work (keep tests). Real files under a made-up home.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { RULES_DIR, createRegistry } from "../src/rules.mjs";
import { runRoots } from "../src/rules/listed-run-folders.mjs";
import { git } from "./_lib/git.mjs";

const DAY = 86_400_000;
const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());

const NAME = "listed-run-folders";
const newHome = () => realpathSync(mkdtempSync(join(tmpdir(), "run-folders-")));

/** Finds with the rule under `home` (roots as the person lists them) and judges each candidate `days` days from now. */
async function sweep(home, roots, { days = 20, marks = {}, boot = Date.now() + 365 * DAY } = {}) {
	const { rule, marks: base } = registry.current().rules.get(NAME);
	const found = await rule.find({ home, bootMs: boot, alive: () => false }, { ...base, roots, ...marks });
	const verdicts = {};
	for (const c of found) verdicts[basename(c.path)] = await judge(NAME, { ...c, look: { procs: [], openPaths: [], owners: undefined }, now: Date.now() + days * DAY });
	return verdicts;
}

function scene() {
	const home = newHome();
	const runs = join(home, "tool", "runs");
	mkdirSync(join(runs, "run-old"), { recursive: true });
	writeFileSync(join(runs, "run-old", "out.log"), "x");
	return { home, runs };
}

test("listed-run-folders: loads, is on, and finds nothing until roots are listed", async () => {
	const view = registry.current();
	assert.deepEqual(view.refused.filter((r) => r.file.startsWith(NAME)), []);
	const { home } = scene();
	assert.deepEqual(await sweep(home, ""), {});
});

test("listed-run-folders: remove: an old unused run folder goes", async () => {
	const { home, runs } = scene();
	const v = await sweep(home, runs);
	assert.equal(v["run-old"].keep, undefined);
});

test("listed-run-folders: keep: a run folder changed within the idle days stays", async () => {
	const { home, runs } = scene();
	const v = await sweep(home, runs, { days: 0, boot: Date.now() - DAY, marks: { idleDays: 14 } });
	assert.ok(v["run-old"].keep, "kept while young");
});

test("listed-run-folders: keep: a run folder holding unpushed git work stays", async () => {
	const { home, runs } = scene();
	git(home, "init", "--bare", "-b", "main", join(home, "remote.git"));
	mkdirSync(join(runs, "run-work"));
	const repo = join(runs, "run-work", "repo");
	git(home, "clone", join(home, "remote.git"), repo);
	writeFileSync(join(repo, "a"), "a");
	git(repo, "add", "a");
	git(repo, "commit", "-m", "a");
	const v = await sweep(home, runs);
	assert.ok(v["run-work"].keep, "unsaved work is kept");
	assert.equal(v["run-old"].keep, undefined);
});

test("listed-run-folders: a root outside the home or too shallow is refused", () => {
	const home = "/home/someone";
	assert.deepEqual(runRoots("/home/someone:/home/someone/a:/etc/x:relative/x:/home/someone/a/b", home), ["/home/someone/a/b"]);
});
