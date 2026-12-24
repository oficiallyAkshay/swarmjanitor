// The new process rules: each ends what it matches and keeps what has a live owner, each shown on a planted
// process list with one of each; a process no rule matches is only named, never ended.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS, useRules } from "../src/judge.mjs";
import { claudeScratchName } from "../src/owners/transcripts.mjs";
import { createRegistry, processPass, unmatched } from "../src/rules.mjs";
import { headlessProfile } from "../src/rules/orphan-headless-browser.mjs";
import { sessionShaped } from "../src/rules/gone-session-leftover.mjs";
import { toolServerShaped } from "../src/rules/unconnected-tool-server.mjs";
import { devServerShaped } from "../src/rules/idle-dev-server.mjs";
import { testShaped } from "../src/rules/orphan-test-run.mjs";
import { runsFrom } from "../src/rules/gone-job-app.mjs";
import { deviceOf } from "../src/rules/idle-simulator.mjs";
import { createQuiet, tcpOf } from "../src/shapes.mjs";

const MIN = 60_000;
const T0 = Date.now();
const OLD = T0 - 120 * MIN;
const proc = (pid, ppid, command, more = {}) => ({ pid, ppid, uid: process.getuid(), started: OLD, startKey: String(OLD + pid), rssKb: 10_240, command, ...more });

/** One pass of every shipped rule over `processes`: `{ rules, unmatched }`, as the fast loop logs them. */
async function pass(processes, ctx = {}) {
	ctx = { launchdJobs: async () => new Set(), ...ctx };
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	try {
		const rules = await processPass(registry.current(), { processes, look: { launchdJobs: ctx.launchdJobs }, ctx: { tempRoots: ["/tmp"], scratchRoot: "/private/tmp/claude-501", ...ctx } });
		return { rules, unmatched: unmatched(processes, rules) };
	} finally {
		useRules(null);
	}
}
const goes = (r, rule) => r.rules[rule].goes.map((g) => [g.pid, g.act]);

test("orphan-headless-browser: a test browser whose test is gone ends; one whose test runs stays", async () => {
	const chrome = "/opt/Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing";
	assert.equal(headlessProfile(`${chrome} --enable-automation --remote-debugging-pipe --user-data-dir=/tmp/pw-2`, ["/tmp"]), "/tmp/pw-2");
	assert.equal(headlessProfile(`${chrome} --user-data-dir=/tmp/pw-2`, ["/tmp"]), null);
	const r = await pass([
		proc(10, 1, `${chrome} --enable-automation --remote-debugging-pipe --user-data-dir=/tmp/pw-gone`),
		proc(20, 30, `${chrome} --enable-automation --remote-debugging-pipe --user-data-dir=/tmp/pw-live`),
		proc(30, 1, "/usr/local/bin/node /code/app/node_modules/.bin/playwright test"),
	]);
	assert.deepEqual(goes(r, "orphan-headless-browser"), [[10, "end"]]);
});

test("gone-session-leftover: a tree a gone session started ends at its root; one under a live session stays", async () => {
	const shell = (n) => `/bin/zsh -c source /Users/foo/.claude/shell-snapshots/snapshot-zsh-1-ab${n}.sh && eval 'npm run watch' < /dev/null && pwd -P >| /var/folders/x/T/claude-ab${n}c-cwd`;
	assert.ok(sessionShaped(shell(1)));
	assert.ok(sessionShaped("node /private/tmp/claude-501/-code-app/s1/scratchpad/poll.js", "/private/tmp/claude-501"));
	assert.ok(!sessionShaped("/bin/zsh -l", "/private/tmp/claude-501"));
	const r = await pass([
		proc(100, 1, shell(1)),
		proc(101, 100, "node /code/app/node_modules/.bin/tsc --watch"),
		proc(200, 300, shell(2)),
		proc(300, 1, "claude"),
		proc(400, 1, "node /private/tmp/claude-501/-code-app/s1/scratchpad/poll.js"),
	]);
	assert.equal(r.rules["gone-session-leftover"].candidates, 3);
	assert.deepEqual(goes(r, "gone-session-leftover"), [
		[100, "end"],
		[400, "end"],
	]);
});

