// The recorded guard cases (test/guard-cases/guards.json): for the same recorded state each guard gives the same
// acts, as data a Rust engine reads too (rust/tests/guards_port.rs). The Node engine passes every case.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { test } from "node:test";
import { createCanary, haltFile, isHalted } from "../src/canary.mjs";
import { createFseventsd, LEGACY_RESTART, LOG_SHOW, RESTART_FLAG } from "../src/fseventsd.mjs";
import { createGuards } from "../src/guards.mjs";
import { excludeList, spotlightCheck } from "../src/spotlight.mjs";
import { recordFile, reapply, restoreAll, serviceList, serviceSettings, servicesGuard, switchOff } from "../src/services.mjs";

const cases = JSON.parse(readFileSync(new URL("./guard-cases/guards.json", import.meta.url), "utf8"));
const ofKind = (kind) => cases.filter((c) => c.kind === kind);
const APP = "/Applications/Swarm Janitor.app";
const RESTART = Object.freeze([`${APP}/Contents/MacOS/Swarm Janitor`, RESTART_FLAG]);
const scratch = () => mkdtempSync(join(tmpdir(), "guard-case-"));
const topOf = (mb) => `PID    COMMAND          MEM\n${mb === null ? "1 launchd 20M" : `14256  fseventsd        ${mb}M`}\n`;

/** A fake run that records the acts of the programs it was asked to start. */
const recordingSys = (acts, prefix = "") => ({
	run(argv, opts = {}) {
		if (argv === LOG_SHOW) acts.push(`${prefix}save-log`);
		else if (argv === RESTART) acts.push(`${prefix}restart-app`);
		else if (argv === LEGACY_RESTART) acts.push(`${prefix}restart-legacy`);
		opts.onExit?.(0);
		return true;
	},
});

const judgeOf = (verdict) => () => {
	if (verdict === "unanswered") throw new Error("cannot answer");
	return verdict === "keep" ? { remove: true, keep: "a rule keeps it" } : { remove: true };
};

for (const c of ofKind("fseventsd")) {
	test(`guard case: ${c.id}`, () => {
		const dir = scratch();
		let t = 0;
		const acts = [];
		const f = createFseventsd(
			{ logPath: join(dir, "engine.log"), dryRun: false, fseventsdRestart: true, fseventsdRestartMb: 200, fseventsdLogMb: 100, fseventsdRestartMinGapSec: 3600 },
			{ sys: recordingSys(acts), log: (l) => l.result?.startsWith("kept") && acts.push("kept"), readMb: async () => null, judge: judgeOf(c.verdict), restartCommand: () => (c.app ? RESTART : null), now: () => t, later: () => {} },
		);
		for (const s of c.steps) {
			acts.length = 0;
			t = s.t;
			f.sample(s.mb);
			assert.deepEqual([...acts], s.acts, `${c.id} at ${s.t}`);
		}
	});
}

// The guards together: the fseventsd acts come from the programs the guard starts, the Spotlight check from its stand-in.
for (const c of ofKind("guards")) {
	test(`guard case: ${c.id}`, async () => {
		const dir = scratch();
		let t = c.start;
		let mb = null;
		const acts = [];
		const guards = createGuards({
			dir,
			home: dir,
			sys: recordingSys(acts, "fseventsd:"),
			top: async () => topOf(mb),
			spotlight: async () => void acts.push("spotlight:check"),
			spotlightAt: c.spotlightAt ?? null,
			restartCommand: () => RESTART,
			services: { tick() {}, settled: async () => {}, stop() {} },
			now: () => t,
			later: () => {},
			phaseMs: c.phaseMs ?? 0,
		});
		for (const s of c.steps) {
			acts.length = 0;
			t = s.t;
			mb = s.mb;
			guards.tick({});
			await guards.settled();
			assert.deepEqual([...acts], s.acts, `${c.id} at ${s.t}`);
			assert.equal(guards.deletesPaused(), s.paused, `${c.id} paused at ${s.t}`);
		}
	});
}

