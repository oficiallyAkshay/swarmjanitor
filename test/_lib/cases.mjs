/**
 * test/_lib/cases.mjs — runs the recorded cases of test/cases/*.json on the Node engine. A case is plain data a Rust
 * engine can read too: the rule, its marks, the world (processes, owners, heat, open files) and, for each item the rule
 * finds, the verdict it must give: `go` with the act, or `keep` with the reason (`left`: the ones it never finds). Names, paths and commands are made up.
 *
 *   { id, rule, marks?, now?, heat?: { cpuHot, memHot }, foreground?: [pid], processes: [{ pid, ppid, command,
 *     ageMinutes?, state?, other? }], expect: [{ pid, verdict: "go", act } | { pid, verdict: "keep", reason }], left: [pid] }
 *
 * More of the world a rule reads, each optional: `owners` ({ pid: { pid, session } }, the session that started the process),
 * `launchd` ([pid], processes a launchd job runs), `openFiles` ({ pid: [{ type, dev, name }] }), `memSpell` (true while memory has stayed hot), `tcp` ({ pid: { listening,
 * connected } }) and `quietMinutes` (how long the idle rules saw nothing happen: the quiet tracker they read says so).
 *
 * `boards` ([{ worktrees, runs: [{ id, state }] }]) are board records, written to a scratch file the rule reads; `headless`
 * ([{ pid, sessionId, cwd, wroteMinutesAgo? }]) are headless agent sessions and the minutes since each last wrote output.
 *
 * `criticalSeconds` (how long memory has stayed critical), `totalMb` (the Mac's memory), `cwd` ({ pid: "clean" | "dirty" | "unknown" }, the folder a command runs in; default clean) and, for a process, `mb` (its memory, default 10).
 *
 * `ageMinutes` is how long ago the process started (default 120); `state` its ps state letters (default "S"); `other`
 * true makes it another user's. `left` lists the processes the rule does not find, which it leaves alone.
 */

import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { JUDGE_KINDS, useRules } from "../../src/judge.mjs";
import { createRegistry, processPass } from "../../src/rules.mjs";
import { judgeFolderCase } from "./folder-cases.mjs";

const DIR = new URL("../cases/", import.meta.url);
const MIN = 60_000;

/** Every recorded case, from every file in test/cases/. */
export const loadCases = () => readdirSync(DIR).filter((f) => f.endsWith(".json")).sort().flatMap((f) => JSON.parse(readFileSync(new URL(f, DIR), "utf8")));

/**
 * What the Node engine says of `c`: `{ expect, left }`. `expect`: each item `c.rule` found, `{ pid, verdict, act?, reason? }`,
 * by pid. `left`: the pids of the other processes in the list, which the rule did not find and so leaves alone.
 */
