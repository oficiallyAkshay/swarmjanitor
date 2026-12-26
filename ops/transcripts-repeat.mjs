#!/usr/bin/env node
/**
 * ops/transcripts-repeat.mjs — the Node side of `lookreads transcripts-events` and `lookreads transcripts-kept`: CPU of the first transcript look and of the repeat
 * looks over a made-up tree (made by `lookreads gensessions <root> <n>`), read with `process.cpuUsage`.
 *
 *   node ops/transcripts-repeat.mjs <root> <passes> <cwd|listing>
 *
 * Run under `/usr/bin/time -l` on a Mac to read the peak memory footprint. Nothing is written.
 */

import { readdirSync } from "node:fs";
import { shortScratchesOf } from "../src/owners/transcripts.mjs";

const [root, passesArg, ask] = process.argv.slice(2);
if (!root || !["cwd", "listing"].includes(ask)) {
	console.error("usage: node ops/transcripts-repeat.mjs <root> <passes> <cwd|listing>");
	process.exit(2);
}
const passes = Number(passesArg) || 1;
const n = readdirSync(`${root}/headless`).length;
const cache = { data: { short: {} }, list: () => null };
const cpu = () => {
	const { user, system } = process.cpuUsage();
	return (user + system) / 1000;
};
const look = () => {
	// One object for each look, as the engine's `once`: the listing is made again at each look.
	const ctx = { historyDir: `${root}/history`, cache, once: {} };
	let answered = 0;
	for (let i = 0; i < n; i++) {
		const cwds = ask === "cwd" ? [`/scratch/work/item-${i}`] : [];
		const { own, all } = shortScratchesOf(ctx, `cli-${String(i).padStart(6, "0")}`, cwds);
		answered += (own ? 1 : 0) + all.length;
	}
	return answered;
};
const t0 = cpu();
let answered = look();
const first = cpu() - t0;
const t1 = cpu();
for (let k = 0; k < passes; k++) answered += look();
const repeat = cpu() - t1;
console.log(`repeat mode node ask ${ask} sessions ${n} answered ${answered} first_look_ms ${first.toFixed(2)} repeat_looks ${passes} repeat_ms ${repeat.toFixed(2)} per_look_ms ${(repeat / passes).toFixed(3)}`);
