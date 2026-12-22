/**
 * test/_lib/planted.mjs — the planted leftovers: for every registered rule, one finished item and one item to keep,
 * made real on this Mac (a real process, a real folder). `checkRule` plants the pair, runs the loop that rule belongs
 * to (the fast loop's process pass or the slow loop's walk), carries out the act the judge gave (the engine still
 * acts on nothing, so the harness does it, and only on what it planted), and reads back that the finished item is
 * gone and the one to keep stays. A rule with no pair here fails.
 *
 * A pair is `{ marks?, ctx?(root), look?(), plant(root) }`: `marks` go to the rule through `rules.json`, as the user
 * sets them; `plant` gives `{ finished, keep, also? }`, each `{ pid }` for a process rule or `{ path }` for a folder rule
 * (`also`: more processes the pair needs, ended at the end).
 */

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { claudeScratchName } from "../../src/owners/transcripts.mjs";
import { createQuiet } from "../../src/shapes.mjs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openCache } from "../../src/cache.mjs";
import { JUDGE_KINDS, useRules } from "../../src/judge.mjs";
import { probePath, startProbe } from "../../src/probe.mjs";
import { isAlive, readProcesses } from "../../src/proc.mjs";
import { liveCwds } from "../../src/worktree-liveness.mjs";
import { createRegistry, folderFinders, processPass, rulesFile } from "../../src/rules.mjs";
import { slowPass } from "../../src/slow.mjs";

/** A process shaped like `argv0`, with no parent: its shell ends at once, so the system takes it over. */
function orphan(argv0) {
	const out = execFileSync("/bin/bash", ["-c", 'exec -a "$1" sleep 600 </dev/null >/dev/null 2>&1 & echo $!', "_", argv0], { encoding: "utf8" });
	return { pid: Number(out.trim()) };
}

/** A process shaped like `argv0` whose parent (this test) runs. */
function owned(argv0) {
	const child = spawn("sleep", ["600"], { argv0, stdio: "ignore" });
	return { pid: child.pid };
}

// A node program that listens on a free local port and, with `client`, holds a live connection to itself.
const SERVER = (client) => `const n=require("net");const s=n.createServer(()=>{}).listen(0,"127.0.0.1",()=>{${client ? "s.c=n.connect(s.address().port,'127.0.0.1',()=>console.log('up'));" : "console.log('up');"}});`;

/** A real server shaped like `argv0` with no parent, once it listens (and, with `client`, holds a connection). */
function server(root, argv0, client) {
	const log = join(root, `server-${client ? "busy" : "idle"}.log`);
	const script = '(exec -a "$1" "$2" -e "$3" </dev/null >"$4" 2>&1 & echo $! >"$4.pid"); for i in $(seq 200); do grep -q up "$4" && break; sleep 0.05; done; cat "$4.pid"';
	const out = execFileSync("/bin/bash", ["-c", script, "_", argv0, process.execPath, SERVER(client), log], { encoding: "utf8" });
	return { pid: Number(out.trim()) };
}

/** A board's records file with one run of each state in `runs` (`{ id: state }`), and its worktrees folder. */
function board(root, runs) {
	const db = join(root, "board.db");
	const worktrees = join(root, "worktrees");
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE runs (id TEXT, state TEXT)");
	for (const [id, state] of Object.entries(runs)) {
		d.prepare("INSERT INTO runs VALUES (?, ?)").run(id, state);
		mkdirSync(join(worktrees, id), { recursive: true });
	}
	d.close();
	return { db, worktrees };
}

/** Writes the session file of a headless job `pid` working in `cwd`, as an agent writes it when a program starts it. */
function headlessSession(root, pid, cwd) {
	mkdirSync(join(root, "sessions"), { recursive: true });
	mkdirSync(join(root, "projects", claudeScratchName(cwd)), { recursive: true });
	writeFileSync(join(root, "sessions", `${pid}.json`), JSON.stringify({ pid, sessionId: `job-${pid}`, cwd, entrypoint: "sdk-cli" }));
}

const DEVICE_A = "0A0A0A0A-1111-2222-3333-444444444444";
const DEVICE_B = "0B0B0B0B-1111-2222-3333-444444444444";
const simulator = (root, device) => `launchd_sim ${join(root, "CoreSimulator/Devices", device)}/data/var/run/launchd_bootstrap.plist`;

