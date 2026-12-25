/**
 * ops/mentions-look-bench.mjs: the repeat "does a transcript name this folder" look in Node, on the tree
 * `lookreads gensessions <root> <n>` makes. Usage: node ops/mentions-look-bench.mjs <root> <passes>. One pass is one
 * look (a fresh `once`, as the engine makes for each look) that asks `mentionIndex` about every session's folder, as
 * `lookreads mentions` does. Prints the CPU of the whole process (user + system).
 */
import { readdirSync } from "node:fs";
import { mentionIndex } from "../src/owners/transcripts.mjs";

const [root, passesArg] = process.argv.slice(2);
if (!root) {
	console.error("usage: node ops/mentions-look-bench.mjs <root> <passes>");
	process.exit(2);
}
const passes = Number(passesArg ?? 1);
const n = readdirSync(`${root}/headless`).length;
const cache = { data: { short: {}, mentions: {} } };
let named = 0;
for (let p = 0; p < passes; p++) {
	const ask = mentionIndex({ historyDir: `${root}/history`, cache, once: {} }, [{ dir: "/scratch/work", depth: 1 }]);
	for (let i = 0; i < n; i++) named += ask(`/scratch/work/item-${i}`, 0) ? 1 : 0;
}
const u = process.cpuUsage();
console.log(`mentions sessions ${n} named ${named} cpu_ms ${((u.user + u.system) / 1000).toFixed(2)}`);
