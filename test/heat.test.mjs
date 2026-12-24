// CPU heat: each CPU-hot spell logs one cpu-spell line, and ends within 5 minutes by slowing, then pausing, bulk work
// (never ending it), which resumes once cool; high CPU never starts the slow loop.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { cpuSpells, listenerPids, serves } from "../src/heat.mjs";
import { createRelief } from "../src/relief.mjs";
import { createReport } from "../src/report.mjs";

const UID = 501;
const p = (pid, ppid, command, extra = {}) => ({ pid, ppid, uid: UID, stat: "R", cpuMs: 0, rssKb: 1024, started: 0, startKey: `k${pid}`, command, ...extra });

test("cpu-spell: one line per spell, from the moment CPU went over 80 percent to the first reading back under", () => {
	let t = 0;
	const lines = [];
	const spells = cpuSpells({ now: () => t, log: (o) => lines.push(o) });
	spells.tick({ hot: false, since: null });
	t = 61_000;
	spells.tick({ hot: true, since: 1000 });
	spells.acted({ act: "slow", pid: 7, command: "/usr/local/bin/node build.mjs" });
	spells.acted({ act: "slow", pid: 7, command: "/usr/local/bin/node build.mjs" });
	spells.acted({ act: "pause", pid: 8, command: "/usr/bin/xcodebuild test" });
	spells.acted({ act: "end", pid: 9, command: "/usr/bin/other" });
	t = 181_000;
	spells.tick({ hot: true, since: 1000 });
	assert.deepEqual(lines, []);
	t = 182_000;
	spells.tick({ hot: false, since: null });
	assert.deepEqual(lines, [{ cpuSpell: { start: new Date(1000).toISOString(), end: new Date(182_000).toISOString(), lengthMs: 181_000, slowed: ["node build.mjs (7)"], paused: ["xcodebuild (8)"], handStep: null } }]);
	// Cool again: no line, and an act outside a spell is not counted.
	spells.acted({ act: "slow", pid: 7, command: "x" });
	spells.tick({ hot: false, since: null });
	assert.equal(lines.length, 1);
});

test("cpu-spell-hand-step: the stays-hot alert sent in a spell is its hand step", async () => {
	let t = 0;
	const lines = [];
	const spells = cpuSpells({ now: () => t, log: (o) => lines.push(o) });
	const report = createReport({ now: () => t, notify: async () => {}, onAlert: (state) => spells.handStep(`alert: ${state}`), sizes: async () => new Map() });
	spells.tick({ hot: true, since: 0 });
	report.tick({ diskLow: false, hot: true });
	t = 10 * 60_000;
	await report.tick({ diskLow: false, hot: true });
	t += 1000;
	spells.tick({ hot: false, since: null });
	assert.equal(lines[0].cpuSpell.handStep, "alert: the Mac stays hot");
});

test("cpu-slow-ends-with-spell: a slow made for CPU heat is undone when the CPU spell ends while memory is still hot", async () => {
	const acts = [];
	const relief = createRelief({ act: async (item) => (acts.push([item.act, item.pid]), item.act === "slow" ? { slowed: true } : item.act === "pause" ? { paused: true } : { resumed: true }) });
	await relief.run([{ ...p(20, 1, "/x/node a.mjs"), act: "slow", waste: true, cpu: true }, { ...p(21, 1, "/x/node b.mjs"), act: "pause", waste: true }], {});
	await relief.resume(() => true, { cpuHot: true });
	assert.deepEqual(acts, [["slow", 20], ["pause", 21]], "still hot: nothing resumed");
	await relief.resume(() => true, { cpuHot: false });
	assert.deepEqual(acts.slice(2), [["resume", 20]], "memory still hot: the CPU slow ends, the other hold stays");
	await relief.resume(() => false, { cpuHot: false });
	assert.deepEqual(acts.slice(3), [["resume", 21]]);
});

test("restart-releases-protected: a slowed process the rule now protects is back at normal speed after a restart", async () => {
	const dir = mkdtempSync(join(tmpdir(), "heat-"));
	const first = createRelief({ dir, act: async () => ({ slowed: true }) });
	await first.run([{ ...p(20, 1, "/x/node serve.mjs"), act: "slow", waste: true, cpu: true }, { ...p(21, 1, "/x/node batch.mjs"), act: "slow", waste: true, cpu: true }], {});
	const acts = [];
	const second = createRelief({ dir, act: async (item) => (acts.push([item.act, item.pid, item.was]), { resumed: true }) });
	const byPid = new Map([p(20, 1, "/x/node serve.mjs"), p(21, 1, "/x/node batch.mjs")].map((q) => [q.pid, q]));
	await second.release((held) => serves(byPid.get(held.pid), byPid, new Set([20])));
	assert.deepEqual(acts, [["resume", 20, ["slow"]]]);
	const third = createRelief({ dir, act: async () => ({}) });
	await third.release(() => false);
	rmSync(dir, { recursive: true, force: true });
});

test("listener-pids: the pids with a listening port or a bound local socket, never a connected end", async () => {
	const out = { "-iTCP": "p100\np101\n", "-U": "p200\nn/tmp/s.sock\np201\nn->0xabc\np202\nn\n" };
	const execImpl = (bin, args, opts, cb) => cb(null, args.includes("-iTCP") ? out["-iTCP"] : out["-U"]);
	assert.deepEqual([...(await listenerPids({ execImpl }))].sort(), [100, 101, 200]);
	assert.deepEqual([...(await listenerPids({ execImpl: (b, a, o, cb) => cb(Object.assign(new Error("x"), { code: 2 }), "") }))], []);
});
