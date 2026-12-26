// CPU of the Node walk over a tree, to set beside the Rust walk and `events repeat`.
// Usage: node scripts/walk-cpu.mjs <root> [passes]
// Prints one line per pass: user plus system CPU of the process, in ms (process.cpuUsage).
import { walkDirs } from "../src/walk.mjs";

const root = process.argv[2];
const passes = Number(process.argv[3] ?? 3);
if (!root || !(passes >= 1)) {
	console.error("usage: node scripts/walk-cpu.mjs <root> [passes]");
	process.exit(2);
}

for (let pass = 1; pass <= passes; pass++) {
	const before = process.cpuUsage();
	let folders = 0;
	walkDirs(root, {
		maxDepth: Infinity,
		visit: () => {
			folders++;
			return true;
		},
	});
	const used = process.cpuUsage(before);
	const ms = (used.user + used.system) / 1000;
	console.log(`node walkDirs pass ${pass}: ${folders} folders, cpu ${ms.toFixed(1)} ms`);
}
