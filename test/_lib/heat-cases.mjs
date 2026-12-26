/**
 * test/_lib/heat-cases.mjs — runs the recorded readings of test/cases/heat/readings.json on the Node engine: the fast
 * loop's watch (src/engine.mjs), the cpu spell line (src/heat.mjs) and the memory spell line (src/spells.mjs), each fed
 * as the daemon feeds them. A scenario is plain data the Rust engine reads too:
 *
 *   { id, steps: [{ for, pressure?, cpuPct?, procs?, tried?, freedMb? }], expect: { lines, fast, reports } }
 *
 * Each step is `for` readings, one a second. `pressure` and `cpuPct` are the reading (left out: unknown). `procs`
 * ([{ pid, startKey, rssKb, command }]) is a process list the fast loop saw at the step's first second, `tried` what
 * its pass did (`memorySpells.tried`), `freedMb` the memory the engine freed then. `expect`: the log lines in order (`{ at, line }`, `at` seconds from the start), the
 * fast loops it starts (`{ at, reason }`) and the verdicts it hands to a reader (`{ at, verdict }`).
 */

import { readFileSync } from "node:fs";
import { MARKS, createEngine } from "../../src/engine.mjs";
import { cpuSpells } from "../../src/heat.mjs";
import { memorySpells } from "../../src/spells.mjs";

export const START = Date.UTC(2026, 11, 1);
export const loadHeatCases = () => JSON.parse(readFileSync(new URL("../cases/heat/readings.json", import.meta.url), "utf8"));

/** What the Node engine does with the scenario's readings: `{ lines, fast, reports }`. */
export async function runHeatCase(c) {
	let t = START;
	let reading = { pressure: null, cpuPct: null, freePct: null };
	const out = { lines: [], fast: [], reports: [] };
	const at = () => (t - START) / 1000;
	const log = (line) => out.lines.push({ at: at(), line });
	const memSpells = memorySpells({ log, now: () => t });
	const spells = cpuSpells({ log, now: () => t });
	const engine = createEngine({
		sample: () => reading,
		processes: async () => [],
		onFast: async ({ reason }) => {
			out.fast.push({ at: at(), reason });
			return {};
		},
		onVerdict: (verdict) => out.reports.push({ at: at(), verdict }),
		now: () => t,
		marks: { ...MARKS, slowEveryMs: 1e12, sessionWalkGapMs: 1e12 },
		log: (line) => {
			if (!line.loop) log(line);
		},
	});
	for (const step of c.steps) {
		for (let i = 0; i < step.for; i++) {
			reading = { pressure: step.pressure ?? null, cpuPct: step.cpuPct ?? null, freePct: null };
			engine.tick();
			await engine.settled();
			spells.tick({ hot: engine.state.cpuHot, since: engine.state.cpuOverSince });
			memSpells.update(engine.state.reading?.pressure ?? null);
			// What a fast pass of this second saw and did, told to the open spell.
			if (i === 0 && step.procs) memSpells.sawProcesses(step.procs);
			if (i === 0 && step.tried) memSpells.tried(step.tried);
			if (i === 0 && step.freedMb) memSpells.freed(step.freedMb);
			t += 1000;
		}
	}
	return out;
}
