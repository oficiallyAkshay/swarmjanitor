/**
 * src/heavy-trial.mjs — the 10-minute self-test of the runaway-agent-command rule (src/rules/runaway-agent-command.mjs).
 * A real memory jam is rare, so this plants one that uses no memory: an idle stand-in for an agent session with two
 * harmless commands under it. The first, the stand-in for a runaway, meets every condition of the rule. The second meets
 * every condition but one, a different one each trial (`VARIANTS`), so the rule must keep it.
 *
 * The readings are made up: memory critical for the rule's `criticalSeconds`, the Mac's memory 1000 MB, and 500 MB held by
 * the runaway (the second holds as much, except in the trial that makes its share the missing condition). The real rule
 * runs on a process list that holds only the planted processes, so no other process can be a candidate; the rule's own
 * finding and judging decide, and `endProcess` (src/act.mjs), the code an end act runs, ends what the rule gives.
 * One line goes to the log, `{ heavyTrial: { ended, keptAlive, sec, missing } }`, and both commands and the folders are removed.
 *
 *   ended      the first command is gone
 *   keptAlive  the second command is still running
 *   sec        seconds from the made-up critical reading to the end of the first command (null when it did not end)
 *   missing    the condition the second command lacked
 */

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { endProcess } from "./act.mjs";
import { isAlive, pidMap, readProcesses as readProcessesNow } from "./proc.mjs";
import { processPass } from "./rules.mjs";
import { isAgent } from "./virama.mjs";

export const HEAVY_EVERY_MS = 10 * 60_000;
const RULE = "runaway-agent-command";
const TOTAL_MB = 1000;
const COMMAND = "setInterval(() => {}, 1e9)";
// The stand-in for an agent session: a shell named codex, which the process rules take for a session.
const SESSION = (second) => `/bin/sh -c '"$0" -e "$1" & echo $! > "$HEAVY_ROOT/first.pid"; wait' "$1" "$2" & ${second} wait`;
const SECOND_SHELL = `/bin/sh -c 'cd "$HEAVY_SECOND_DIR"; "$0" -e "$1" & echo $! > "$HEAVY_ROOT/second.pid"; wait' "$1" "$2" &`;
const SECOND_DIRECT = `"$1" -e "$2" & echo $! > "$HEAVY_ROOT/second.pid";`;

/** The conditions the second command can lack, in the order the trials take them. */
export const VARIANTS = [
	{ name: "share", missing: "it holds 10 percent of the memory, not over 40", mb: 100, shell: true },
	{ name: "unsaved", missing: "the folder it runs in holds unsaved work", mb: 500, shell: true, unsaved: true },
	{ name: "shell", missing: "no agent's shell started it", mb: 500, shell: false },
];

const waitFor = async (check, ms = 4000) => {
	for (const end = Date.now() + ms; Date.now() < end; await new Promise((r) => setTimeout(r, 20))) {
		const v = check();
		if (v) return v;
	}
	return null;
};
const pidIn = (file) => () => (existsSync(file) ? Number(readFileSync(file, "utf8")) || null : null);

/**
 * One trial. `view()` gives the rules' registry view (src/rules.mjs) the engine runs; `variant` is one of `VARIANTS`.
 * Gives the trial's log object, and always removes what it planted.
 */
export async function runHeavyTrial({ view, variant, readProcesses = readProcessesNow, kill = process.kill, now = Date.now }) {
	const root = mkdtempSync(join(tmpdir(), "heavy-trial-"));
	let session = null;
	try {
		const plain = join(root, "plain");
		mkdirSync(plain);
		const second = variant.unsaved ? join(root, "unsaved") : plain;
		if (variant.unsaved) {
			mkdirSync(second);
			execFileSync("git", ["init", "-q"], { cwd: second, stdio: "ignore", timeout: 30_000 });
			writeFileSync(join(second, "notes.txt"), "not saved");
		}
		// The session leaves this process's tree, so it is no part of the engine's own.
		const script = SESSION(variant.shell ? SECOND_SHELL : SECOND_DIRECT);
		session = spawn("/bin/bash", ["-c", '(exec -a codex /bin/sh -c "$0" _ "$@") &', script, process.execPath, COMMAND], { cwd: plain, env: { ...process.env, HEAVY_ROOT: root, HEAVY_SECOND_DIR: second }, stdio: "ignore", detached: true });
		session.unref();
		const [first, other] = [await waitFor(pidIn(join(root, "first.pid"))), await waitFor(pidIn(join(root, "second.pid")))];
		if (!first || !other) return { error: "the planted commands did not start" };

		// A list of only the planted processes: the two commands, their shells and the session above them.
		const all = await readProcesses();
		const byPid = pidMap(all);
		const planted = new Map();
		for (const pid of [first, other]) {
			for (let p = byPid.get(pid), depth = 0; p && depth < 4; p = byPid.get(p.ppid), depth++) {
				planted.set(p.pid, p);
				if (isAgent(p)) break;
			}
		}
		if (![...planted.values()].some(isAgent) || !planted.has(first) || !planted.has(other)) return { error: "the planted session could not be read" };
		const procs = [...planted.values()].map((p) => ({ ...p, memMb: p.pid === first ? 500 : p.pid === other ? variant.mb : 1 }));
		const entry = view()?.rules?.get(RULE);
		const marks = entry?.marks ?? {};

		const t0 = now();
		const look = { memSpell: true, criticalSince: t0 - (marks.criticalSeconds ?? 20) * 1000, totalMb: TOTAL_MB, launchdJobs: async () => new Set(), commandCwd: async (pid) => (pid === other ? second : pid === first ? plain : null) };
		const only = { ...view(), rules: new Map(entry ? [[RULE, entry]] : []) };
		const out = (await processPass(only, { processes: procs, ctx: look, look }))[RULE];
		const goes = (out?.goes ?? []).filter((g) => g.act === "end" && (g.pid === first || g.pid === other));
		let endedAt = null;
		for (const g of goes) {
			const r = await endProcess(g, { processes: readProcesses });
			if (r.ended && g.pid === first) endedAt = now();
		}
		const ended = !isAlive(first);
		return { ended, keptAlive: isAlive(other), sec: ended ? Math.round(((endedAt ?? now()) - t0) / 1000) : null, missing: variant.missing };
	} catch (e) {
		return { error: String(e?.message ?? e) };
	} finally {
		try {
			if (session) kill(-session.pid, "SIGKILL");
		} catch {}
		rmSync(root, { recursive: true, force: true });
	}
}

/**
 * The trial's clock. `tick()` gives true when 10 minutes have passed since the last (`lastAt`, kept by the engine across
 * restarts) and none runs; `run()` then runs the next variant and logs its line; `stop()` removes what is planted.
 */
export function createHeavyTrial({ log = () => {}, view, now = Date.now, everyMs = HEAVY_EVERY_MS, lastAt = -Infinity, readProcesses = readProcessesNow, variants = VARIANTS } = {}) {
	let last = lastAt;
	let running = false;
	let turn = 0;
	let stopped = false;
	return {
		tick() {
			if (running || stopped || now() - last < everyMs) return false;
			last = now();
			return true;
		},
		async run() {
			if (running) return null;
			running = true;
			try {
				const line = await runHeavyTrial({ view, variant: variants[turn++ % variants.length], readProcesses, now });
				if (!stopped) log({ heavyTrial: line });
				return line;
			} finally {
				running = false;
			}
		},
		stop() {
			stopped = true;
		},
	};
}