/** A stand-in Mac for the services: launchd's running pids, each one's CPU (50 percent unless set), every call in order. */
function fakeMac(running, cpu = {}, disableFails = [], app = true) {
	const calls = [];
	const labelOf = (pid) => Object.entries(running).find(([, p]) => String(p) === pid)?.[0];
	const run = async (argv) => {
		calls.push(argv.join(" "));
		if (argv[0] === "/bin/ps") return { code: 0, out: argv[4].split(",").map((p) => `  ${p}  ${cpu[labelOf(p)] ?? 50.0}`).join("\n") };
		if (argv[1] === "list") return { code: 0, out: `PID\tStatus\tLabel\n${Object.entries(running).map(([l, p]) => `${p}\t0\t${l}`).join("\n")}\n` };
		if (argv[1] === "disable" && disableFails.some((l) => argv[2].endsWith(`/${l}`))) return { code: 1, out: "" };
		return { code: 0, out: "" };
	};
	const kill = (pid, sig) => (calls.push(`kill ${sig} ${pid}`), true);
	return { calls, deps: { uid: 501, run, kill, app: app ? APP : null } };
}

/** The acts of the recorded calls, in the case's vocabulary. */
function actsOf(calls, running) {
	const label = (pid) => Object.entries(running).find(([, p]) => String(p) === pid)?.[0];
	const rules = [
		[/^\/bin\/launchctl disable gui\/501\/(.+)$/, (m) => `off:${m[1]}`],
		[/^\/bin\/launchctl enable gui\/501\/(.+)$/, (m) => `on:${m[1]}`],
		[/^\/bin\/launchctl kickstart gui\/501\/(.+)$/, (m) => `start:${m[1]}`],
		[/^kill SIGKILL (\d+)$/, (m) => `end:${label(m[1])}`],
		[/^kill SIGSTOP (\d+)$/, (m) => `pause:${label(m[1])}`],
		[/^kill SIGCONT (\d+)$/, (m) => `resume:${label(m[1])}`],
		[/^\/usr\/sbin\/taskpolicy -b -p (\d+)$/, (m) => `slow:${label(m[1])}`],
		[/^\/usr\/sbin\/taskpolicy -B -p (\d+)$/, (m) => `normal:${label(m[1])}`],
		[/--services-off (.+)$/, (m) => `helper-off:${m[1].split(" ").length}`],
		[/--services-on (.+)$/, (m) => `helper-on:${m[1].split(" ").length}`],
	];
	return calls.flatMap((call) => rules.flatMap(([re, f]) => (re.test(call) ? [f(call.match(re))] : [])));
}

const settingsOf = (c) => {
	const dir = scratch();
	writeFileSync(join(dir, "services.json"), JSON.stringify(c.settings ?? {}));
	return { dir, settings: serviceSettings(dir, {}) };
};
const judgeDeny = (c) => async (item) => ((c.deny ?? []).includes(item.label) ? { keep: "a rule keeps it" } : { remove: true });

for (const c of ofKind("services-tick")) {
	test(`guard case: ${c.id}`, async () => {
		const { dir } = settingsOf(c);
		const mac = fakeMac({ "com.apple.Siri.agent": 101 });
		if (c.record) writeFileSync(recordFile(dir), `${JSON.stringify({ off: [], paused: [], slowed: [], system: [] })}\n`);
		let t = 0;
		const lines = [];
		const guard = servicesGuard({ dir, now: () => t, log: (l) => lines.push(l), settings: () => serviceSettings(dir, {}), deps: mac.deps });
		for (const s of c.steps) {
			if (s.dropRecord) rmSync(recordFile(dir), { force: true });
			const before = lines.length;
			t = s.t;
			guard.tick({ cpuPct: s.cpu, pressure: s.pressure });
			await guard.settled();
			const fresh = lines.slice(before);
			const restored = fresh.find((l) => l.restored)?.restored;
			const act = fresh.some((l) => l.off) ? "off" : restored ? (restored.why.startsWith("cool") ? "restore:cool" : "restore:start") : null;
			assert.deepEqual({ act, acted: guard.acted() }, { act: s.act, acted: s.acted }, `${c.id} at ${s.t}`);
		}
	});
}

for (const c of ofKind("services-off")) {
	test(`guard case: ${c.id}`, async () => {
		const { dir, settings } = settingsOf(c);
		const mac = fakeMac(c.running, c.cpu, c.disableFails, c.app);
		const list = serviceList(settings).filter((s) => !c.onlyFor || c.onlyFor.includes(s.label));
		await switchOff(dir, list, { ...mac.deps, judge: judgeDeny(c) });
		assert.deepEqual(actsOf(mac.calls, c.running), c.expect);
	});
}