export const PLANTED = {
	"gone-session-leftover": {
		marks: { graceMinutes: 0 },
		plant(root) {
			const shell = (n) => `/bin/zsh -c source ${join(root, ".claude/shell-snapshots")}/snapshot-zsh-${n}.sh && eval 'npm run watch'`;
			return { finished: orphan(shell(1)), keep: owned(shell(2)) };
		},
	},
	"unconnected-tool-server": {
		marks: { graceMinutes: 0 },
		plant: () => ({ finished: orphan("npx -y @planted/files-server"), keep: owned("npx -y @planted/files-server") }),
	},
	"orphan-test-run": {
		marks: { graceMinutes: 0 },
		plant: () => ({ finished: orphan("node --test planted-finished.test.mjs"), keep: owned("node --test planted-kept.test.mjs") }),
	},
	"idle-dev-server": {
		// Quiet since the engine started counts once its minutes pass: 0 here, so the quiet server goes at once.
		marks: { idleMinutes: 0 },
		plant: (root) => ({ finished: server(root, "node planted-web/server.js dev", false), keep: server(root, "node planted-api/server.js dev", true) }),
	},
	"quiet-headless-job": {
		marks: { quietMinutes: 0 },
		ctx: (root) => ({ sessionsDir: join(root, "sessions"), historyDir: join(root, "projects"), boards: [board(root, { "run-done": "done", "run-live": "running" })] }),
		plant(root) {
			const finished = orphan("agent-job -p planted");
			const keep = orphan("agent-job -p planted");
			headlessSession(root, finished.pid, join(root, "worktrees", "run-done"));
			headlessSession(root, keep.pid, join(root, "worktrees", "run-live"));
			return { finished, keep };
		},
	},
	"gone-job-app": {
		marks: { graceMinutes: 0 },
		ctx: (root) => ({ boards: [board(root, { "run-done": "done", "run-live": "running" })] }),
		plant(root) {
			const app = (run) => join(root, "worktrees", run, ".proof", "Proof.app", "Contents", "MacOS", "Proof");
			return { finished: orphan(`${app("run-done")} --serve`), keep: orphan(`${app("run-live")} --serve`) };
		},
	},
	"idle-simulator": {
		// Device A booted an hour ago under this engine and no session named it since; a session just used B.
		ctx(root) {
			const quietDevices = createQuiet();
			quietDevices.quiet(DEVICE_A, Date.now() - 60 * 60_000, false);
			quietDevices.quiet(DEVICE_B, Date.now() - 60 * 60_000, false);
			return { quietDevices };
		},
		plant(root) {
			const user = owned(`xcrun simctl install ${DEVICE_B} Planted.app`);
			return { finished: orphan(simulator(root, DEVICE_A)), keep: orphan(simulator(root, DEVICE_B)), also: [user] };
		},
	},
	"orphan-headless-browser": {
		marks: { graceMinutes: 0 },
		ctx: (root) => ({ tempRoots: [root] }),
		plant(root) {
			const browser = (profile) => `${join(root, "Chromium.app/Contents/MacOS/chrome-headless-shell")} --headless=new --user-data-dir=${join(root, profile)}`;
			return { finished: orphan(browser("finished-profile")), keep: owned(browser("kept-profile")) };
		},
	},
};

/** The names of `rules` with no planted pair in `pairs`. */
export const unplanted = (rules, pairs = PLANTED) => rules.map((r) => r.name).filter((n) => !Object.hasOwn(pairs, n));

/** One process list, from the probe the fast loop reads when it is built, else from `ps`. */
async function processList() {
	const bin = probePath();
	if (!bin) return readProcesses();
	const probe = startProbe(bin);
	try {
		return await probe.processes();
	} finally {
		probe.stop();
	}
}

const exists = (item) => (item.pid != null ? isAlive(item.pid) : existsSync(item.path));
const same = (a, b) => (a.pid != null ? a.pid === b.pid : a.path === b.path);

/** Carries out `act` on a planted item, and waits until it is gone. */
async function carryOut(act, item) {
	if (act === "end") process.kill(item.pid, "SIGTERM");
	else if (act === "remove") rmSync(item.path, { recursive: true, force: true });
	else throw new Error(`the harness cannot carry out act ${act} yet: add it to test/_lib/planted.mjs`);
	for (let i = 0; i < 100 && exists(item); i++) await new Promise((r) => setTimeout(r, 50));
}

/** Ends what a pair left running, whatever the check found. */
function clear(items) {
	for (const item of items) if (item?.pid != null && isAlive(item.pid)) process.kill(item.pid, "SIGKILL");
}

/**
 * Plants `rule`'s pair, runs its loop over the rules in `dir`, carries out what the judge gave, and gives
 * `{ act, finishedGone, keepStays }`. Throws when the rule has no pair.
 */
export async function checkRule(rule, { dir, pairs = PLANTED } = {}) {
	if (!Object.hasOwn(pairs, rule.name)) throw new Error(`rule ${rule.name} has no planted pair: add one finished item and one to keep to test/_lib/planted.mjs`);
	const pair = pairs[rule.name];
	const root = mkdtempSync(join(tmpdir(), `planted-${rule.name}-`));
	const settings = join(root, "settings");
	mkdirSync(settings);
	writeFileSync(rulesFile(settings), JSON.stringify({ [rule.name]: { on: true, marks: pair.marks ?? {} } }));
	const registry = createRegistry({ dir, settings: rulesFile(settings), taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	const { finished, keep, also = [] } = pair.plant(root);
	try {
		const ctx = pair.ctx?.(root) ?? {};
		let goes;
		if (rule.subject === "process") {
			goes = (await processPass(registry.current(), { processes: await processList(), ctx }))[rule.name]?.goes ?? [];
		} else {
			// What the judge reads, from this Mac: the live working folders and the process list (slowPass reads the open files).
			const seen = { cwds: await liveCwds(), openPaths: [], procs: await processList() };
			const finders = folderFinders(registry.current(), { ctx, look: pair.look ?? (() => seen) });
			goes = (await slowPass({ finders, cache: openCache(settings) })).goes.filter((g) => g.rule === rule.name);
		}
		const go = goes.find((g) => same(g, finished));
		if (go) await carryOut(go.act ?? rule.act, finished);
		return { act: go?.act ?? rule.act, finishedGone: !exists(finished), keepStays: exists(keep) && !goes.some((g) => same(g, keep)) };
	} finally {
		useRules(null);
		clear([finished, keep, ...also]);
	}
}