test("unconnected-tool-server: a tool server whose client is gone ends; one under a live client stays", async () => {
	assert.ok(toolServerShaped("npx -y @acme/files-server /code"));
	assert.ok(toolServerShaped("/Users/foo/.local/bin/uvx acme-fetch-server"));
	assert.ok(toolServerShaped("node /Users/foo/.npm/_npx/1a2b/node_modules/.bin/acme-server"));
	assert.ok(!toolServerShaped("node /code/app/server.js"));
	const r = await pass([
		proc(500, 1, "npm exec @acme/files-server"),
		proc(501, 500, "node /Users/foo/.npm/_npx/1a2b/node_modules/.bin/files-server"),
		proc(600, 700, "uvx acme-fetch-server"),
		proc(700, 1, "claude"),
	]);
	assert.deepEqual(goes(r, "unconnected-tool-server"), [[500, "end"]]);
});

test("idle-dev-server: a server with no request for 60 minutes ends; one that served, or holds a connection, stays", async () => {
	assert.ok(devServerShaped("node /code/web/node_modules/.bin/next dev"));
	assert.ok(devServerShaped("python3 -m http.server 8000"));
	assert.ok(!devServerShaped("node /code/web/build.js"));
	const quiet = createQuiet();
	const tcp = { 800: { listening: 1, connected: 0 }, 801: { listening: 1, connected: 0 }, 802: { listening: 1, connected: 2 }, 803: { listening: 0, connected: 0 } };
	const list = (cpu) => [
		proc(800, 1, "node /code/a/node_modules/.bin/vite dev", { cpuMs: 1000 }),
		proc(801, 1, "npm run dev", { cpuMs: 1000 + cpu }),
		proc(802, 1, "python3 -m http.server 8000", { cpuMs: 50 }),
		proc(803, 1, "node /code/b/node_modules/.bin/tsx start", { cpuMs: 9 }),
	];
	const ctx = { quietServers: quiet, look: { tcpOf: async (pid) => tcp[pid] } };
	const first = await pass(list(0), { ...ctx, now: T0 });
	assert.deepEqual(goes(first, "idle-dev-server"), []);
	// An hour on: 801 served a request just now (its CPU time grew), the others did not.
	const later = await pass(list(5000), { ...ctx, now: T0 + 61 * MIN });
	assert.deepEqual(goes(later, "idle-dev-server"), [[800, "end"]]);
});

test("quiet-headless-job: a job quiet for 30 minutes with no live board run ends; a live run's job and a writing job stay", async () => {
	const root = mkdtempSync(join(tmpdir(), "jobs-"));
	const sessionsDir = join(root, "sessions");
	const historyDir = join(root, "projects");
	const worktrees = join(root, "wt");
	mkdirSync(sessionsDir);
	const db = join(root, "board.db");
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE runs (id TEXT, state TEXT)");
	d.exec("INSERT INTO runs VALUES ('run-done', 'done'), ('run-live', 'running'), ('run-busy', 'done')");
	d.close();
	const old = new Date(T0 - 90 * MIN);
	const job = (pid, run, wroteAt) => {
		const cwd = join(worktrees, run);
		mkdirSync(cwd, { recursive: true });
		writeFileSync(join(sessionsDir, `${pid}.json`), JSON.stringify({ pid, sessionId: `s-${pid}`, cwd, entrypoint: "sdk-cli" }));
		const folder = join(historyDir, claudeScratchName(cwd));
		mkdirSync(folder, { recursive: true });
		const file = join(folder, `s-${pid}.jsonl`);
		writeFileSync(file, "{}\n");
		utimesSync(file, wroteAt, wroteAt);
		return proc(pid, 1, "/opt/agents/bin/agent-job -p --output-format stream-json");
	};
	const processes = [job(900, "run-done", old), job(901, "run-live", old), job(902, "run-busy", new Date(T0 - MIN)), proc(903, 1, "claude")];
	const r = await pass(processes, { now: T0, sessionsDir, historyDir, boards: [{ db, worktrees }] });
	assert.equal(r.rules["quiet-headless-job"].candidates, 3);
	assert.deepEqual(goes(r, "quiet-headless-job"), [[900, "end"]]);
	// A job run by the program the protected list names as an open session stays, whatever the rule says.
	const claudeJob = { ...job(904, "run-done", old), command: "claude -p --output-format stream-json" };
	const guarded = await pass([claudeJob], { now: T0, sessionsDir, historyDir, boards: [{ db, worktrees }] });
	assert.equal(guarded.rules["quiet-headless-job"].candidates, 1);
	assert.deepEqual(goes(guarded, "quiet-headless-job"), []);
	// With no board set, a live board run cannot be ruled out: every job stays.
	const none = await pass(processes, { now: T0, sessionsDir, historyDir });
	assert.deepEqual(goes(none, "quiet-headless-job"), []);
});

