// The pressure test: real processes that hold memory, planted as leftovers (a test run and a headless browser whose
// parent is gone) beside the same shapes with a live parent, under memory pressure the probe reports. The whole
// engine runs (runDaemon); the test carries out the acts it gives, on what it planted only. Each leftover holder is
// ended within the spell's 5 minutes, the pressure then falls back, and the spell line names the memory freed; the
// holders with a live parent are never ended or paused.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { runDaemon } from "../src/daemon.mjs";
import { MARKS } from "../src/engine.mjs";
import { isAlive } from "../src/proc.mjs";
import { JUDGE_KINDS } from "../src/judge.mjs";
import { RULES_DIR, loadRules, rulesFile } from "../src/rules.mjs";
import { SPELL } from "../src/spells.mjs";
import { holder } from "./_lib/plant.mjs";

const HOLD_MB = 64;
const PROC_URL = new URL("../src/proc.mjs", import.meta.url).href;

/** A stand-in probe: warn while any of `pids` lives, then normal; the real process list on request. */
function pressureProbe(dir, pids) {
	const file = join(dir, "probe.mjs");
	writeFileSync(
		file,
		`#!${process.execPath}
import { isAlive, readProcesses } from ${JSON.stringify(PROC_URL)};
const say = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
const pids = ${JSON.stringify(pids)};
let level = 0;
const check = () => { const l = pids.some(isAlive) ? 2 : 1; if (l !== level) say({ pressure: (level = l) }); };
check();
setInterval(check, 200);
const procs = async () => (await readProcesses()).map((p) => ({ pid: p.pid, ppid: p.ppid, uid: p.uid, startMs: p.started, rssKb: p.rssKb, cpuMs: 0, stopped: p.stat.startsWith("T"), command: p.command }));
process.stdin.setEncoding("utf8");
process.stdin.on("data", async (d) => { for (const l of d.split("\\n")) if (l === "procs") say({ procs: await procs() }); else if (l === "self") say({ self: { cpuMs: 1 } }); });
process.stdin.on("end", () => process.exit(0));
`,
	);
	chmodSync(file, 0o755);
	return file;
}

const stopped = (pid) => execFileSync("/bin/ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).trim().startsWith("T");

async function waitFor(ok, ms) {
	const end = Date.now() + ms;
	while (!ok()) {
		if (Date.now() > end) return false;
		await new Promise((r) => setTimeout(r, 100));
	}
	return true;
}

test("pressure: leftover memory holders are ended within 5 minutes of memory pressure; holders with a live parent stay", { timeout: SPELL.endWithinMs + 60_000 }, async () => {
	const root = mkdtempSync(join(tmpdir(), "pressure-"));
	const dir = join(root, "settings");
	const browser = (profile) => `${join(root, "Chromium.app/Contents/MacOS/chrome-headless-shell")} --headless=new --user-data-dir=${join(root, profile)}`;
	const left = [await holder(root, "node --test planted-left.test.mjs", { mb: HOLD_MB }), await holder(root, browser("left-profile"), { mb: HOLD_MB })];
	const live = [await holder(root, "node --test planted-live.test.mjs", { mb: HOLD_MB, parent: "owned" }), await holder(root, browser("live-profile"), { mb: HOLD_MB, parent: "owned" })];
	const planted = new Set([...left, ...live].map((h) => h.pid));
	const saved = process.env.SWARMJANITOR_PROBE;
	try {
		// The planted holders are new: their rules' grace, the time a fresh process gets, is 0 here, as a user sets it.
		// The folder rules are off, so no walk of this Mac's folders holds up the stop.
		const { rules } = await loadRules(RULES_DIR, JUDGE_KINDS);
		const user = Object.fromEntries(rules.filter((r) => r.subject === "folder").map((r) => [r.name, { on: false }]));
		for (const name of ["orphan-test-run", "orphan-headless-browser"]) user[name] = { marks: { graceMinutes: 0 } };
		mkdirSync(dir);
		writeFileSync(rulesFile(dir), JSON.stringify(user));
		process.env.SWARMJANITOR_PROBE = pressureProbe(root, left.map((h) => h.pid));

		const lines = [];
		const acts = [];
		const t0 = Date.now();
		// The acts are carried out on the planted holders alone; anything else on this Mac is only noted.
		const act = async (item) => {
			if (!planted.has(item.pid)) return {};
			acts.push({ pid: item.pid, act: item.act, ms: Date.now() - t0 });
			if (item.act !== "end") return {};
			process.kill(item.pid, "SIGTERM");
			return { ended: true };
		};
		const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
		const running = runDaemon({ dir, marks: { ...MARKS, diskLowPct: 0 }, log: (o) => lines.push(o), guards, act });
		let ended;
		try {
			ended = await waitFor(() => lines.some((l) => l.memorySpell || l.stop), SPELL.endWithinMs);
		} finally {
			process.emit("SIGTERM");
			await running;
		}
		const spell = lines.find((l) => l.memorySpell)?.memorySpell;
		assert.ok(ended && spell, `the spell did not end within ${SPELL.endWithinMs / 1000} s: ${JSON.stringify(acts)}`);
		for (const h of left) {
			const end = acts.find((a) => a.pid === h.pid && a.act === "end");
			assert.ok(end, `leftover ${h.pid} was not ended: ${JSON.stringify(acts)}`);
			assert.ok(end.ms <= SPELL.endWithinMs, `leftover ${h.pid} ended after ${end.ms} ms`);
			assert.ok(await waitFor(() => !isAlive(h.pid), 5000), `leftover ${h.pid} still runs`);
		}
		assert.equal(spell.peak, "warn");
		assert.ok(spell.sec <= SPELL.endWithinMs / 1000, String(spell.sec));
		// Each ended holder's memory counts as freed: at least most of what it held.
		assert.ok(spell.freedMb >= left.length * HOLD_MB * 0.9, `freed ${spell.freedMb} MB`);
		for (const h of live) {
			assert.ok(!acts.some((a) => a.pid === h.pid && (a.act === "end" || a.act === "pause")), `live holder ${h.pid} was acted on: ${JSON.stringify(acts)}`);
			assert.ok(isAlive(h.pid) && !stopped(h.pid), `live holder ${h.pid} no longer runs`);
		}
	} finally {
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
		for (const pid of planted)
			if (isAlive(pid)) {
				process.kill(pid, "SIGCONT");
				process.kill(pid, "SIGKILL");
			}
	}
});
