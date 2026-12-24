/**
 * test/_lib/virama-world.mjs — the process tables Virama's tests were written on, for the process rules that carry
 * its steps: rows of `[pid, parent, state, start, command]` read as `ps` gives them, and one pass of a single rule
 * (its find, then the judge with its checks) as the fast loop runs it.
 */

import { judge, useRules } from "../../src/judge.mjs";
import { parsePs } from "../../src/proc.mjs";
import { processPass } from "../../src/rules.mjs";

const UID = process.getuid?.() ?? 501;

/** A process list from rows of `[pid, parent, state, start, command]`: this user's, cpu 1.0, 100 MB each. */
export const table = (rows) => parsePs(rows.map(([pid, ppid, stat, start, cmd]) => `${pid} ${ppid} ${UID} ${stat} 1.0 102400 ${start} ${cmd}`).join("\n"));

/** The view of one rule, on unless `on` is false, with its marks over the defaults. */
export function viewOf(rule, marks = {}, on = true) {
	const view = { rules: new Map([[rule.name, { rule, on, marks: { ...rule.marks, ...marks } }]]) };
	useRules(() => view);
	return view;
}

/** One pass of `rule` over `processes`: the candidates its find gave, and the pids that go, sorted. */
export async function pass(rule, processes, { ctx = {}, marks = {}, on = true } = {}) {
	const r = (await processPass(viewOf(rule, marks, on), { processes, ctx, look: { launchdJobs: async () => new Set(), ...ctx } }))[rule.name];
	return { candidates: r?.candidates ?? 0, goes: (r?.goes ?? []).map((g) => g.pid).sort((a, b) => a - b), items: r?.goes ?? [] };
}

/** The judge's verdict on a candidate read against another process list, as just before the act. */
export const recheck = (rule, candidate, procs) => judge(rule.name, { ...candidate, look: { procs }, now: Date.now() });
