// The services guard (src/services.mjs): switches unused Apple services off a little before the Mac is hot, and
// restores them after 5 unbroken cool minutes. Every program and signal is a recording stand-in: no test touches
// the real Mac's services.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { parseJobs } from "../src/launchd.mjs";
import { SERVICE_MARKS, SERVICES, parseCpu, readRecord, recordFile, restoreAll, serviceList, serviceSettings, servicesGuard } from "../src/services.mjs";

const UID = 501;
const APP = "/Applications/Swarm Janitor.app";

/** A stand-in Mac: launchd's running pids by label, each one's CPU (50 percent unless set), and every program run and signal sent, in order. */
function fakeMac(running = { "com.apple.Siri.agent": 101, "com.apple.photoanalysisd": 102, "com.apple.parsecd": 103, "com.apple.contactsd": 104 }) {
	const pids = new Map(Object.entries(running));
	const cpu = new Map();
	const calls = [];
	const run = async (argv) => {
		calls.push(argv.join(" "));
		if (argv[0] === "/bin/ps") return { code: 0, out: argv[4].split(",").map((p) => `  ${p}  ${cpu.get(Number(p)) ?? 50.0}`).join("\n") };
		if (argv[1] === "list") return { code: 0, out: `PID\tStatus\tLabel\n${[...pids].map(([l, p]) => `${p}\t0\t${l}`).join("\n")}\n-\t0\tcom.apple.gamed\n` };
		return { code: 0, out: "" };
	};
	const kill = (pid, sig) => (calls.push(`kill ${sig} ${pid}`), true);
	return { pids, cpu, calls, deps: { uid: UID, run, kill, app: APP } };
}

/** The guard on a clock the test moves; `feed(seconds, reading)` ticks once a second. */
function rig({ settings = {}, mac = fakeMac() } = {}) {
	const dir = mkdtempSync(join(tmpdir(), "services-"));
	if (settings) writeFileSync(join(dir, "services.json"), JSON.stringify(settings));
	let t = 1_000_000_000;
	const lines = [];
	const guard = servicesGuard({ dir, now: () => t, log: (l) => lines.push(l), settings: () => serviceSettings(dir, {}), deps: mac.deps });
	const feed = async (seconds, reading) => {
		for (let i = 0; i < seconds; i++) {
			t += 1000;
			guard.tick(reading);
			await guard.settled();
		}
	};
	return { dir, guard, lines, mac, feed, switches: () => lines.filter((l) => l.off || l.restored) };
}

const COOL = { cpuPct: 20, pressure: "normal" };
const WARM = { cpuPct: 70, pressure: "normal" };

test("act: CPU over 65 percent for 30 seconds switches the list off, pauses and slows the ones macOS restarts", async () => {
	const r = rig();
	await r.feed(29, WARM);
	assert.equal(r.guard.acted(), false, "29 seconds over 65 percent is not yet warm");
	await r.feed(2, WARM);
	assert.equal(r.guard.acted(), true);
	const { off } = r.switches()[0];
	assert.match(off.why, /CPU over 65 percent for 30 seconds/);
	assert.ok(r.mac.calls.includes(`/bin/launchctl disable gui/${UID}/com.apple.Siri.agent`));
	assert.ok(r.mac.calls.includes("kill SIGKILL 101"), "the running Siri agent ends once it is disabled");
	assert.ok(r.mac.calls.includes("kill SIGSTOP 102"), "photo analysis is paused: macOS starts it again");
	assert.ok(r.mac.calls.includes("/usr/sbin/taskpolicy -b -p 103"), "suggestions are slowed: a search may still call them");
	assert.deepEqual(off.system, ["com.apple.SubmitDiagInfo", "com.apple.analyticsd", "com.apple.contextstored"]);
	assert.ok(r.mac.calls.includes(`${APP}/Contents/MacOS/Swarm Janitor --services-off com.apple.SubmitDiagInfo com.apple.analyticsd com.apple.contextstored`));
	assert.equal(off.helper, "done");
	// Kept: dictation (and the Siri core it shares), FaceTime and iMessage, updates, the photo library.
	for (const kept of ["com.apple.corespeechd", "com.apple.assistantd", "com.apple.imagent", "com.apple.identityservicesd", "com.apple.softwareupdated", "com.apple.photolibraryd", "com.apple.cloudphotod"]) assert.ok(!SERVICES.some((s) => s.label === kept), kept);
	assert.ok(existsSync(recordFile(r.dir)));
});

