/** test/_lib/plant.mjs — the real things a planted pair (test/_lib/planted/) is made of. */

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { claudeScratchName } from "../../src/owners/transcripts.mjs";

/** A process shaped like `argv0`, with no parent: its shell ends at once, so the system takes it over. */
export function orphan(argv0, args = ["600"]) {
	const out = execFileSync("/bin/bash", ["-c", 'exec -a "$1" sleep "$2" </dev/null >/dev/null 2>&1 & echo $!', "_", argv0, ...args], { encoding: "utf8" });
	return { pid: Number(out.trim()) };
}

/** A process shaped like `argv0` whose parent (this test) runs. */
export function owned(argv0, { env } = {}) {
	const child = spawn("sleep", ["600"], { argv0, stdio: "ignore", env: env ?? process.env });
	return { pid: child.pid };
}

/** A process named `argv0` in a session of its own (no terminal's foreground holds it), whose parent (this test) runs. */
export function alone(argv0) {
	const child = spawn("sleep", ["600"], { argv0, stdio: "ignore", detached: true });
	child.unref();
	return { pid: child.pid };
}

/** Sends `signal` to `pid` and waits until ps shows it stopped (`true`) or running (`false`). */
export async function signalAndWait(pid, signal, stopped) {
	process.kill(pid, signal);
	for (let i = 0; i < 100; i++) {
		const stat = execFileSync("/bin/ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).trim();
		if (stat.startsWith("T") === stopped) return;
		await new Promise((r) => setTimeout(r, 20));
	}
	throw new Error(`process ${pid} did not ${stopped ? "stop" : "run"}`);
}

// A node program that listens on a free local port and, with `client`, holds a live connection to itself.
const SERVER = (client) => `const n=require("net");const s=n.createServer(()=>{}).listen(0,"127.0.0.1",()=>{${client ? "s.c=n.connect(s.address().port,'127.0.0.1',()=>console.log('up'));" : "console.log('up');"}});`;

/** A real server shaped like `argv0` with no parent, once it listens (and, with `client`, holds a connection). */
export function server(root, argv0, client) {
	const log = join(root, `server-${client ? "busy" : "idle"}.log`);
	const script = '(exec -a "$1" "$2" -e "$3" </dev/null >"$4" 2>&1 & echo $! >"$4.pid"); for i in $(seq 200); do grep -q up "$4" && break; sleep 0.05; done; cat "$4.pid"';
	const out = execFileSync("/bin/bash", ["-c", script, "_", argv0, process.execPath, SERVER(client), log], { encoding: "utf8" });
	return { pid: Number(out.trim()) };
}

/** A board's records file with one run of each state in `runs` (`{ id: state }`), and its worktrees folder. */
export function board(root, runs) {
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

/** A board with a `work` folder of one folder per ticket: `tickets` is `{ id: stage }`. */
export function workBoard(root, tickets) {
	const { db, worktrees } = board(root, {});
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE tickets (id TEXT, stage TEXT)");
	for (const [id, stage] of Object.entries(tickets)) d.prepare("INSERT INTO tickets VALUES (?, ?)").run(id, stage);
	d.close();
	const work = join(root, "work");
	mkdirSync(work, { recursive: true });
	return { db, worktrees, work };
}

/** Writes the session file of a headless job `pid` working in `cwd`, as an agent writes it when a program starts it. */
export function headlessSession(root, pid, cwd) {
	mkdirSync(join(root, "sessions"), { recursive: true });
	mkdirSync(join(root, "projects", claudeScratchName(cwd)), { recursive: true });
	writeFileSync(join(root, "sessions", `${pid}.json`), JSON.stringify({ pid, sessionId: `job-${pid}`, cwd, entrypoint: "sdk-cli" }));
}

// A node program that holds `mb` MB of written memory and says "up" once it does.
const HOLDER = (mb) => `const b=Buffer.alloc(${mb}*1048576,1);setInterval(()=>{b[0]^=1},60000);console.log("up");`;

/**
 * A real process shaped like `argv0` that holds `mb` MB of memory, once it holds it: with no parent (`orphan`), or
 * started by this test (`owned`). Its command is `argv0` then the holder's own file, under `root`.
 */
export async function holder(root, argv0, { mb = 64, parent = "orphan" } = {}) {
	const tag = `holder-${Math.random().toString(36).slice(2, 8)}`;
	const file = join(root, `${tag}.cjs`);
	const log = join(root, `${tag}.log`);
	writeFileSync(file, HOLDER(mb));
	if (parent === "orphan") {
		const script = '(exec -a "$1" "$2" "$3" </dev/null >"$4" 2>&1 & echo $! >"$4.pid"); for i in $(seq 200); do grep -q up "$4" && break; sleep 0.05; done; cat "$4.pid"';
		return { pid: Number(execFileSync("/bin/bash", ["-c", script, "_", argv0, process.execPath, file, log], { encoding: "utf8" }).trim()) };
	}
	const child = spawn(process.execPath, [file], { argv0, stdio: ["ignore", "pipe", "ignore"] });
	await new Promise((ok, fail) => {
		child.stdout.on("data", (d) => /up/.test(String(d)) && ok());
		child.once("exit", () => fail(new Error(`holder ${argv0} ended before it held its memory`)));
	});
	child.stdout.destroy();
	return { pid: child.pid };
}