export async function judgeCase(c) {
	if (c.tree) return judgeFolderCase(c, await registryOf());
	const now = c.now ?? Date.now();
	const uid = process.getuid();
	const processes = c.processes.map((p) => {
		const at = now - (p.ageMinutes ?? 120) * MIN;
		return { pid: p.pid, ppid: p.ppid, uid: p.other ? uid + 1 : uid, started: at, startKey: String(at + p.pid), rssKb: (p.mb ?? 10) * 1024, cpuMs: p.cpuMs ?? 0, command: p.command, stat: p.state ?? "S" };
	});
	const scratch = mkdtempSync(join(tmpdir(), "case-"));
	const world = { boards: (c.boards ?? []).map((b, i) => writeBoard(scratch, i, b)) };
	if (c.headless) Object.assign(world, writeHeadless(scratch, c.headless, now));
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	const seen = [];
	try {
		const key = (o) => new Map(Object.entries(o ?? {}).map(([k, v]) => [Number(k), v]));
		// The quiet tracker the idle rules read, told how long nothing happened; a value that moved still starts the clock again.
		const quiet = { sweep() {}, quiet: (_, at, value, moved = () => false) => (moved(value, value) ? 0 : (c.quietMinutes ?? 0) * MIN) };
		const ctx = { tempRoots: ["/tmp"], scratchRoot: "/var/scratch/claude-501", ...c.heat, foreground: async () => new Set(c.foreground ?? []), cwdOf: async () => new Map(), alive: () => true, now, owners: async () => key(c.owners), launchdPids: async () => new Set(c.launchd ?? []), openFiles: async () => key(c.openFiles), quietServers: quiet, quietDevices: quiet, ...world };
		// Memory that stayed critical (`criticalSeconds`), the Mac's memory (`totalMb`) and the folder each command runs in (`cwd`).
		const memory = { criticalSince: c.criticalSeconds == null ? null : now - c.criticalSeconds * 1000, totalMb: c.totalMb };
		const cwds = new Map(Object.entries(c.cwd ?? {}).map(([pid, state]) => [Number(pid), commandFolder(scratch, pid, state)]));
		Object.assign(ctx, memory);
		const view = registry.current();
		const user = c.marks ? { ...view.rules.get(c.rule), marks: { ...view.rules.get(c.rule).marks, ...c.marks } } : null;
		if (user) view.rules.set(c.rule, user);
		await processPass(view, { processes, ctx, look: { ...memory, commandCwd: async (pid) => (cwds.has(pid) ? cwds.get(pid) : commandFolder(scratch, pid, "clean")), memSpell: c.memSpell === true, launchdJobs: async () => new Set(c.launchd ?? []), tcpOf: async (pid) => c.tcp?.[pid] ?? null }, onSeen: (p, v, kind) => kind === c.rule && seen.push({ pid: p.pid, ...(v.keep === undefined ? { verdict: "go", act: v.act } : { verdict: "keep", reason: v.keep }) }) });
	} finally {
		useRules(null);
		rmSync(scratch, { recursive: true, force: true });
	}
	const found = new Set(seen.map((s) => s.pid));
	return { expect: seen.sort((a, b) => a.pid - b.pid), left: processes.map((p) => p.pid).filter((pid) => !found.has(pid)) };
}

/** The folder a case's command runs in: `clean` is a plain folder, `dirty` a git checkout with an untracked file, `unknown` none. */
function commandFolder(scratch, pid, state) {
	if (state === "unknown") return null;
	const dir = join(scratch, `cwd-${pid}-${state}`);
	mkdirSync(dir, { recursive: true });
	if (state === "dirty") {
		execFileSync("git", ["init", "-q"], { cwd: dir });
		writeFileSync(join(dir, "notes.txt"), "not saved");
	}
	return dir;
}

async function registryOf() {
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	return registry;
}

/** A board's records file (its `runs` table) in `dir`, and the board as the setting names it. */
function writeBoard(dir, i, { worktrees, runs }) {
	const { DatabaseSync } = process.getBuiltinModule("node:sqlite");
	const db = join(dir, `board-${i}.db`);
	const d = new DatabaseSync(db);
	d.exec("CREATE TABLE runs (id TEXT, state TEXT)");
	const add = d.prepare("INSERT INTO runs (id, state) VALUES (?, ?)");
	for (const r of runs) add.run(r.id, r.state);
	d.close();
	return { db, worktrees };
}

/** The session files of headless agent jobs and their transcripts, under `dir`. */
function writeHeadless(dir, jobs, now) {
	const sessionsDir = join(dir, "sessions");
	const historyDir = join(dir, "history");
	mkdirSync(sessionsDir);
	mkdirSync(historyDir);
	for (const j of jobs) {
		writeFileSync(join(sessionsDir, `${j.pid}.json`), JSON.stringify({ pid: j.pid, sessionId: j.sessionId, entrypoint: "sdk-cli", cwd: j.cwd }));
		if (j.wroteMinutesAgo === undefined) continue;
		const folder = join(historyDir, j.cwd.replace(/[^a-zA-Z0-9]/g, "-"));
		mkdirSync(folder, { recursive: true });
		const file = join(folder, `${j.sessionId}.jsonl`);
		writeFileSync(file, "{}\n");
		const at = new Date(now - j.wroteMinutesAgo * MIN);
		utimesSync(file, at, at);
	}
	return { sessionsDir, historyDir };
}