test("act: memory pressure off normal acts at once", async () => {
	const r = rig();
	await r.feed(1, { cpuPct: 10, pressure: "warn" });
	assert.equal(r.guard.acted(), true);
	assert.equal(r.switches()[0].off.why, "memory warn");
});

test("stay acted while warm: a short cool spell does not restore, and a service macOS started again is paused again", async () => {
	const r = rig();
	await r.feed(31, WARM);
	await r.feed(4 * 60, COOL);
	await r.feed(5, WARM);
	await r.feed(4 * 60, COOL);
	assert.equal(r.guard.acted(), true, "4 cool minutes, then a warm spell, then 4 more: never 5 unbroken");
	assert.equal(r.switches().length, 1);
	// Photo analysis comes back under a new pid; the next reapply pauses it.
	r.mac.pids.set("com.apple.photoanalysisd", 202);
	await r.feed(31, WARM);
	assert.ok(r.mac.calls.includes("kill SIGSTOP 202"));
	assert.ok(readRecord(r.dir).paused.some((p) => p.pid === 202));
});

test("restore after 5 cool minutes: every service switched off, paused or slowed comes back", async () => {
	const r = rig();
	await r.feed(31, WARM);
	r.mac.calls.length = 0;
	await r.feed(5 * 60 - 1, COOL);
	assert.equal(r.guard.acted(), true, "one second short of 5 minutes");
	await r.feed(2, COOL);
	assert.equal(r.guard.acted(), false);
	const c = r.mac.calls;
	assert.ok(c.includes(`/bin/launchctl enable gui/${UID}/com.apple.Siri.agent`));
	assert.ok(c.includes(`/bin/launchctl kickstart gui/${UID}/com.apple.Siri.agent`), "what ran before is started again");
	assert.ok(!c.includes(`/bin/launchctl kickstart gui/${UID}/com.apple.gamed`), "what did not run stays on demand");
	assert.ok(c.includes(`/bin/launchctl enable gui/${UID}/com.apple.gamed`));
	assert.ok(c.includes("kill SIGCONT 102"));
	assert.ok(c.includes("/usr/sbin/taskpolicy -B -p 103"));
	assert.ok(c.includes(`${APP}/Contents/MacOS/Swarm Janitor --services-on com.apple.SubmitDiagInfo com.apple.analyticsd com.apple.contextstored`));
	assert.equal(existsSync(recordFile(r.dir)), false);
	// While cool nothing more is switched.
	await r.feed(10 * 60, COOL);
	assert.equal(r.switches().length, 2);
});

test("no switching on and off inside 5 minutes: a warm spell right after a restore waits for the gap", async () => {
	const r = rig();
	await r.feed(31, WARM);
	await r.feed(5 * 60 + 1, COOL);
	assert.equal(r.guard.acted(), false);
	await r.feed(4 * 60, { cpuPct: 90, pressure: "critical" });
	assert.equal(r.switches().length, 2, "no act within 5 minutes of the restore");
	await r.feed(61, { cpuPct: 90, pressure: "critical" });
	assert.equal(r.guard.acted(), true);
	assert.equal(r.switches().length, 3);
});

test("a paused pid that launchd no longer runs under its label is never signalled on restore", async () => {
	const r = rig();
	await r.feed(31, WARM);
	r.mac.pids.delete("com.apple.photoanalysisd");
	r.mac.calls.length = 0;
	const out = await restoreAll(r.dir, r.mac.deps);
	assert.ok(!r.mac.calls.includes("kill SIGCONT 102"));
	assert.ok(out.restored > 0);
});

test("one command restores all at any time; the guard then stops reapplying", async () => {
	const r = rig();
	await r.feed(31, WARM);
	await restoreAll(r.dir, r.mac.deps);
	await r.feed(31, WARM);
	assert.equal(r.guard.acted(), false, "the record is gone: the guard knows all was restored");
	assert.deepEqual(await restoreAll(r.dir, r.mac.deps), { restored: 0 }, "a second restore has nothing to do");
});

