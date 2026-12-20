/**
 * src/daemon.mjs — the one background process (`swarmjanitor run`), which launchd keeps alive
 * (io.github.swarmjanitor.engine). It holds the lock, starts the kernel reader once, and runs the engine's watch
 * every second. A second start finds the lock held by a live process and exits; a lock left by a dead one is taken.
 * The holder reads the lock on each tick and stops if it no longer names it, so two starts at once leave one.
 *
 * A session's end hook runs `swarmjanitor session-end --pid <its pid>`, which leaves a notice; the watch starts the
 * slow loop once that process has exited.
 */

import { mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { openCache } from "./cache.mjs";
import { MARKS, cpuSampler, createEngine } from "./engine.mjs";
import { platform } from "./platform/index.mjs";
import { probePath, startProbe } from "./probe.mjs";
import { isAlive } from "./proc.mjs";
import { slowPass } from "./slow.mjs";

const NOTICE_MAX_AGE_MS = 24 * 60 * 60 * 1000;
const lockFile = (dir) => join(dir, "engine.pid");
const noticeDir = (dir) => join(dir, "ended");

const readPid = (file) => {
	try {
		return Number.parseInt(readFileSync(file, "utf8"), 10);
	} catch {
		return null;
	}
};

/** Takes the engine's lock for `pid`: true when taken, false when a live process holds it. */
export function takeLock(dir, pid = process.pid, alive = isAlive) {
	mkdirSync(dir, { recursive: true });
	const file = lockFile(dir);
	for (let i = 0; i < 2; i++) {
		try {
			writeFileSync(file, String(pid), { flag: "wx", mode: 0o600 });
			return true;
		} catch (e) {
			if (e.code !== "EEXIST") throw e;
		}
		const holder = readPid(file);
		if (holder === pid) return true;
		if (holder && alive(holder)) return false;
		rmSync(file, { force: true });
	}
	return false;
}

/** True while the lock still names `pid`. */
export const holdsLock = (dir, pid = process.pid) => readPid(lockFile(dir)) === pid;

/** Leaves the notice that the session process `pid` is ending. */
export function noteSessionEnd(dir, pid) {
	mkdirSync(noticeDir(dir), { recursive: true });
	writeFileSync(join(noticeDir(dir), String(pid)), "");
}

/** The noticed sessions whose process has exited (their notices go), and notices over a day old dropped. */
export function endedSessions(dir, { alive = isAlive, now = Date.now() } = {}) {
	let names;
	try {
		names = readdirSync(noticeDir(dir));
	} catch {
		return [];
	}
	const ended = [];
	for (const name of names) {
		const file = join(noticeDir(dir), name);
		const pid = Number(name);
		let old = true;
		try {
			old = now - statSync(file).mtimeMs > NOTICE_MAX_AGE_MS;
		} catch {}
		if (Number.isInteger(pid) && pid > 0 && !alive(pid)) ended.push(pid);
		else if (!old) continue;
		rmSync(file, { force: true });
	}
	return ended;
}

/**
 * Runs the engine until a stop signal. Gives the exit code: 0 when another engine already runs (the second start
 * exits) or on a stop, 1 when the lock was lost.
 */
export async function runDaemon({ dir = platform.settingsDir(), finders = [], log = (o) => process.stdout.write(`${JSON.stringify({ at: new Date().toISOString(), ...o })}\n`) } = {}) {
	if (!takeLock(dir)) {
		log({ exit: "already running", pid: readPid(lockFile(dir)) });
		return 0;
	}
	const bin = probePath();
	let probe = null;
	let done;
	const finished = new Promise((r) => {
		done = r;
	});
	if (bin) probe = startProbe(bin, { onExit: () => stop(1, "probe ended") });
	else log({ warn: "no swarmjanitor-probe: memory pressure and the process list are unknown" });

	const cpu = cpuSampler();
	const cache = openCache(dir);
	const engine = createEngine({
		sample: () => ({ pressure: probe?.pressure() ?? null, cpuPct: cpu(), freePct: platform.diskSpace().freePct }),
		processes: () => probe?.processes() ?? Promise.resolve(null),
		endedSessions: () => endedSessions(dir),
		onFast: async ({ processes }) => {
			log({ loop: "fast", processes: processes?.length ?? null });
		},
		onSlow: async () => {
			const { goes, ...counts } = await slowPass({ finders, cache });
			cache.save();
			log({ loop: "slow", ...counts, goes: goes.length });
		},
		log,
	});
	log({ start: process.pid, probe: probe?.pid ?? null });
	const timer = setInterval(() => {
		if (!holdsLock(dir)) return stop(1, "lock lost");
		engine.tick();
	}, MARKS.tickMs);

	let code = 0;
	let stopped = false;
	function stop(c, why) {
		if (stopped) return;
		stopped = true;
		code = c;
		log({ stop: why });
		clearInterval(timer);
		probe?.stop();
		done();
	}
	const onSignal = () => stop(0, "signal");
	process.once("SIGTERM", onSignal);
	process.once("SIGINT", onSignal);
	await finished;
	process.off("SIGTERM", onSignal);
	process.off("SIGINT", onSignal);
	await engine.settled();
	if (holdsLock(dir)) rmSync(lockFile(dir), { force: true });
	return code;
}
