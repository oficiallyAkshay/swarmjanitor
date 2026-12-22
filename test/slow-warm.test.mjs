// A full pass with a warm cache reads nothing of a candidate that did not change: 50,000 folders no rule matches, 300
// session scratch folders and the linked worktrees of a repository, found by the real finders and judged by the real
// judge. Every read the engine's code makes (node:fs) is counted on the second pass, by the rule whose candidate it
// touches. Only a folder a live session owns is read: its owner is asked on every walk, so its session's end frees it
// at once. The finders may list the folders that hold the candidates and read a repository's own git folder.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { useRules } from "../src/judge.mjs";
import { folderFinders } from "../src/rules.mjs";
import scratchRule from "../src/rules/session-scratch.mjs";
import worktreesRule from "../src/rules/worktrees.mjs";
import { lookPrint, slowPass } from "../src/slow.mjs";
import { git } from "./_lib/git.mjs";
import { ctxOf, lookOf, scene, scratchDirs } from "./_lib/worktrees-scene.mjs";

const NO_RULE = 50_000;
const APP_NAMED = 50;
const SCRATCH = 300;

// Every call of node:fs that reads a path, counted while `reads` is a list.
const READS = ["lstatSync", "statSync", "readdirSync", "opendirSync", "realpathSync", "readFileSync", "existsSync", "readlinkSync", "openSync", "accessSync"];
let reads = null;
for (const name of READS) {
	const real = fs[name];
	fs[name] = Object.assign(function (path, ...rest) {
		if (reads && typeof path === "string") reads.push(path);
		return real.call(this, path, ...rest);
	}, real);
}
syncBuiltinESMExports();