test("a restart restores at once what a crashed engine left switched off, and the gap holds the next act", async () => {
	const r = rig();
	await r.feed(31, WARM);
	let t = Date.now() + 10 * 60_000;
	const lines = [];
	const again = servicesGuard({ dir: r.dir, now: () => t, log: (l) => lines.push(l), settings: () => serviceSettings(r.dir, {}), deps: r.mac.deps });
	r.mac.calls.length = 0;
	t += 1000;
	again.tick(WARM);
	await again.settled();
	assert.equal(again.acted(), false);
	assert.equal(lines.find((l) => l.restored).restored.why, "engine start");
	assert.ok(r.mac.calls.includes("kill SIGCONT 102"));
	assert.equal(existsSync(recordFile(r.dir)), false);
	for (let i = 0; i < 60; i++) {
		t += 1000;
		again.tick(WARM);
		await again.settled();
	}
	assert.equal(again.acted(), false, "no act inside 5 minutes of the restore");
});

test("undo on stop: the engine's stop resumes and restores everything, even while warm", async () => {
	const r = rig();
	await r.feed(31, WARM);
	r.mac.calls.length = 0;
	await r.guard.stop();
	assert.equal(r.guard.acted(), false);
	assert.equal(r.lines.at(-1).restored.why, "engine stop");
	assert.ok(r.mac.calls.includes(`/bin/launchctl enable gui/${UID}/com.apple.Siri.agent`));
	assert.ok(r.mac.calls.includes("kill SIGCONT 102"));
	assert.equal(existsSync(recordFile(r.dir)), false);
	r.mac.calls.length = 0;
	await r.guard.stop();
	assert.deepEqual(r.mac.calls, [], "nothing switched: a stop runs nothing");
});

test("only busy services are paused: an idle one is left alone until it turns busy", async () => {
	const mac = fakeMac();
	mac.cpu.set(102, 0.4);
	const r = rig({ mac });
	await r.feed(31, WARM);
	assert.ok(!mac.calls.includes("kill SIGSTOP 102"), "idle photo analysis is not paused");
	assert.ok(mac.calls.includes(`/bin/launchctl disable gui/${UID}/com.apple.Siri.agent`), "debloat switches off an idle one that can stay off");
	mac.cpu.set(102, 170);
	await r.feed(31, WARM);
	assert.ok(mac.calls.includes("kill SIGSTOP 102"), "busy now: paused at the next reapply");
	assert.deepEqual([...parseCpu("  102 170.0\n 7 0.0\nbad\n")], [[102, 170], [7, 0]]);
});

test("contacts stay on unless the settings switch them off: the production Mac keeps them", async () => {
	const prod = rig();
	await prod.feed(31, WARM);
	assert.ok(!prod.mac.calls.some((c) => c.includes("com.apple.contactsd")), "default: contacts never touched");
	assert.ok(!prod.mac.calls.includes("kill SIGKILL 104"));
	const dev = rig({ settings: { contactsOff: true } });
	await dev.feed(31, WARM);
	assert.ok(dev.mac.calls.includes(`/bin/launchctl disable gui/${UID}/com.apple.contactsd`));
	assert.deepEqual(serviceList({ keep: ["com.apple.Siri.agent"] }).some((s) => s.label === "com.apple.Siri.agent"), false);
});

test("off in the settings, or for the tests, it never acts", async () => {
	const r = rig({ settings: { on: false } });
	await r.feed(31, WARM);
	assert.equal(r.guard.acted(), false);
	assert.equal(serviceSettings(r.dir, { SWARMJANITOR_SERVICES: "off" }).on, false);
	assert.deepEqual(serviceSettings(mkdtempSync(join(tmpdir(), "none-")), {}).marks, SERVICE_MARKS);
});

