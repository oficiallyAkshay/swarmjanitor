/**
 * src/engine.mjs — one engine, two loops. A watch reads memory pressure, CPU and free disk every second by system
 * calls, and decides what starts a loop and why:
 *
 *   fast loop (memory and CPU): one process list when memory pressure reaches warn or critical, when CPU stays
 *   over 80 percent for 1 minute, and every 30 seconds.
 *   slow loop (disk): a folder walk as soon as free space falls under the 20 percent low mark, every 15 minutes,
 *   and when a session ends (after its process exits), at most once in 10 minutes: a session that ends sooner after a
 *   walk began waits for those 10 minutes, so a swarm whose sessions end every minute is not walked every minute.
 *   High CPU never starts it.
 *
 * The fast loop's verdict is hot while memory pressure is at warn or critical or CPU has stayed hot for 1 minute, else
 * cool; `onVerdict` gets it at the first tick, at each change and every 10 seconds, so a reader can tell a live verdict
 * from a stale one by its age.
 *
 * Each loop runs one at a time; a reason that arrives while the slow loop runs starts it once more when it ends, under
 * the first such reason, or under canary when a canary asked for it. A session end joins the walk that runs.
 * What a loop does with what it reads is the rules' and the judge's (onFast, onSlow). Each run ends in one log line: the
 * loop, its reason, what onFast or onSlow gave back, and its time in ms; a failed run's line has the error and its
 * class (metrics.mjs). A verdict change is logged with the reading that caused it.
 */

import { cpus } from "node:os";
import { errorClass } from "./metrics.mjs";

export const MARKS = {
	tickMs: 1000,
	cpuHotPct: 80,
	cpuHotMs: 60_000,
	diskLowPct: 20,
	procsEveryMs: 30_000,
	verdictEveryMs: 10_000,
	slowEveryMs: 15 * 60_000,
	sessionWalkGapMs: 10 * 60_000,
	selfEveryMs: 60_000,
	codeEveryMs: 60_000,
	selfMaxMb: 150,
	selfGcGrowMb: 20,
	selfHourMs: 60 * 60_000,
	selfMaxPct: 1,
	stopWaitMs: 10_000,
	// How often a walk saves the cache as it goes; a whole walk and a stop save it too (daemon.mjs).
	saveEveryMs: 60_000,
	// How often a walk held for hot memory looks again whether memory is cool (daemon.mjs).
	holdEveryMs: 1000,
};

const MB = 1048576;

/**
 * The node options the engine runs with (`swarmjanitor run` starts itself again in place with them). A 1 MB young
 * generation keeps the memory a walk of 70,000 folders churns through from piling up: its peak falls by about 35 MB.
 * The heap may grow to 20 percent over what is in use before it is collected: by default it grows to a few times that,
 * and macOS still counts the pages a collection frees as resident. A walk of 47,000 candidates then peaks at 100 MB
 * of resident memory in place of 137 to 155. Optimizing for size makes the old generation collect sooner still: on a
 * dev Mac with 92,000 candidates a walk peaked at 160 to 180 MB without it and at 130 to 140 MB with it, for about
 * 0.5 s more CPU a walk. `--expose-gc` lets the engine's watch also collect the garbage a walk leaves once the heap
 * has grown 20 MB past its last collection (selfWatch).
 */
export const ENGINE_NODE_FLAGS = ["--max-semi-space-size=1", "--heap-growing-percent=20", "--optimize-for-size", "--expose-gc"];

/**
 * The hour line: Swarm Janitor's own CPU over the window since the last call, as a percent of one core. `read()`
 * gives its CPU time so far in milliseconds (null when unknown). The first call only sets the start.
 */
export function selfMeter(read, { now = Date.now, maxPct = MARKS.selfMaxPct } = {}) {
	let last = null;
	return async () => {
		const cpuMs = await read();
		const at = now();
		if (cpuMs == null) return null;
		const before = last;
		last = { cpuMs, at };
		if (!before || at <= before.at) return null;
		const pct = Math.round(((cpuMs - before.cpuMs) / (at - before.at)) * 100 * 1000) / 1000;
		return { cpuMs, windowMs: at - before.at, pct, over: pct > maxPct };
	};
}

/**
 * The disk hour line: free disk now, its lowest over the window, and the seconds it spent under the low mark.
 * `tick(freePct)` takes the watch's reading once a second (null when unknown); `line()` gives the window and starts
 * the next one, or null when the window had no reading.
 */
