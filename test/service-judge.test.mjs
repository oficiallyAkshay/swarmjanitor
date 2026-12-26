// Ending, pausing or restarting an Apple service or a system process asks the one judge first (src/judge.mjs, kind
// "service"): a keep, or a judge that cannot answer, stops the act. A scan of the source fails when a file other than
// the two named lists signals, ends or removes something without it.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { test } from "node:test";
import { createFseventsd } from "../src/fseventsd.mjs";
import { judgeService } from "../src/judge.mjs";
import { switchOff } from "../src/services.mjs";

const sleepy = (list) => ({ protected: list });

test("service judge: an unnamed service, an unreadable list and a protected service are kept", async () => {
	assert.deepEqual(await judgeService({ label: "com.apple.example", pid: 7 }), { remove: true });
	assert.equal((await judgeService({ pid: 7 })).keep, "the service cannot be read");
	assert.equal((await judgeService({ label: "com.apple.example" }, { protected: "no list" })).keep, "the protected list cannot be read");
	const kept = await judgeService({ label: "com.apple.example" }, sleepy([{ name: "example", command: "apple\\.example" }]));
	assert.equal(kept.keep, "it is protected (example)");
});

function mac(judge) {
	const calls = [];
	const run = async (argv) => {
		calls.push(argv.join(" "));
		if (argv[0] === "/bin/ps") return { code: 0, out: argv[4].split(",").map((p) => `${p} 50`).join("\n") };
		if (argv[1] === "list") return { code: 0, out: `PID\tStatus\tLabel\n101\t0\tcom.apple.Siri.agent\n102\t0\tcom.apple.photoanalysisd\n` };
		return { code: 0, out: "" };
	};
	const kill = (pid, sig) => (calls.push(`kill ${sig} ${pid}`), true);
	return { calls, deps: { uid: 501, run, kill, app: null, judge } };
}
const LIST = [{ label: "com.apple.Siri.agent", how: "off" }, { label: "com.apple.photoanalysisd", how: "pause" }];
const signals = (c) => c.filter((x) => x.startsWith("kill ") || x.includes(" disable "));

test("service judge: a keep or a judge that fails stops every end, pause and turn-off of a service", async () => {
	for (const judge of [async () => ({ keep: "protected" }), async () => { throw new Error("broken"); }, async () => ({})]) {
		const m = mac(judge);
		await switchOff(mkdtempSync(join(tmpdir(), "svc-judge-")), LIST, m.deps);
		assert.deepEqual(signals(m.calls), []);
	}
	const m = mac((item) => judgeService(item));
	await switchOff(mkdtempSync(join(tmpdir(), "svc-judge-")), LIST, m.deps);
	assert.equal(signals(m.calls).length, 3);
	assert.ok(m.calls.includes("kill SIGKILL 101") && m.calls.includes("kill SIGSTOP 102"), "the judge lets an unprotected service go");
});

function fsev(judge) {
	const dir = mkdtempSync(join(tmpdir(), "svc-fsev-"));
	const runs = [];
	const lines = [];
	const cfg = { logPath: join(dir, "engine.log"), dryRun: false, fseventsdRestart: true, fseventsdRestartMb: 500, fseventsdLogMb: 1000, fseventsdRestartMinGapSec: 3600 };
	const sys = { run: (argv, o) => (runs.push(argv), o.onExit?.(0), true) };
	const f = createFseventsd(cfg, { sys, log: (l) => lines.push(l), readMb: async () => 1, judge, restartCommand: () => ["app", "--fseventsd-restart"], later: () => {} });
	return { f, runs, lines };
}
const tick = () => new Promise((r) => setImmediate(r));

test("service judge: the fseventsd restart runs only when the judge lets it", async () => {
	const kept = fsev(async () => ({ keep: "protected" }));
	kept.f.sample(600);
	await tick();
	assert.deepEqual(kept.runs, []);
	assert.match(kept.lines[0].result, /^kept: protected/);
	const broken = fsev(async () => { throw new Error("x"); });
	broken.f.sample(600);
	await tick();
	assert.deepEqual(broken.runs, []);
	const real = fsev(judgeService);
	real.f.sample(600);
	await tick();
	assert.equal(real.runs.length, 1);
});

// ── the scan: no other file ends, pauses or removes something without the judge ──────────────────────────────

/** Where a source file signals a process, ends a program by name, turns a launchd job off or removes a folder tree. */
const ACT = /process\.kill\((?!\s*\w+\s*,\s*0\s*\))|\.kill\(\s*["'`]?SIG|\bkillall\b|\bSIG(?:KILL|STOP|TERM)\b|["']bootout["']|["']disable["']|\bremoveTrees?\(/;

/** The files the scan lets act without the judge, each with its reason. */
const OUTSIDE = {
	"src/guards.mjs": "ends the child process Swarm Janitor started itself",
	"src/hooks.mjs": "ends the child process Swarm Janitor started itself",
	"src/canary.mjs": "ends the child process its own canary started",
	"src/heavy-trial.mjs": "ends the planted processes it started itself; the rule judges the runaway, and ending it is src/act.mjs",
	"src/probe.mjs": "ends the helper process the probe started",
	"src/act.mjs": "runs the act the judge already decided, on the exact item it judged",
	"src/platform/darwin.mjs": "the operating system's own service and folder commands, called only by an act the judge decided or by setup",
	"src/daemon.mjs": "listens for its own stop signal",
	"src/judge.mjs": "the judge itself holds only the word, never the act",
	"src/services.mjs": "asks the judge first (allowed)",
	"src/fseventsd.mjs": "asks the judge first (restart)",
	"src/virama.mjs": "a read timeout on a program it started",
	"src/heat.mjs": "a read timeout on a program it started",
	"src/setup.mjs": "installs and retires Swarm Janitor's own launchd jobs",
};

function sourceFiles(root) {
	const out = [];
	const walk = (d) => {
		for (const e of readdirSync(d, { withFileTypes: true })) {
			const p = join(d, e.name);
			if (e.isDirectory()) walk(p);
			else if (e.name.endsWith(".mjs")) out.push(p);
		}
	};
	walk(root);
	return out;
}

/** The files under `root/src` that act and are not in `outside`. */
const unjudged = (root, outside) => sourceFiles(join(root, "src")).map((f) => relative(root, f)).filter((f) => !outside[f] && ACT.test(readFileSync(join(root, f), "utf8").replace(/^\s*(\/\/|\*|\/\*).*$/gm, "")));

test("service judge: no file outside the named list ends, pauses or removes without the judge", () => {
	assert.deepEqual(unjudged(new URL("..", import.meta.url).pathname, OUTSIDE), []);
	for (const f of ["src/services.mjs", "src/fseventsd.mjs"]) assert.match(readFileSync(new URL(`../${f}`, import.meta.url), "utf8"), /judgeService/, `${f} asks the judge`);
});

test("service judge: a planted direct kill in a new file fails the scan", () => {
	const root = mkdtempSync(join(tmpdir(), "svc-plant-"));
	mkdirSync(join(root, "src"));
	writeFileSync(join(root, "src", "planted.mjs"), 'export const stop = (pid) => process.kill(pid, "SIGKILL");\n');
	writeFileSync(join(root, "src", "reader.mjs"), "export const alive = (pid) => process.kill(pid, 0);\n");
	assert.deepEqual(unjudged(root, OUTSIDE), ["src/planted.mjs"]);
});
