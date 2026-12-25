/**
 * ops/transcript-look-bench.mjs: the repeat transcript look in Node, on the tree `lookreads gensessions <root> <n>`
 * makes. Usage: node ops/transcript-look-bench.mjs <root> <passes>. One pass asks `shortScratchesOf` once for each
 * session, as `lookreads transcripts` does; prints the CPU of the whole process (user + system).
 * `node ops/transcript-look-bench.mjs --mention <history> <passes> <window ms>` is the other look: `mentionIndex` over the
 * history folder, asked once for a path no transcript names, with a new listing each pass and the kept names shared, as
 * `ownersbench transcripts-events` asks it in Rust.
 * `node ops/transcript-look-bench.mjs --mention <history> <passes> <window ms>` is the other look: `mentionIndex` over the
 * history folder, asked once for a path no transcript names, with a new listing each pass and the kept names shared, as
 * `ownersbench transcripts-events` asks it in Rust.
 * Run it under `/usr/bin/time -l` to read the same figures the Rust number is read from.
 */
import { readdirSync } from "node:fs";
import { mentionIndex, shortScratchesOf } from "../src/owners/transcripts.mjs";

if (process.argv[2] === "--mention") {
	const [history, passesText, windowText] = process.argv.slice(3);
	const cache = { data: { short: {}, mentions: {} } };
	const since = Date.now() - Number(windowText ?? 3600000);
	let found = 0;
	for (let p = 0; p < Number(passesText ?? 1); p++) {
		const named = mentionIndex({ historyDir: history, cache, once: new Map() }, [{ dir: history, depth: 1 }]);
		found += named(`${history}/zz-no-such-folder/x`, since) ? 1 : 0;
	}
	const m = process.cpuUsage();
	console.log(`mention passes ${passesText} found ${found} cpu_ms ${((m.user + m.system) / 1000).toFixed(2)}`);
	process.exit(0);
}
if (process.argv[2] === "--mention") {
	const [history, passesText, windowText] = process.argv.slice(3);
	const cache = { data: { short: {}, mentions: {} } };
	const since = Date.now() - Number(windowText ?? 3600000);
	let found = 0;
	for (let p = 0; p < Number(passesText ?? 1); p++) {
		const named = mentionIndex({ historyDir: history, cache, once: new Map() }, [{ dir: history, depth: 1 }]);
		found += named(`${history}/zz-no-such-folder/x`, since) ? 1 : 0;
	}
	const m = process.cpuUsage();
	console.log(`mention passes ${passesText} found ${found} cpu_ms ${((m.user + m.system) / 1000).toFixed(2)}`);
	process.exit(0);
}
const [root, passesArg] = process.argv.slice(2);
if (!root) {
	console.error("usage: node ops/transcript-look-bench.mjs <root> <passes>");
	process.exit(2);
}
const passes = Number(passesArg ?? 1);
const n = readdirSync(`${root}/headless`).length;
const ctx = { historyDir: `${root}/history`, cache: { data: { short: {} } } };
let answered = 0;
for (let p = 0; p < passes; p++) {
	for (let i = 0; i < n; i++) {
		const { own, all } = shortScratchesOf(ctx, `cli-${String(i).padStart(6, "0")}`, [`/scratch/work/item-${i}`]);
		answered += (own ? 1 : 0) + all.length;
	}
}
const u = process.cpuUsage();
console.log(`transcripts sessions ${n} answered ${answered} cpu_ms ${((u.user + u.system) / 1000).toFixed(2)}`);
