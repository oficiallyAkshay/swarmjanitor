/**
 * test/_lib/planted.mjs — the planted leftovers: for every registered rule, one finished item and one item to keep,
 * made real on this Mac (a real process, a real folder). `checkRule` plants the pair, runs the loop that rule belongs
 * to (the fast loop's process pass or the slow loop's walk), carries out the act the judge gave on what it planted
 * through the engine's own act (src/act.mjs `realAct`), and reads back that the act took on the finished item and the
 * one to keep is left as it was. A rule with no pair fails.
 *
 * Each pair is one file in test/_lib/planted/, named as its rule, that exports it as default:
 * `{ marks?, ctx?(root), look?(root), plant(root) }`. `marks` go to the rule through `rules.json`, as the user sets them;
 * `plant` gives `{ finished, keep, also? }`, each `{ pid }` for a process rule or `{ path }` for a folder rule (`also`:
 * more processes the pair needs, ended at the end). With no `look`, a folder rule's judge reads this Mac: the live
 * working folders and the process list.
 */

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { pathToFileURL } from "node:url";
import { folderPrint, realAct } from "../../src/act.mjs";
import { openCache } from "../../src/cache.mjs";
import { JUDGE_KINDS, useRules } from "../../src/judge.mjs";
import { probePath, startProbe } from "../../src/probe.mjs";
import { isAlive, readProcesses } from "../../src/proc.mjs";
import { liveCwds } from "../../src/worktree-liveness.mjs";
import { createRegistry, folderFinders, loadRules, processPass, rulesFile } from "../../src/rules.mjs";
import { slowPass } from "../../src/slow.mjs";

const PAIRS_DIR = new URL("./planted/", import.meta.url);

/** Every pair file in test/_lib/planted/, by its rule's name. */
async function loadPairs() {
	const pairs = {};
	for (const file of readdirSync(PAIRS_DIR).filter((f) => f.endsWith(".mjs")).sort()) pairs[basename(file, ".mjs")] = (await import(pathToFileURL(join(PAIRS_DIR.pathname, file)).href)).default;
	return pairs;
}

export const PLANTED = await loadPairs();

/** The names of `rules` with no planted pair in `pairs`. */
export const unplanted = (rules, pairs = PLANTED) => rules.map((r) => r.name).filter((n) => !Object.hasOwn(pairs, n));

/** One process list, from the probe the fast loop reads when it is built, else from `ps`. */
async function processList() {
	const bin = probePath();
	if (!bin) return await readProcesses();
	const probe = startProbe(bin);
	try {
		return await probe.processes();
	} finally {
		probe.stop();
	}
}

const exists = (item) => (item.pid != null ? isAlive(item.pid) : existsSync(item.path));
const same = (a, b) => (a.pid != null ? a.pid === b.pid : a.path === b.path);

/** A process's state letters and nice value, as ps gives them, or null once it is gone. */
function psState(pid) {
	try {
		const [stat, nice] = execFileSync("/bin/ps", ["-o", "stat=,nice=", "-p", String(pid)], { encoding: "utf8" }).trim().split(/\s+/);
		return { stopped: stat.startsWith("T"), nice: Number(nice) };
	} catch {
		return null;
	}
}

/** True when `act` has taken on `item`: removed or ended items are gone, a paused one stopped, a lowered one niced, a resumed one running. */
export function took(act, item) {
	if (act === "remove" || act === "end") return !exists(item);
	const st = psState(item.pid);
	if (!st) return false;
	if (act === "pause") return st.stopped;
	if (act === "lower") return st.nice > 0;
	if (act === "resume") return !st.stopped;
	return false;
}

/** A snapshot of `item` that `took` can be read against: what a keep must still show afterwards. */
const stateOf = (item) => (item.pid != null ? JSON.stringify(psState(item.pid)) : String(existsSync(item.path)));

/**
 * Carries out `act` on the judged item `go` through the engine's act, as relief hands it over: a folder with its
 * print when judged, a process with its act. Gives the act's record, and waits until it took.
 */
async function carryOut(act, go, judged, item) {
	const records = [];
	const run = realAct({ report: { act: (r) => records.push(r) }, processes: processList });
	await run(go.pid != null ? { ...go, act } : { path: go.path, rule: go.rule, verdict: {}, item: go, judged, act });
	for (let i = 0; i < 100 && !took(act, item); i++) await new Promise((r) => setTimeout(r, 50));
	return records[0];
}

/** Ends what a pair left running, whatever the check found. */
function clear(items) {
	for (const item of items)
		if (item?.pid != null && isAlive(item.pid)) {
			process.kill(item.pid, "SIGCONT");
			process.kill(item.pid, "SIGKILL");
		}
}

/**
 * Plants `rule`'s pair, runs its loop over the rules in `dir`, carries out what the judge gave, and gives
 * `{ act, finishedActed, keepStays }`: the act took on the finished item, and the one to keep was not chosen and is
 * as it was. Throws when the rule has no pair.
 */
export async function checkRule(rule, { dir, pairs = PLANTED } = {}) {
	if (!Object.hasOwn(pairs, rule.name)) throw new Error(`rule ${rule.name} has no planted pair: add one finished item and one to keep to test/_lib/planted.mjs`);
	const pair = pairs[rule.name];
	const root = mkdtempSync(join(tmpdir(), `planted-${rule.name}-`));
	const settings = join(root, "settings");
	mkdirSync(settings);
	// Only this rule is on: the others would walk the real Mac on every check.
	const { rules: all } = await loadRules(dir, JUDGE_KINDS);
	const user = Object.fromEntries(all.map((r) => [r.name, { on: false }]));
	user[rule.name] = { on: true, marks: pair.marks ?? {} };
	writeFileSync(rulesFile(settings), JSON.stringify(user));
	const registry = createRegistry({ dir, settings: rulesFile(settings), taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	const { finished, keep, also = [] } = await pair.plant(root);
	const keepBefore = stateOf(keep);
	try {
		const ctx = (await pair.ctx?.(root)) ?? {};
		let goes;
		const prints = new Map();
		if (rule.subject === "process") {
			goes = (await processPass(registry.current(), { processes: await processList(), ctx, look: { launchdJobs: async () => new Set() } }))[rule.name]?.goes ?? [];
		} else {
			const look = pair.look ? await pair.look(root) : { cwds: await liveCwds(), openPaths: [], procs: await processList() };
			const finders = folderFinders(registry.current(), { ctx, look: () => look });
			// The folder as it was judged, as the engine reads it: it is removed only while it is still that folder.
			const onSeen = (item, v) => v.keep || prints.set(item, folderPrint(item.path));
			goes = (await slowPass({ finders, cache: openCache(settings), onSeen })).goes.filter((g) => g.rule === rule.name);
		}
		const go = goes.find((g) => same(g, finished));
		const act = go?.act ?? rule.act;
		const record = go ? await carryOut(act, go, prints.get(go), finished) : null;
		return { act, record, finishedActed: Boolean(record?.done) && took(act, finished), keepStays: stateOf(keep) === keepBefore && !goes.some((g) => same(g, keep)) };
	} finally {
		useRules(null);
		clear([finished, keep, ...also]);
	}
}