test("gone-job-app: an app running from a board job folder whose run is over ends; one whose run is live stays", async () => {
	const root = mkdtempSync(join(tmpdir(), "job-apps-"));
	const worktrees = join(root, "wt");
	const db = join(root, "board.db");
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE runs (id TEXT, state TEXT)");
	d.exec("INSERT INTO runs VALUES ('run-over', 'done'), ('run-live', 'running')");
	d.close();
	const app = (run) => join(worktrees, "demo-repo", run, ".proof", "Proof.app", "Contents", "MacOS", "Proof");
	assert.equal(runsFrom(`${app("run-over")} --serve`), app("run-over"));
	assert.equal(runsFrom(`/usr/local/bin/node ${worktrees}/demo-repo/run-live/.proof/serve.mjs`), `${worktrees}/demo-repo/run-live/.proof/serve.mjs`);
	assert.equal(runsFrom("npm run dev"), null);
	const processes = [
		proc(1700, 1, `${app("run-over")} --serve`),
		proc(1701, 1700, `${app("run-over")} --helper`),
		proc(1710, 1, `${app("run-live")} --serve`),
		proc(1720, 1, `/usr/local/bin/node ${worktrees}/demo-repo/run-live/.proof/serve.mjs`),
		proc(1730, 1, `${join(worktrees, "demo-repo", "run-unknown", "bin", "tool")}`),
		proc(1740, 1, "/opt/tools/bin/other-app"),
	];
	const boards = [{ db, worktrees }];
	const r = await pass(processes, { now: T0, boards });
	assert.equal(r.rules["gone-job-app"].candidates, 4);
	assert.deepEqual(goes(r, "gone-job-app"), [[1700, "end"]]);
	// Just started: it stays for its grace minutes even when its run is over.
	const young = await pass([{ ...processes[0], started: T0 - 30_000 }], { now: T0, boards });
	assert.deepEqual(goes(young, "gone-job-app"), []);
	// With no board set, no run is known to be over: every app stays.
	const none = await pass(processes, { now: T0 });
	assert.deepEqual(goes(none, "gone-job-app"), []);
	// A board whose records cannot be read keeps every app.
	const unread = await pass(processes, { now: T0, boards: [{ db: join(root, "missing.db"), worktrees }] });
	assert.deepEqual(goes(unread, "gone-job-app"), []);
});