export function diskMeter({ now = Date.now, marks = MARKS } = {}) {
	let min = null;
	let last = null;
	let lowMs = 0;
	let lastAt = null;
	return {
		tick(freePct) {
			const t = now();
			if (lastAt != null && last != null && last < marks.diskLowPct) lowMs += t - lastAt;
			lastAt = t;
			last = freePct ?? null;
			if (last != null) min = min == null ? last : Math.min(min, last);
		},
		line() {
			if (min == null) return null;
			const out = { freePct: last, minPct: min, lowSec: Math.round(lowMs / 1000), lowMarkPct: marks.diskLowPct };
			min = last;
			lowMs = 0;
			return out;
		},
	};
}

/**
 * The engine's own reading since the last call: resident memory and heap in MB, and its CPU in percent of one core
 * (`process.memoryUsage()`, `process.cpuUsage()`), no program.
 */
export function selfSampler({ memoryUsage = process.memoryUsage, cpuUsage = process.cpuUsage, now = Date.now } = {}) {
	let lastCpu = cpuUsage();
	let lastAt = now();
	return () => {
		const { rss, heapUsed } = memoryUsage();
		const cpu = cpuUsage();
		const t = now();
		const usedUs = cpu.user - lastCpu.user + cpu.system - lastCpu.system;
		const pct = t > lastAt ? Math.round((usedUs / 1000 / (t - lastAt)) * 1000) / 10 : null;
		lastCpu = cpu;
		lastAt = t;
		return { rssMb: Math.round(rss / MB), heapMb: Math.round((heapUsed / MB) * 10) / 10, cpuPct: pct };
	};
}

/**
 * The engine's watch on itself, ticked once a second: reads its resident memory (`rssMb()`, one system call) each
 * tick, logs one self line a minute (`line()` plus the peak since the last hourly check, so a short slow-loop walk
 * shows), with the commit the engine runs when `commit` is given, and calls `onOver` once when memory goes over
 * `selfMaxMb`. `held` keeps the peak across a restart (`load()` gives `{ peakMb, since }` or null, `save()` takes it
 * at each new peak): a restart cannot hide a peak. `hour()` starts the next window, at the hour line.
 * Each tick it also reads the heap (`heapMb()`): once it is `selfGcGrowMb` over what the last collection left,
 * `collect()` (node's gc, with `--expose-gc`) runs, so the garbage of a walk never lifts the resident memory.
 */
export function selfWatch({ rssMb = () => process.memoryUsage.rss() / MB, line = selfSampler(), now = Date.now, marks = MARKS, log = () => {}, onOver = () => {}, commit, held = null, heapMb = () => process.memoryUsage().heapUsed / MB, collect = globalThis.gc }) {
	let lastAt = -Infinity;
	let since = now();
	let peak = 0;
	try {
		const kept = held?.load();
		if (Number.isFinite(kept?.peakMb) && Number.isFinite(kept?.since) && since - kept.since < marks.selfHourMs) ({ peakMb: peak, since } = kept);
	} catch {}
	let over = false;
	let live = collect ? heapMb() : 0;
	const save = () => {
		try {
			held?.save({ peakMb: peak, since });
		} catch {}
	};
	return {
		tick() {
			if (collect && heapMb() > live + (marks.selfGcGrowMb ?? MARKS.selfGcGrowMb)) {
				collect();
				live = heapMb();
			}
			const mb = Math.round(rssMb());
			if (mb > peak) {
				peak = mb;
				save();
			}
			if (mb > marks.selfMaxMb && !over) {
				over = true;
				onOver(mb);
			}
			const t = now();
			if (t - lastAt < marks.selfEveryMs) return;
			lastAt = t;
			log({ self: { ...line(), peakMb: peak, ...(commit !== undefined && { commit }) } });
		},
		hour() {
			since = now();
			peak = Math.round(rssMb());
			save();
		},
	};
}

/** CPU use of the whole Mac, in percent, since the last call: the kernel's tick counters (`os.cpus()`), no program. */
export function cpuSampler(read = cpus) {
	const sum = () => {
		let idle = 0;
		let total = 0;
		for (const { times } of read()) {
			idle += times.idle;
			total += times.user + times.nice + times.sys + times.idle + times.irq;
		}
		return { idle, total };
	};
	let last = sum();
	return () => {
		const now = sum();
		const total = now.total - last.total;
		const idle = now.idle - last.idle;
		last = now;
		return total > 0 ? Math.round((1 - idle / total) * 1000) / 10 : null;
	};
}

/**
 * The engine. `sample()` gives `{ pressure, cpuPct, freePct }` (null where unknown); `processes()` one process list;
 * `endedSessions()` the sessions whose process has exited since the last call; `lastSlowAt` when the last walk began, kept
 * across restarts: a start within 15 minutes of it walks for no low disk until the next 15-minute walk. `onFast` and `onSlow` get the reason
 * and the reading. `tick()` is the watch's one-second step; `runSlow(reason)` runs the slow loop now; `settled()` waits
 * for running loops; `state.slowSince` is when the running walk began (null when none runs). Once `stopped()` is true no loop starts, a slow loop waiting to run again among them.
 */
