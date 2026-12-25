/** test/_lib/caches-plant.mjs — real things the caches rules' planted pairs share: a process with a file open, and a real look. */

import { execFileSync } from "node:child_process";
import { mkdirSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { JUDGE_KINDS, judge, useRules } from "../../src/judge.mjs";
import { platform } from "../../src/platform/index.mjs";
import { readProcesses } from "../../src/proc.mjs";
import { RULES_DIR, createRegistry } from "../../src/rules.mjs";

/** A folder with a file in it, `daysOld` days old. */
export function folderWith(path, { daysOld = 0, bytes = 4096 } = {}) {
	mkdirSync(join(path, "sub"), { recursive: true });
	writeFileSync(join(path, "sub", "f"), "x".repeat(bytes));
	if (daysOld) {
		const t = new Date(Date.now() - daysOld * 86_400_000);
		utimesSync(path, t, t);
	}
	return path;
}

/** A real process that holds `file` open for a while (it ends by itself). Waits until the system lists it. */
export async function holdOpen(file, seconds = 30) {
	execFileSync("/bin/bash", ["-c", 'exec 3< "$1"; exec sleep "$2" </dev/null >/dev/null 2>&1 & echo $!', "_", file, String(seconds)], { encoding: "utf8" });
	for (let i = 0; i < 100; i++) {
		if ((await platform.openFilePaths()).includes(file)) return;
		await new Promise((r) => setTimeout(r, 50));
	}
	throw new Error(`nothing holds ${file} open`);
}

/** One real look at this Mac as the judge reads it. `procs` may be swapped, `lowSpace` is the pair's to say. */
export async function lookNow({ lowSpace = true, procs } = {}) {
	const [cwds, openPaths, list] = await Promise.all([platform.liveCwds(), platform.openFilePaths(), readProcesses()]);
	return { cwds, openPaths, procs: procs ?? list, lowSpace };
}

/** The registry of every rule in the repository, set as the judge's view. Call `useRules(null)` to undo. */
export async function useRegistry({ settings } = {}) {
	const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS, settings });
	await registry.load();
	useRules(() => registry.current());
	return registry;
}

/** A look the judge reads, with nothing running and space low; `over` changes parts of it. */
export const quietLook = (over = {}) => ({ cwds: [], openPaths: [], procs: [], lowSpace: true, ...over });

/** What the slow loop does with a rule: its `find`, then the judge's verdict on each candidate, by path. */
export async function sweep(rule, ctx, look, { now = Date.now() } = {}) {
	const out = new Map();
	for (const c of await rule.find(ctx, rule.marks)) out.set(c.path, await judge(rule.name, { ...c, look, now }));
	return out;
}

/** The reasons of a sweep, by path: the keep reason, or "remove". */
export const reasons = (verdicts) => Object.fromEntries([...verdicts].map(([p, v]) => [p, v.keep ?? "remove"]));