test("slow-warm-50000: a full pass over 50,000 planted candidates with a warm cache reads nothing of an unchanged no-rule folder, session scratch folder or worktree", { timeout: 10 * 60_000 }, async (t) => {
	const fx = scene("warm-");
	// The worktrees: one git locks (kept by what it is), one made just now (kept for a while), one a live session leases.
	const locked = fx.wt("locked").path;
	git(fx.repo, "worktree", "lock", locked);
	const fresh = fx.wt("fresh").path;
	const leased = fx.wt("leased").path;
	fx.list("leased", leased);
	fx.writeRegistry();
	// The scratch folders: 300 no session record names, made just now, and one of a session that is open.
	const ids = Array.from({ length: SCRATCH }, (_, i) => `0f1e2d3c-4b5a-4968-8778-${String(i).padStart(12, "0")}`);
	const open = "9a8b7c6d-1111-4222-8333-444455556666";
	const scratch = scratchDirs(fx, [...ids, open]);
	fx.session(fx.repo, false, open);
	// The folders no rule matches, in a folder of their own as the temp folder is: most made just now (kept by the
	// backstop until they are old), some with an app's own name (kept by what they are).
	const root = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "warm-root-")));
	for (let i = 0; i < NO_RULE; i++) fs.mkdirSync(join(root, i < APP_NAMED ? `com.example.app-${i}` : `of-test-${i.toString(36)}`));
	const live = new Set([leased, scratch[open].dir]);

	const rules = new Map([worktreesRule, scratchRule].map((rule) => [rule.name, { rule, on: true, marks: { ...rule.marks } }]));
	useRules(() => ({ rules }));
	const dir = fs.mkdtempSync(join(tmpdir(), "warm-cache-"));
	const ruleOf = new Map();
	// Each read at or inside a candidate no live session owns, by the candidate's rule.
	const touchedBy = (seen) => {
		const touched = {};
		for (const path of seen) {
			for (let p = path; p !== dirname(p); p = dirname(p)) {
				const rule = ruleOf.get(p);
				if (rule === undefined) continue;
				if (!live.has(p)) (touched[rule] ??= new Set()).add(p);
				break;
			}
		}
		return touched;
	};
	// One walk as the engine makes it: a new look and new finders, the cache read from its file, saved at the end.
	const walk = async (now = Date.now()) => {
		const cache = openCache(dir);
		const look = lookOf(fx);
		const finders = folderFinders({ rules }, { ctx: { ...ctxOf(fx), backstopRoots: [root], gitMemo: (cache.data.git ??= {}) }, look: () => look });
		const kept = {};
		const r = await slowPass({ finders, cache, openFiles: async () => [], now, look: lookPrint(look), onSeen: (item, v) => (ruleOf.set(item.path, item.rule), (kept[`${item.rule}: ${v.keep}`] = (kept[`${item.rule}: ${v.keep}`] ?? 0) + 1)) });
		cache.save();
		return { ...r, kept };
	};
	try {
		const cold = await walk();
		assert.deepEqual([cold.candidates, cold.checked, cold.goes.length], [NO_RULE + SCRATCH + 1 + 3, NO_RULE + SCRATCH + 1 + 3, 0], JSON.stringify(cold.kept));
		// Each kind of keep is in the walk: by what the folder is, for a while, and by a live owner.
		assert.equal(cold.kept["worktrees: locked"], 1, JSON.stringify(cold.kept));
		assert.equal(cold.kept["no-rule-folder: an app's own name"], APP_NAMED, JSON.stringify(cold.kept));
		assert.equal(cold.kept["session-scratch: changed too recently"], SCRATCH, JSON.stringify(cold.kept));
		assert.ok(ruleOf.get(fresh) === "worktrees" && ruleOf.get(locked) === "worktrees", "the worktrees are candidates");

		reads = [];
		const t0 = performance.now();
		const warm = await walk();
		const ms = performance.now() - t0;
		const seen = reads;
		reads = null;
		assert.deepEqual([warm.candidates, warm.cached, warm.checked, warm.goes.length], [cold.candidates, cold.candidates - live.size, live.size, 0], JSON.stringify(warm.kept));
		const touched = touchedBy(seen);
		const counts = Object.fromEntries(Object.entries(touched).map(([rule, paths]) => [rule, paths.size]));
		t.diagnostic(`warm walk: ${Math.round(ms)} ms, ${seen.length} reads in all, stages ${JSON.stringify(warm.stages)}`);
		assert.deepEqual(counts, {}, `unchanged candidates were read on a warm pass, by rule: ${JSON.stringify(counts)}; first: ${[...Object.values(touched)].flatMap((s) => [...s]).slice(0, 3).join(", ")}`);
		// The spy sees the reads of a candidate that is asked: the two a live session owns.
		assert.ok([...live].every((p) => seen.some((s) => s === p || s.startsWith(`${p}/`))), "the folders of live sessions were read");
		for (const rule of ["no-rule-folder", "session-scratch", "worktrees"]) assert.ok([...ruleOf.values()].includes(rule), rule);

		// An hour on, each keep for a recent change still holds: it names when it can lift (the idle days after the
		// change), so it is not asked again every quarter of an hour. Only the folders of live sessions are asked, and
		// only a folder kept by what it is has its own print read (one stat), to see that it is still that folder.
		reads = [];
		const later = await walk(Date.now() + 60 * 60_000);
		const seenLater = reads;
		reads = null;
		assert.deepEqual([later.candidates, later.cached, later.checked, later.goes.length], [cold.candidates, cold.candidates - live.size, live.size, 0], JSON.stringify(later.kept));
		const laterCounts = Object.fromEntries(Object.entries(touchedBy(seenLater)).map(([rule, paths]) => [rule, paths.size]));
		assert.deepEqual(laterCounts, { "no-rule-folder": APP_NAMED, worktrees: 1 }, `an hour on, by rule: ${JSON.stringify(laterCounts)}`);
		const stats = seenLater.filter((p) => ruleOf.has(p) && !live.has(p)).length;
		assert.equal(stats, APP_NAMED + 1, "one read for each folder kept by what it is");
	} finally {
		reads = null;
		fs.rmSync(root, { recursive: true, force: true });
	}
});