test("orphan-test-run: a test run whose runner is gone ends; one whose runner runs stays", async () => {
	assert.ok(testShaped("/usr/local/bin/node --test test/a.test.mjs"));
	assert.ok(testShaped("node /code/a/node_modules/vitest/dist/workers/forks.js"));
	assert.ok(testShaped("python3 -m pytest tests/test_api.py"));
	assert.ok(!testShaped("/usr/bin/testd --daemon"));
	assert.ok(!testShaped("node server.js"));
	const r = await pass([
		proc(1000, 1, "/usr/local/bin/node --test test/a.test.mjs"),
		proc(1001, 1000, "/usr/local/bin/node --test-reporter=tap test/b.test.mjs"),
		proc(1100, 1200, "node /code/a/node_modules/vitest/dist/workers/forks.js"),
		proc(1200, 1, "node /code/a/node_modules/.bin/vitest run"),
	]);
	assert.deepEqual(goes(r, "orphan-test-run"), [[1000, "end"]]);
});

test("fast-loop-cpu: one pass of every rule over 700 processes, 35 with 7,600-character command lines, stays far under the engine's CPU budget", async () => {
	// The fast loop runs every 30 seconds; at 1 percent of one core the whole engine has 300 ms of CPU for each of them.
	// One pass took 120 ms on such a list (a map of every process built for each process asked, and a pattern tried again
	// at every place of a long command line); it may take a fifth of the budget.
	const flags = Array.from({ length: 120 }, (_, i) => `--enable-feature-number-${i}=AlphaBetaGammaDelta${i},EpsilonZeta${i}`).join(" ");
	const list = Array.from({ length: 700 }, (_, i) => proc(1000 + i, 1, i % 20 === 0 ? `/Applications/Some Helper.app/Contents/MacOS/Some Helper --type=renderer ${flags}` : `/usr/libexec/daemon${i} -flag value`));
	await pass(list);
	// The least of 5 passes: a collection or another thread that happens to run during one pass is not the pass's cost.
	let msPerPass = Infinity;
	for (let k = 0; k < 5; k++) {
		const before = process.cpuUsage();
		await pass(list);
		const { user, system } = process.cpuUsage(before);
		msPerPass = Math.min(msPerPass, (user + system) / 1000);
	}
	assert.ok(msPerPass <= 60, `one pass used ${msPerPass.toFixed(1)} ms of CPU`);
});

test("idle-simulator: a simulator no session used for 30 minutes ends; one a session used stays", async () => {
	const dev = (id) => `/Users/foo/Library/Developer/CoreSimulator/Devices/${id}/data`;
	const A = "11111111-2222-3333-4444-555555555555";
	const B = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
	assert.equal(deviceOf(`launchd_sim ${dev(A)}/var/run/launchd_bootstrap.plist`), A);
	const quiet = createQuiet();
	const sims = [
		proc(1300, 1290, `launchd_sim ${dev(A)}/var/run/launchd_bootstrap.plist`),
		proc(1301, 1300, `${dev(A)}/Containers/Bundle/Application/X/App.app/App`),
		proc(1400, 1290, `launchd_sim ${dev(B)}/var/run/launchd_bootstrap.plist`),
		proc(1290, 1, "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Resources/bin/simservice"),
	];
	const first = await pass(sims, { quietDevices: quiet, now: T0 });
	assert.deepEqual(goes(first, "idle-simulator"), []);
	// A session installs on B at minute 20; at minute 31 only A has gone unused for 30 minutes.
	await pass([...sims, proc(1500, 1600, `xcrun simctl install ${B} App.app`), proc(1600, 1, "claude")], { quietDevices: quiet, now: T0 + 20 * MIN });
	const later = await pass(sims, { quietDevices: quiet, now: T0 + 31 * MIN });
	assert.equal(later.rules["idle-simulator"].candidates, 2);
	assert.deepEqual(goes(later, "idle-simulator"), [[1300, "end"]]);
});

