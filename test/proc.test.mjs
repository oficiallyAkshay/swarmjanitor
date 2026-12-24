// Virama's process reader (src/proc.mjs): the process table.

import assert from "node:assert/strict";
import { test } from "node:test";
import { parsePs, samePid } from "../src/proc.mjs";

const T1 = "Wed Nov 25 21:00:00 2026";
const T2 = "Wed Nov 25 21:05:00 2026";

function table(rows) {
	return parsePs(rows.map(([pid, ppid, stat, start, cmd]) => `${pid} ${ppid} ${stat} 12.5 ${start} ${cmd}`).join("\n"));
}

test("a pid counts as the same process only while its start time matches", () => {
	const procs = table([[700, 1, "S", T1, "node --test x"]]);
	assert.equal(samePid(procs, 700, T1), true);
	assert.equal(samePid(procs, 700, T2), false, "a reused pid is another process");
	assert.equal(samePid(procs, 701, T1), false);
});

test("parsePs: reads the user id when ps gives it, and leaves it out when not", () => {
	const [withUid] = parsePs("  412     1   501 Ss    0.0  2048 Mon Dec 21 09:00:00 2026 /usr/bin/node worker.mjs");
	assert.equal(withUid.uid, 501);
	assert.equal(withUid.stat, "Ss");
	assert.equal(withUid.command, "/usr/bin/node worker.mjs");
	const [without] = parsePs("  412     1 Ss    0.0  2048 Mon Dec 21 09:00:00 2026 /usr/bin/node worker.mjs");
	assert.equal(without.uid, undefined);
	assert.equal(without.stat, "Ss");
});

test("fallback-ps-async: readProcesses reads through the timed reader and never blocks the loop", async () => {
	const { readProcesses } = await import("../src/proc.mjs");
	const { READ_TIMEOUT_MS, runText } = await import("../src/virama.mjs");
	const line = "  42     1   501 S     0.0   100 Wed Nov 25 21:19:03 2026 /bin/sleep 5\n";
	let ticks = 0;
	const timer = setInterval(() => ticks++, 5);
	let seen;
	const list = await readProcesses(async (file, args, opts) => {
		seen = { file, args, opts };
		await new Promise((r) => setTimeout(r, 80));
		return line;
	});
	clearInterval(timer);
	assert.ok(ticks >= 3, `the loop ticked ${ticks} times while ps was read`);
	assert.equal(list[0].pid, 42);
	assert.ok(seen.args.includes("-axww"));
	assert.equal(READ_TIMEOUT_MS, 20_000);
	await assert.rejects(readProcesses(async () => { throw new Error("timed out"); }), /timed out/);
	assert.equal(typeof runText, "function");
});
