/**
 * test/_lib/cases.mjs — runs the recorded cases of test/cases/*.json on the Node engine. A case is plain data a Rust
 * engine can read too: the rule, its marks, the world (processes, owners, heat, open files) and, for each item the rule
 * finds, the verdict it must give: `go` with the act, or `keep` with the reason (`left`: the ones it never finds). Names, paths and commands are made up.
 *
 *   { id, rule, marks?, now?, heat?: { cpuHot, memHot }, foreground?: [pid], processes: [{ pid, ppid, command,
 *     ageMinutes?, state?, other? }], expect: [{ pid, verdict: "go", act } | { pid, verdict: "keep", reason }], left: [pid] }
 *
 * `ageMinutes` is how long ago the process started (default 120); `state` its ps state letters (default "S"); `other`
 * true makes it another user's. `left` lists the processes the rule does not find, which it leaves alone.
 */

import { readFileSync, readdirSync } from "node:fs";
import { JUDGE_KINDS, useRules } from "../../src/judge.mjs";
import { createRegistry, processPass } from "../../src/rules.mjs";

const DIR = new URL("../cases/", import.meta.url);
const MIN = 60_000;

/** Every recorded case, from every file in test/cases/. */
export const loadCases = () => readdirSync(DIR).filter((f) => f.endsWith(".json")).sort().flatMap((f) => JSON.parse(readFileSync(new URL(f, DIR), "utf8")));

/**
 * What the Node engine says of `c`: `{ expect, left }`. `expect`: each item `c.rule` found, `{ pid, verdict, act?, reason? }`,
 * by pid. `left`: the pids of the other processes in the list, which the rule did not find and so leaves alone.
 */
export async function judgeCase(c) {
	const now = c.now ?? Date.now();
	const uid = process.getuid();
	const processes = c.processes.map((p) => {
		const at = now - (p.ageMinutes ?? 120) * MIN;
		return { pid: p.pid, ppid: p.ppid, uid: p.other ? uid + 1 : uid, started: at, startKey: String(at + p.pid), rssKb: 10_240, command: p.command, stat: p.state ?? "S" };
	});
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	const seen = [];
	try {
		const ctx = { tempRoots: ["/tmp"], scratchRoot: "/var/scratch/claude-501", ...c.heat, foreground: async () => new Set(c.foreground ?? []), cwdOf: async () => new Map(), alive: () => true, now };
		const view = registry.current();
		const user = c.marks ? { ...view.rules.get(c.rule), marks: { ...view.rules.get(c.rule).marks, ...c.marks } } : null;
		if (user) view.rules.set(c.rule, user);
		await processPass(view, { processes, ctx, look: { launchdJobs: async () => new Set() }, onSeen: (p, v, kind) => kind === c.rule && seen.push({ pid: p.pid, ...(v.keep === undefined ? { verdict: "go", act: v.act } : { verdict: "keep", reason: v.keep }) }) });
	} finally {
		useRules(null);
	}
	const found = new Set(seen.map((s) => s.pid));
	return { expect: seen.sort((a, b) => a.pid - b.pid), left: processes.map((p) => p.pid).filter((pid) => !found.has(pid)) };
}
