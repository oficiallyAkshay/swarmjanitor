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