export function createEngine({ sample, processes, endedSessions = () => [], lastSlowAt = null, onFast = async () => {}, onSlow = async () => {}, onVerdict = () => {}, stopped = () => false, now = Date.now, marks = MARKS, log = () => {} }) {
	// A walk that began less than 15 minutes ago saw the disk as it is: a low disk at the first tick is no new crossing.
	const walked = lastSlowAt !== null && now() - lastSlowAt < marks.slowEveryMs;
	const state = { memHot: false, cpuHot: false, diskLow: walked, cpuOverSince: null, lastProcsAt: -Infinity, lastSlowAt: lastSlowAt ?? now(), slowSince: null, reading: null, verdict: null, lastVerdictAt: -Infinity };
	const running = { fast: null, slow: null };
	let slowAgain = null;
	// When the last walk began, this engine's or the one before a restart (null: none known, so the first session end
	// walks at once), and whether a session ended that no walk since has seen. A restart so never walks again at once:
	// a walk costs seconds of CPU, and the walk before it saw the same folders.
	let walkBeganAt = lastSlowAt;
	let sessionEnded = false;

	const fast = (reason, reading) => {
		if (running.fast || stopped()) return;
		const t0 = (state.lastProcsAt = now());
		running.fast = (async () => {
			try {
				log({ loop: "fast", reason, ...(await onFast({ reason, reading, processes: await processes() })), ms: now() - t0 });
			} catch (e) {
				log({ loop: "fast", reason, ms: now() - t0, error: String(e?.message ?? e), class: errorClass("fast-loop", e) });
			} finally {
				running.fast = null;
			}
		})();
	};

	const slow = (reason, reading) => {
		if (stopped()) return;
		state.lastSlowAt = now();
		if (running.slow) {
			// A session that ends during a walk joins it: sessions end about every minute on a busy Mac, and a second walk for
			// each would walk the whole tree back to back. Its leftovers are judged by the next walk.
			if (reason === "session-end") return;
			// A canary planted during a walk is judged by the next walk, under its own reason: the one running began before it.
			if (reason === "canary" || !slowAgain) slowAgain = reason;
			return;
		}
		const t0 = (walkBeganAt = state.slowSince = now());
		sessionEnded = false;
		running.slow = (async () => {
			try {
				log({ loop: "slow", reason, ...(await onSlow({ reason, reading })), ms: now() - t0 });
			} catch (e) {
				log({ loop: "slow", reason, ms: now() - t0, error: String(e?.message ?? e), class: errorClass("slow-loop", e) });
			} finally {
				running.slow = null;
				state.slowSince = null;
				if (slowAgain) {
					const again = slowAgain;
					slowAgain = null;
					slow(again, state.reading);
				}
			}
		})();
	};

	return {
		state,
		tick() {
			const t = now();
			const reading = sample();
			state.reading = reading;
			const memHot = reading.pressure === "warn" || reading.pressure === "critical";
			const cpuOver = reading.cpuPct != null && reading.cpuPct > marks.cpuHotPct;
			state.cpuOverSince = cpuOver ? (state.cpuOverSince ?? t) : null;
			const cpuHot = cpuOver && t - state.cpuOverSince >= marks.cpuHotMs;
			const diskLow = reading.freePct != null && reading.freePct < marks.diskLowPct;

			if (memHot && !state.memHot) fast("memory", reading);
			else if (cpuHot && !state.cpuHot) fast("cpu", reading);
			else if (t - state.lastProcsAt >= marks.procsEveryMs) fast("every-30s", reading);

			if (diskLow && !state.diskLow) slow("disk-low", reading);
			else if ((sessionEnded = endedSessions().length > 0 || sessionEnded) && (walkBeganAt === null || t - walkBeganAt >= marks.sessionWalkGapMs)) slow("session-end", reading);
			else if (t - state.lastSlowAt >= marks.slowEveryMs) slow("every-15min", reading);

			Object.assign(state, { memHot, cpuHot, diskLow });

			const verdict = memHot || cpuHot ? "hot" : "cool";
			if (verdict !== state.verdict || t - state.lastVerdictAt >= marks.verdictEveryMs) {
				if (verdict !== state.verdict) log({ verdict, was: state.verdict, memory: reading.pressure ?? null, cpuPct: reading.cpuPct });
				Object.assign(state, { verdict, lastVerdictAt: t });
				try {
					onVerdict(verdict);
				} catch (e) {
					log({ verdict, error: String(e?.message ?? e), class: errorClass("verdict", e) });
				}
			}
		},
		runSlow: (reason) => slow(reason, state.reading),
		async settled() {
			while (running.fast || running.slow) await Promise.all([running.fast, running.slow]);
		},
	};
}