test("unmatched: a process no rule matches is only named, largest first, and never ended", async () => {
	const big = proc(2000, 1, "/opt/tools/bin/mystery-daemon --port 9", { rssKb: 4 * 1024 * 1024 });
	const r = await pass([big, proc(2001, 1, "/opt/tools/bin/small", { rssKb: 1024 }), proc(2002, 1, "node --test test/x.test.mjs")]);
	for (const [name, { goes: g }] of Object.entries(r.rules)) {
		const hit = g.filter((p) => p.pid === 2000 || p.pid === 2001);
		if (name === "no-rule-process") assert.ok(hit.every((p) => p.act === "name"));
		else assert.deepEqual(hit, []);
	}
	assert.deepEqual(
		r.unmatched.map((u) => [u.pid, u.name, u.mb]),
		[
			[2000, "mystery-daemon", 4096],
			[2001, "small", 1],
		],
	);
});

test("tcpOf: a port it listens on and a live connection are told apart; no socket is none, a failed read is null", async () => {
	const lsof = (err, out) => (_bin, _args, _opts, done) => done(err, out);
	assert.deepEqual(await tcpOf(7, { execImpl: lsof(null, "p7\nf5\nn*:3000\nf9\nn127.0.0.1:3000->127.0.0.1:50100\n") }), { listening: 1, connected: 1 });
	assert.deepEqual(await tcpOf(7, { execImpl: lsof(Object.assign(new Error("exit 1"), { code: 1 }), "") }), { listening: 0, connected: 0 });
	assert.equal(await tcpOf(7, { execImpl: lsof(Object.assign(new Error("no lsof"), { code: "ENOENT" }), "") }), null);
});

test("no-rule-process: an unchanged process keeps its verdict between passes, and a changed one is judged again", async () => {
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	try {
		const list = Array.from({ length: 400 }, (_, i) => proc(1000 + i, i % 3 ? 1 : 1000, `/usr/libexec/daemon-${i % 9} --arg ${i}`));
		const verdicts = async (processes, view = registry.current()) => {
			const by = new Map();
			await processPass(view, { processes, ctx: { tempRoots: ["/tmp"] }, onSeen: (p, v, kind) => kind === "no-rule-process" && by.set(p.pid, v) });
			return by;
		};
		const first = await verdicts(list);
		const second = await verdicts(list);
		// Same verdicts as a pass that remembers nothing (a fresh view), and the same objects: nothing was judged again.
		const fresh = createRegistry({ taken: JUDGE_KINDS });
		await fresh.load();
		const plain = await verdicts(list, fresh.current());
		for (const [pid, v] of first) {
			assert.deepEqual(plain.get(pid), v, `pid ${pid}`);
			assert.equal(second.get(pid), v, `pid ${pid} judged again`);
		}
		// Its parent leaves the list: the process is judged again, and its verdict is the one a fresh pass gives.
		const orphaned = list.filter((p) => p.pid !== 1000);
		const third = await verdicts(orphaned);
		const child = list.find((p) => p.ppid === 1000).pid;
		assert.notEqual(third.get(child), first.get(child));
		assert.deepEqual(third.get(child), (await verdicts(orphaned, fresh.current())).get(child));
	} finally {
		useRules(null);
	}
});

test("running-jobs-stay: a launchd job from a package runner folder is kept by every rule; a real leftover with parent 1 still goes", async () => {
	const job = "node /Users/foo/.npm/_npx/9f9f/node_modules/.bin/files-server";
	const list = () => [proc(900, 1, job), proc(901, 900, "node /Users/foo/.npm/_npx/9f9f/node_modules/.bin/helper"), proc(902, 1, "npx -y @acme/other-server")];
	// launchd runs 900: it and its child are kept, the other leftover goes.
	const r = await pass(list(), { launchdJobs: async () => new Set([900]) });
	assert.deepEqual(goes(r, "unconnected-tool-server"), [[902, "end"]]);
	for (const rule of Object.values(r.rules)) assert.ok(!rule.goes.some((g) => g.pid === 900 || g.pid === 901), "no rule takes the job");
	// launchd cannot be asked: everything is kept.
	for (const ask of [async () => null, async () => { throw new Error("no launchctl"); }, undefined]) {
		const none = await pass(list(), { launchdJobs: ask });
		for (const rule of Object.values(none.rules)) assert.deepEqual(rule.goes, []);
	}
});
