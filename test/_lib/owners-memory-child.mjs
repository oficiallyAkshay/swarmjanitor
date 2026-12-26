/**
 * `node owners-memory-child.mjs <count>`: parseOwners reads the text of `ps -E` for <count> processes, each with about
 * 20 KB of environment, as the walk's look does. Prints the growth of the highest resident memory in MB, and the owners found.
 * The text is built before the mark, so its own size is not counted; only what the parse adds is.
 */
import { parseOwners } from "../../src/virama.mjs";

const count = Number(process.argv[2]);
const started = "Wed Nov 25 21:19:03 2026";
const procs = [];
const lines = [];
for (let i = 0; i < count; i++) {
	const command = `/made-up/bin/tool-${i} --flag`;
	procs.push({ pid: 1000 + i, command, started: Date.parse(started) });
	const env = Array.from({ length: 400 }, (_, k) => `VAR_${k}=${"v".repeat(40)}`).join(" ");
	lines.push(`${1000 + i} ${started} ${command} CLAUDE_PID=${500 + (i % 50)} CLAUDE_CODE_SESSION_ID=made-up-${i % 50} ${env}`);
}
const text = lines.join("\n");
lines.length = 0;
globalThis.gc?.();
const before = process.resourceUsage().maxRSS;
const owners = parseOwners(text, procs);
const peak = process.resourceUsage().maxRSS;
console.log(JSON.stringify({ growthMb: Math.round((peak - before) / 1024), owners: owners.size, textMb: Math.round(text.length / 1048576) }));