test("with no app, the system daemons are only named; macOS refusing a disable pauses instead", async () => {
	const mac = fakeMac();
	const run = mac.deps.run;
	mac.deps.run = async (argv) => (argv[1] === "disable" && argv[2].endsWith("com.apple.Siri.agent") ? { code: 150, out: "" } : run(argv));
	mac.deps.app = null;
	const r = rig({ mac });
	await r.feed(31, WARM);
	const { off } = r.switches()[0];
	assert.equal(off.helper, "not installed");
	assert.ok(off.paused.includes("com.apple.Siri.agent"));
	assert.ok(mac.calls.includes("kill SIGSTOP 101"));
	assert.ok(!mac.calls.includes("kill SIGKILL 101"));
});

test("launchctl list: running pids only, by label", () => {
	assert.deepEqual([...parseJobs("PID\tStatus\tLabel\n12\t0\tcom.apple.a\n-\t0\tcom.apple.b\n0\t0\tcom.apple.c\n")], [["com.apple.a", 12]]);
});

test("the command shows the record, and `services restore` restores all of it now", async () => {
	const { spawnSync } = await import("node:child_process");
	const { fileURLToPath } = await import("node:url");
	const { mkdirSync } = await import("node:fs");
	const bin = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
	const home = mkdtempSync(join(tmpdir(), "services-cli-"));
	const cli = (...a) => spawnSync(process.execPath, [bin, "services", ...a], { encoding: "utf8", timeout: 30_000, env: { ...process.env, HOME: home } });
	assert.equal(cli().stdout, "The services guard has switched nothing off.\n");
	assert.equal(cli("--json").stdout, '{"acted":false}\n');
	// An empty record: the restore runs only the read-only `launchctl list`.
	mkdirSync(join(home, ".swarmjanitor"));
	writeFileSync(recordFile(join(home, ".swarmjanitor")), JSON.stringify({ at: "2026-12-21T00:00:00.000Z", off: [], paused: [], slowed: [], system: [] }));
	assert.match(cli().stdout, /acted since 2026-12-21/);
	assert.match(cli("--json").stdout, /"at":"2026-12-21/);
	const r = cli("restore", "--json");
	assert.equal(r.status, 0, r.stderr);
	assert.deepEqual(JSON.parse(r.stdout), { restored: 0, system: 0, helper: null });
	assert.equal(existsSync(recordFile(join(home, ".swarmjanitor"))), false);
	assert.equal(cli("x").status, 64);
});

test("the guards tick the services guard with the watch's reading, and wait for it", async () => {
	const { createGuards } = await import("../src/guards.mjs");
	const seen = [];
	const services = { tick: (r) => seen.push(r), settled: async () => seen.push("settled"), stop: async () => seen.push("stop") };
	const g = createGuards({ dir: mkdtempSync(join(tmpdir(), "guards-")), home: "/nowhere", top: async () => null, spotlight: async () => {}, services, now: () => 0 });
	g.tick(WARM);
	await g.settled();
	await g.stop();
	assert.deepEqual(seen, [WARM, "settled", "stop"]);
});

test("a helper that fails to switch system services back on keeps the record with only what is still off", async () => {
	const mac = fakeMac();
	const r = rig({ mac });
	await r.feed(31, WARM);
	const run = mac.deps.run;
	mac.deps.run = async (argv) => (argv.includes("--services-on") ? { code: 5, out: "" } : run(argv));
	const out = await restoreAll(r.dir, mac.deps);
	assert.equal(out.helper, "failed: 5");
	const kept = readRecord(r.dir);
	assert.deepEqual(kept.system, ["com.apple.SubmitDiagInfo", "com.apple.analyticsd", "com.apple.contextstored"]);
	assert.deepEqual([kept.off, kept.paused, kept.slowed], [[], [], []], "the user services are restored and left out");
	// The next restore tries again, and removes the record once the helper answers.
	mac.deps.run = run;
	assert.equal((await restoreAll(r.dir, mac.deps)).helper, "done");
	assert.equal(existsSync(recordFile(r.dir)), false);
});

test("a missing helper does not keep the record", async () => {
	const mac = fakeMac();
	const r = rig({ mac });
	await r.feed(31, WARM);
	const out = await restoreAll(r.dir, { ...mac.deps, app: null });
	assert.equal(out.helper, "not installed");
	assert.equal(existsSync(recordFile(r.dir)), false);
});
