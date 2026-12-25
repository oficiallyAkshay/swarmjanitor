/**
 * ops/transcript-look-bench.mjs: the repeat transcript look in Node, on the tree `lookreads gensessions <root> <n>`
 * makes. Usage: node ops/transcript-look-bench.mjs <root> <passes>. One pass asks `shortScratchesOf` once for each
 * session, as `lookreads transcripts` does; prints the CPU of the whole process (user + system).
 * Run it under `/usr/bin/time -l` to read the same figures the Rust number is read from.
 */
import { readdirSync } from "node:fs";
import { shortScratchesOf } from "../src/owners/transcripts.mjs";

const [root, passesArg] = process.argv.slice(2);
if (!root) {
	console.error("usage: node ops/transcript-look-bench.mjs <root> <passes>");
	process.exit(2);
}
const passes = Number(passesArg ?? 1);
const n = readdirSync(`${root}/headless`).length;
const ctx = { historyDir: `${root}/history`, cache: { data: { short: {} } } };
// The names are built once, so a pass costs the look and not the caller's string building (as in `lookreads`).
const asks = Array.from({ length: n }, (_, i) => [`cli-${String(i).padStart(6, "0")}`, [`/scratch/work/item-${i}`]]);
let answered = 0;
for (let p = 0; p < passes; p++) {
	for (const [id, cwds] of asks) {
		const { own, all } = shortScratchesOf(ctx, id, cwds);
		answered += (own ? 1 : 0) + all.length;
	}
}
const u = process.cpuUsage();
console.log(`transcripts sessions ${n} answered ${answered} cpu_ms ${((u.user + u.system) / 1000).toFixed(2)}`);
