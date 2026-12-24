// Virama's memory reader (src/memreader.mjs): each process's memory as top counts it, compressed memory included.

import assert from "node:assert/strict";
import { test } from "node:test";
import { memoryReading, readTop } from "../src/memreader.mjs";

const topOf = (mem) => `Processes: 600 total, 2 running, 598 sleeping, 2874 threads
PhysMem: 14G used (3301M wired, 2197M compressor), 1343M unused.

PID    COMMAND          MEM
99955  searchpartyusera 14M
14256  fseventsd        ${mem}
`;

test("top's MEM column, compressed memory included, reads as MB", () => {
	const mb = (text) => memoryReading(text).fseventsdMb;
	assert.equal(mb(topOf("9792K")), 10);
	assert.equal(mb(topOf("5087M+")), 5087);
	assert.equal(mb(topOf("1.5G-")), 1536);
	assert.equal(mb(topOf("2097152B")), 2);
	assert.equal(mb("PID COMMAND MEM\n1 launchd 20M\n"), null);
});

test("a memory reading counts what top shows, compressed memory included, and finds fseventsd", async () => {
	const text = [
		"Processes: 600 total, 2 running, 598 sleeping, 2868 threads",
		"PhysMem: 14G used (3303M wired, 2125M compressor), 1785M unused.",
		"",
		"PID    COMMAND          MEM",
		"99955  searchpartyusera 14M",
		"99406  deleted_helper   2384K",
		"500    Google Chrome He 1536M+",
		"501    big              2G-",
		"14256  fseventsd        28G",
	].join("\n");
	const r = memoryReading(text);
	assert.equal(r.fseventsdMb, 28672);
	assert.deepEqual([...r.byPid], [[99955, 14], [99406, 2384 / 1024], [500, 1536], [501, 2048], [14256, 28672]]);
	assert.equal(memoryReading("PID COMMAND MEM\n1 launchd 9M").fseventsdMb, null);
	const real = await readTop();
	if (process.platform === "darwin") assert.ok(memoryReading(real).byPid.size > 0);
	else assert.ok(real === null || typeof real === "string");
});

test("a process of small resident size and large real size ranks first and is logged by its real size", async () => {
	const { realMb, withRealMemory } = await import("../src/memreader.mjs");
	const { unmatched } = await import("../src/rules.mjs");
	const { procHolder, biggestHeld } = await import("../src/report.mjs");
	const { createRelief } = await import("../src/relief.mjs");
	const text = "PID COMMAND MEM\n10 /bin/swapped 10G\n11 /bin/plain 490M\n";
	const procs = [
		{ pid: 11, command: "/bin/plain", rssKb: 490 * 1024, startKey: "a", started: 0 },
		{ pid: 10, command: "/bin/swapped", rssKb: 43 * 1024, startKey: "b", started: 0 },
	];
	withRealMemory(procs, text);
	assert.equal(realMb(procs[1]), 10240);
	assert.equal(realMb({ rssKb: 2048 }), 2, "no reading: the resident size");
	assert.deepEqual(unmatched(procs, {}, { self: -1 }).map((p) => [p.pid, p.mb]), [[10, 10240], [11, 490]]);
	assert.equal(biggestHeld({ unmatched: procs.map((p) => procHolder(p, "no-rule-process")) })[0].includes("10240 MB"), true);
	const order = [];
	const relief = createRelief({ act: async (i) => (order.push(i.pid), { ended: true }) });
	await relief.run(procs.map((p) => ({ ...p, act: "end", waste: true })));
	assert.deepEqual(order, [10, 11]);
});