for (const c of ofKind("services-reapply")) {
	test(`guard case: ${c.id}`, async () => {
		const { dir, settings } = settingsOf(c);
		writeFileSync(recordFile(dir), `${JSON.stringify({ off: [], paused: [], slowed: [], system: [], ...c.record })}\n`);
		const mac = fakeMac(c.running, c.cpu);
		await reapply(dir, serviceList(settings), { ...mac.deps, judge: judgeDeny(c) });
		assert.deepEqual(actsOf(mac.calls, c.running), c.expect);
	});
}

for (const c of ofKind("services-restore")) {
	test(`guard case: ${c.id}`, async () => {
		const { dir } = settingsOf(c);
		writeFileSync(recordFile(dir), `${JSON.stringify({ off: [], paused: [], slowed: [], system: [], ...c.record })}\n`);
		const mac = fakeMac(c.running, {}, [], c.app);
		await restoreAll(dir, mac.deps);
		assert.deepEqual(actsOf(mac.calls, { ...c.running, "com.apple.weatherd": 55 }), c.expect);
	});
}

for (const c of ofKind("spotlight")) {
	test(`guard case: ${c.id}`, async () => {
		const home = realpathSync(scratch());
		for (const entry of c.tree) {
			if (entry.endsWith("/") || entry.endsWith(".git")) mkdirSync(join(home, entry), { recursive: true });
			else {
				mkdirSync(join(home, entry, ".."), { recursive: true });
				writeFileSync(join(home, entry), "x");
			}
		}
		const folders = (await excludeList({ homeDir: home, restMs: 0, spotlightExclude: c.exclude })).map((p) => relative(home, p));
		assert.deepEqual(folders, c.folders.slice().sort(), `${c.id}: folders`);
		const lines = [];
		const indexed = new Set(c.indexed.map((r) => join(home, r)));
		await spotlightCheck({ home, app: c.app ? APP : null, indexed: async (f) => indexed.has(f), run: (argv, { onExit }) => (onExit(0), true), log: (l) => lines.push(l), restMs: 0 });
		const [line] = lines;
		const acts = line.added ? [`spotlight-add:${line.added.length}`] : line.helper === "not installed" ? [`spotlight-named:${line.indexed.length}`] : [];
		assert.deepEqual(acts, c.acts, `${c.id}: acts`);
	});
}

for (const c of ofKind("canary-after")) {
	test(`guard case: ${c.id}`, async () => {
		const dir = scratch();
		if (c.halted) writeFileSync(haltFile(dir), "2026-01-01T00:00:00.000Z on abc Canary lost: x. Removals are stopped.\n");
		const lines = [];
		const canary = createCanary({ dir, now: () => 1000, log: (l) => lines.push(l), notify: async () => true, retest: Boolean(c.retest) });
		assert.equal(canary.tick(), true);
		const list = canary.planted();
		const pathOf = (name) => list.find((p) => p.name === name).path;
		for (const name of c.gone ?? []) rmSync(pathOf(name), { recursive: true, force: true });
		for (const name of c.ended ?? []) {
			process.kill(list.find((p) => p.name === name).pid, "SIGKILL");
			await new Promise((r) => setTimeout(r, 300));
		}
		await canary.afterRun((c.goes ?? []).map((name) => ({ path: pathOf(name) })));
		const { lost, cleared } = lines.find((l) => l.canary).canary;
		assert.deepEqual({ lost, halted: isHalted(dir), cleared: cleared !== undefined }, c.expect, c.id);
		canary.stop();
	});
}

for (const c of ofKind("canary-tick")) {
	test(`guard case: ${c.id}`, () => {
		const dir = scratch();
		let t = 0;
		for (const s of c.steps) {
			t = s.t;
			if (s.halted) writeFileSync(haltFile(dir), "halt\n");
			else rmSync(haltFile(dir), { force: true });
		}
		// A fresh canary for each step, on the clock of that step, with the state the step names.
		let last = c.lastAt ?? -Infinity;
		for (const s of c.steps) {
			t = s.t;
			if (s.halted) writeFileSync(haltFile(dir), "halt\n");
			else rmSync(haltFile(dir), { force: true });
			const canary = createCanary({ dir, now: () => t, log: () => {}, notify: async () => true, lastAt: last, phaseMs: c.phaseMs ?? 0, retest: Boolean(s.retest) });
			const planted = canary.tick();
			assert.equal(planted, s.plant, `${c.id} at ${s.t}`);
			if (planted) last = t;
			canary.stop();
			assert.equal(existsSync(join(dir, "canary")), false);
		}
	});
}
