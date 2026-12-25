#!/usr/bin/env node
// Node side of the walk CPU measurement: `node scripts/walk-cpu.mjs <root> [passes]` reads every folder under root
// with walkDirs (the repeat look of the Node engine) and prints the CPU time (user + system, process.cpuUsage) of each pass.
// The Rust side is `walkcpu` and `events repeat` in rust/; both read the same tree made by `walk gen`.
import { walkDirs } from '../src/walk.mjs';

export function measure(root, passes = 3) {
	const rows = [];
	for (let i = 1; i <= passes; i++) {
		const before = process.cpuUsage();
		let folders = 0;
		walkDirs(root, { maxDepth: Infinity, visit: () => { folders++; } });
		const { user, system } = process.cpuUsage(before);
		rows.push({ pass: i, folders, cpuMs: (user + system) / 1000 });
	}
	return rows;
}

if (import.meta.url === `file://${process.argv[1]}`) {
	const [root, passes] = process.argv.slice(2);
	if (!root) {
		console.error('usage: walk-cpu.mjs <root> [passes]');
		process.exit(2);
	}
	for (const r of measure(root, Number(passes) || 3)) console.log(`pass ${r.pass}: folders ${r.folders} cpu_ms ${r.cpuMs.toFixed(1)}`);
}
