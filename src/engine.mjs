/**
 * src/engine.mjs — one engine, two loops. A watch reads memory pressure, CPU and free disk every second by system
 * calls, and decides what starts a loop and why:
 *
 *   fast loop (memory and CPU): one process list when memory pressure reaches warn or critical, every 5 seconds
 *   while it stays there, when CPU stays over 80 percent for 1 minute, and every 30 seconds.
 *   slow loop (disk): a folder walk as soon as free space falls under the 20 percent low mark, 15 minutes after the
 *   last walk ended, and when a session ends (after its process exits), at most once in 30 minutes after the last session end's walk
 *   ended (after a restart: after the last walk began): a session that ends sooner waits for those 30 minutes or for the
 *   walk over every folder, whichever comes first, and one that ends while a walk runs joins that walk, so a swarm whose
 *   sessions end every minute is not walked back to back. High CPU never starts it. A canary walk judges only the
 *   canaries (src/daemon.mjs): it moves none of these clocks, and a session end waits for the real walk after it. On a
 *   first start (no walk known) the canary walk is a full walk, and counts as one.
 *
 * The fast loop's verdict is hot while memory pressure is at warn or critical or CPU has stayed hot for 1 minute, else
 * cool; `onVerdict` gets it at the first tick, at each change and every 10 seconds, so a reader can tell a live verdict
 * from a stale one by its age.
 *
 * Each loop runs one at a time; a reason that arrives while the slow loop runs starts it once more when it ends, under
 * the first such reason, or under canary when a canary asked for it. A session end joins the walk that runs, but for
 * a canary walk.
 * What a loop does with what it reads is the rules' and the judge's (onFast, onSlow). Each run ends in one log line: the
 * loop, its reason, what onFast or onSlow gave back, and its time in ms; a failed run's line has the error and its
 * class (metrics.mjs). A slow pass that left work for after it (`after` in what onSlow gave: its time was up, or memory
 * was hot) is followed by that work (the same walk going on, src/daemon.mjs)
 * and its own line (loop "clear"), before any other walk starts. A verdict change is logged with the reading that caused it.
 */

import { cpus } from "node:os";
import { errorClass } from "./metrics.mjs";

export const MARKS = {
	tickMs: 1000,
	cpuHotPct: 80,
	cpuHotMs: 60_000,
	diskLowPct: 20,
	procsEveryMs: 30_000,
	// While memory pressure is at warn or critical the process list is read this often, so relief does not wait for the
	// 30-second scan.
	memProcsEveryMs: 5000,
	verdictEveryMs: 10_000,
	// A hot time that ends and comes back within this long is one hot time in the log: its cool line waits this long.
	coolLogHoldMs: 60_000,
	slowEveryMs: 15 * 60_000,
	sessionWalkGapMs: 30 * 60_000,
	selfEveryMs: 60_000,
	// How often the probe is asked for the compare reading. Each ask walks the whole process table once, so six a minute cost more than the rest of the engine.
	probeAskEveryMs: 60_000,
	codeEveryMs: 60_000,
	selfMaxMb: 150,
	selfGcGrowMb: 20,
	selfHourMs: 60 * 60_000,
	selfMaxPct: 1,
	stopWaitMs: 10_000,
	// How often a walk saves the cache as it goes; a whole walk and a stop save it too (daemon.mjs).
	saveEveryMs: 60_000,
	// How long a pass of the slow loop asks candidates and removes waste: what is left then is the clearing's, the same
	// walk going on with no such limit, logged apart (daemon.mjs). With a warm walk of 50,000 folders at 1 to 2 seconds, the pass
	// stays under 5.
	passMs: 2500,
	// When a pass ends, whatever it does then: its look, or its walk over cached verdicts, which take seconds on a hot
	// Mac. What it did not reach is the clearing's too. The second it leaves is for the pass's line.
	passEndMs: 3500,
	// How often a walk held for hot memory looks again whether memory is cool (daemon.mjs).
	holdEveryMs: 1000,
	// How long the walk of a memory spell asks and removes rebuildable folders (daemon.mjs).
	memWalkMs: 5000,
	// How long a 15-minute walk and a session end's walk rest after each 50 ms slice of work (daemon.mjs). The rest is
	// not part of the pass's time (passMs, passEndMs): the pass keeps its 3.5 s of work, and the clearing after it, which
	// has no limit, runs at the same pace. A walk's 3.5 s of CPU then falls under 5 percent of one core in each minute.
	walkRestMs: 1000,
	// How long a loop may run before the watch calls it hung, logs it and clears its flag, so the next loop starts on time.
	// A fast pass reads one process list and acts: seconds. A slow pass ends at passEndMs. The clearing has no work limit
	// (a paced walk of 50,000 folders took 33 minutes), so its deadline is the longest.
	fastDeadlineMs: 2 * 60_000,
	slowDeadlineMs: 10 * 60_000,
	clearDeadlineMs: 90 * 60_000,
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
 * has grown 20 MB past its last collection (selfWatch), and pack the heap after each walk (packHeap).
 * `--no-opt --no-maglev` turn off node's two optimizing compilers, so the engine's code runs as baseline code. Each
 * compile takes its working memory outside the heap and frees it, and the system's allocator keeps those pages
 * resident: on a dev Mac with 51,700 candidates the allocator held 28 MB after two walks for 5 MB in use. Without the
 * two compilers the engine's memory between walks was 82 MB in place of 96, and its peak 93 MB in place of 111, over
 * three walks, for the same CPU time (35 s) and walks of the same length.
 */
export const ENGINE_NODE_FLAGS = ["--max-semi-space-size=1", "--heap-growing-percent=20", "--optimize-for-size", "--expose-gc", "--no-opt", "--no-maglev"];

/**
 * Collects the heap and packs what is left into whole pages (node's gc with `--expose-gc`, its last-resort kind);
 * undefined without that option. A plain collection frees the garbage but keeps every page that still holds one live
 * object, and macOS counts the whole page as resident: after each walk the engine kept 10 MB or more of such pages, and
 * its memory between walks crept up. In a test a heap that fell from 100 MB in use to 15 MB still held 97 MB of pages
 * after a plain collection and 15 MB after this one, for the same 20 ms.
 */
export const packHeap = globalThis.gc && (() => globalThis.gc({ type: "major", execution: "sync", flavor: "last-resort" }));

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
 * The engine's own reading since the last call: resident memory and heap in MB, the memory outside the heap that node
 * knows of (`externalMb`: what its C++ objects hold, the buffers among them; `arrayBuffersMb`: the buffers alone), and
 * its CPU in percent of one core (`process.memoryUsage()`, `process.cpuUsage()`), no program. Resident memory over the
 * heap and `externalMb` is the allocator's and the program's own: pages freed but not given back, and code read in. `avgPct` is its CPU over all the time since the sampler
 * began (the engine's start), and `hourPct` over the last hour (since the start, in the first hour): `cpuMs` and `cpuSec` are
 * the CPU time and the seconds one minute's `cpuPct` covers (null with it), so an average over lines is their two sums; `minutePct` is `cpuMs` over `cpuSec`. One minute's `cpuPct` cannot tell a walk from the average, and the 1 percent mark is an average.
 */
export function selfSampler({ memoryUsage = process.memoryUsage, cpuUsage = process.cpuUsage, now = Date.now, hourMs = MARKS.selfHourMs } = {}) {
	const usOf = ({ user, system }) => user + system;
	// A window under one second means nothing (the first call after a start can span a few milliseconds): no share.
	const pct = (us, ms, digits) => (ms >= 1000 ? Math.round((us / 1000 / ms) * 100 * digits) / digits : null);
	let lastUs = usOf(cpuUsage());
	let lastAt = now();
	// The readings of the last hour, oldest first, from the start on: the first is at or before an hour ago.
	const start = { at: lastAt, us: lastUs };
	const hour = [start];
	return () => {
		const { rss, heapUsed, external = 0, arrayBuffers = 0 } = memoryUsage();
		const us = usOf(cpuUsage());
		const t = now();
		const cpuPct = pct(us - lastUs, t - lastAt, 10);
		// The same window as `cpuPct`, as two figures that add up: lines are averaged by summing `cpuMs` and `cpuSec`.
		const whole = t - lastAt >= 1000;
		const cpuMs = whole ? Math.round((us - lastUs) / 1000) : null;
		const cpuSec = whole ? Math.round((t - lastAt) / 100) / 10 : null;
		// A too short window keeps its baseline, so the next reading covers the whole time since the last share.
		if (t - lastAt >= 1000) {
			lastUs = us;
			lastAt = t;
		}
		hour.push({ at: t, us });
		while (hour.length > 2 && t - hour[1].at >= hourMs) hour.shift();
		// The share of that window, the one the 1 percent mark reads: `cpuMs` over `cpuSec`, so a restart or one burst never skews a mean of lines.
		const minutePct = whole ? Math.round((cpuMs / (cpuSec * 10)) * 1000) / 1000 : null;
		const avgPct = pct(us - start.us, t - start.at, 100);
		const hourPct = pct(us - hour[0].us, t - hour[0].at, 100);
		const mb = (bytes) => Math.round((bytes / MB) * 10) / 10;
		return { rssMb: Math.round(rss / MB), heapMb: mb(heapUsed), externalMb: mb(external), arrayBuffersMb: mb(arrayBuffers), cpuPct, cpuMs, cpuSec, minutePct, avgPct, hourPct };
	};
}

/**
 * The engine's watch on itself, ticked once a second: reads its resident memory (`rssMb()`, one system call) each
 * tick, logs one self line a minute (`line()` plus the peak since the last hourly check, so a short slow-loop walk
 * shows), with the commit the engine runs when `commit` is given, and calls `onOver` once when memory goes over
 * `selfMaxMb`. `fresh()` (async, optional) runs before each line. `held` keeps the peak across a restart (`load()` gives `{ peakMb, since }` or null, `save()` takes it
 * at each new peak): a restart cannot hide a peak. `hour()` starts the next window, at the hour line.
 * Each tick it also reads the heap (`heapMb()`): once it is `selfGcGrowMb` over what the last collection left,
 * `collect()` (packHeap) runs, so the garbage of a walk never lifts the resident memory.
 */
export function selfWatch({ rssMb = () => process.memoryUsage.rss() / MB, line = selfSampler(), now = Date.now, marks = MARKS, log = () => {}, onOver = () => {}, commit, held = null, helperMb = () => 0, heapMb = () => process.memoryUsage().heapUsed / MB, collect = packHeap, fresh = null }) {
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
			const engineMb = Math.round(rssMb());
			const helper = Math.round(helperMb() || 0);
			// The cell shows the engine and its helper (the probe) together; the limit still reads the engine alone.
			const mb = engineMb + helper;
			if (mb > peak) {
				peak = mb;
				save();
			}
			if (engineMb > marks.selfMaxMb && !over) {
				over = true;
				onOver(engineMb);
			}
			const t = now();
			if (t - lastAt < marks.selfEveryMs) return;
			lastAt = t;
			// `fresh()` takes a new reading first, so the line's CPU is of this moment (the one-second tick never waits for it).
			const write = () => log({ self: { ...line(), ...(helper > 0 ? { rssMb: mb, engineMb, helperMb: helper } : {}), peakMb: peak, ...(commit !== undefined && { commit }) } });
			if (fresh) fresh().then(write, write);
			else write();
		},
		hour() {
			since = now();
			peak = Math.round(rssMb()) + Math.round(helperMb() || 0);
			save();
		},
	};
}

/** The engine's own CPU time so far (user and system, its programs not counted), in ms: `process.cpuUsage()`, no program. */
export function ownCpuMs() {
	const { user, system } = process.cpuUsage();
	return (user + system) / 1000;
}

/**
 * The system's own CPU time of the engine, for the self line: `read()` (the probe's `cpuMs`) gives it in ms, the
 * engine's, the programs it reaped and the probe together, the same reading the hour line takes. `fresh()` takes a new
 * reading (a failing or empty one keeps the last); `usage()` gives the last in the shape of `process.cpuUsage()`. With
 * no reading it gives the node process's own time: that alone leaves out every program the engine ran, so the self
 * line said 0.4 percent while the hour line said 1.4.
 */
export function systemCpu(read, { fallback = process.cpuUsage } = {}) {
	let ms = null;
	return {
		async fresh() {
			try {
				const v = await read();
				if (Number.isFinite(v)) ms = v;
			} catch {}
		},
		usage: () => (ms == null ? fallback() : { user: ms * 1000, system: 0 }),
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
 * for running loops; `state.slowSince` is when the running walk began (null when none runs). A loop that runs past its
 * deadline (`fastDeadlineMs`, `slowDeadlineMs`, `clearDeadlineMs`) is ended by the watch: one line `{ loop, reason, pass: "hung",
 * ms, at }` (`at`: what `where()` says the loop is in), its flag is cleared, `onHung(loop)` is called so the daemon cuts
 * the walk, and the next loop starts on its own clock. What the abandoned run gives later is dropped. Once `stopped()` is true no loop starts, a slow loop waiting to run again among them.
 */
export function createEngine({ sample, processes, endedSessions = () => [], lastSlowAt = null, onFast = async () => {}, onSlow = async () => {}, onVerdict = () => {}, onHung = () => {}, where = () => null, stopped = () => false, now = Date.now, cpuMs = ownCpuMs, marks = MARKS, log = () => {} }) {
	// A walk that began less than 15 minutes ago saw the disk as it is: a low disk at the first tick is no new crossing.
	const walked = lastSlowAt !== null && now() - lastSlowAt < marks.slowEveryMs;
	const state = { memHot: false, cpuHot: false, diskLow: walked, cpuOverSince: null, lastProcsAt: -Infinity, lastSlowAt: lastSlowAt ?? now(), slowSince: null, reading: null, verdict: null, lastVerdictAt: -Infinity };
	const running = { fast: null, slow: null };
	// Each loop run has a number; the watch bumps it when it ends a hung run, so that run's late end changes nothing.
	const run = { fast: 0, slow: 0 };
	// When the running fast loop, and the running slow loop's current part ("slow" or "clear"), began.
	const began = { fast: null, slow: null, part: "slow", reason: null, fastReason: null };
	let slowAgain = null;
	// When the last walk began, this engine's or the one before a restart (null: none known, so the first session end
	// walks at once), and whether a session ended that no walk since has seen. A restart so never walks again at once:
	// a walk costs seconds of CPU, and the walk before it saw the same folders.
	let walkBeganAt = lastSlowAt;
	// When the last session end's walk ended: the gap before the next is counted from it alone, so the walk over every
	// folder, which comes more often than the gap, never puts it off. A restart counts from when the last walk began.
	let sessionWalkAt = lastSlowAt;
	// When the last whole walk began and ended: a session end's walk reads only the folders of sessions (src/daemon.mjs), so it
	// never moves the 15-minute clock of the walk over every folder. A start after a longer gap counts that clock from the
	// start: the cached verdicts on disk stand for the folders until then, and a whole walk with its clearing at once cost
	// most of the 20 s of CPU the first minutes took. A low disk still walks at once.
	let wholeBeganAt = walked ? state.lastSlowAt : now();
	let wholeEndedAt = null;
	let sessionEnded = false;
	// The cool line of the log, held until the Mac has stayed cool for `coolLogHoldMs`; null when none waits.
	let coolLine = null;
	// The walk that runs: "real", "canary" (the canaries alone), or null when none runs.
	let walking = null;

	const fast = (reason, reading) => {
		if (running.fast || stopped()) return;
		const t0 = (state.lastProcsAt = now());
		const id = ++run.fast;
		began.fast = t0;
		began.fastReason = reason;
		running.fast = (async () => {
			try {
				log({ loop: "fast", reason, ...(await onFast({ reason, reading, processes: await processes() })), ms: now() - t0 });
			} catch (e) {
				log({ loop: "fast", reason, ms: now() - t0, error: String(e?.message ?? e), class: errorClass("fast-loop", e) });
			} finally {
				if (id === run.fast) running.fast = null;
			}
		})();
	};

	// The running slow loop is over, by its end or by the watch: its clocks move, and a reason that waited runs.
	const endSlow = () => {
		running.slow = null;
		state.slowSince = null;
		if (walking === "real" && began.reason === "session-end") sessionWalkAt = now();
		else if (walking === "real") wholeEndedAt = now();
		walking = null;
		if (slowAgain) {
			const again = slowAgain;
			slowAgain = null;
			slow(again, state.reading);
		}
	};

	// A loop past its deadline is ended: the line says where it was, and its flag is cleared at once.
	const hungCheck = () => {
		const t = now();
		const hung = (loop, reason, since) => {
			log({ loop, reason, pass: "hung", ms: t - since, at: where() });
			try {
				onHung(loop);
			} catch {}
		};
		if (running.fast && t - began.fast >= (marks.fastDeadlineMs ?? MARKS.fastDeadlineMs)) {
			run.fast++;
			running.fast = null;
			hung("fast", began.fastReason, began.fast);
		}
		const limit = began.part === "clear" ? (marks.clearDeadlineMs ?? MARKS.clearDeadlineMs) : (marks.slowDeadlineMs ?? MARKS.slowDeadlineMs);
		if (running.slow && t - began.slow >= limit) {
			run.slow++;
			hung(began.part === "clear" ? "clear" : "slow", began.reason, began.slow);
			endSlow();
		}
	};

	const slow = (reason, reading) => {
		if (stopped()) return;
		// A canary walk judges only the canaries: the real walks keep their clocks. With no walk known (a first start) the
		// canary walk is a full walk (src/daemon.mjs), so it is a real one.
		const real = reason !== "canary" || walkBeganAt === null;
		if (real) state.lastSlowAt = now();
		if (real && reason !== "session-end") wholeBeganAt = state.lastSlowAt;
		if (running.slow) {
			// A canary planted during a walk is judged by the next walk, under its own reason: the one running began before it.
			if (reason === "canary" || !slowAgain) slowAgain = reason;
			return;
		}
		const t0 = (state.slowSince = now());
		// The engine's own CPU time the walk cost, read before and after it: what ran beside it (the watch's ticks) counts too.
		const cpu0 = cpuMs();
		const spent = (since) => Math.round(cpuMs() - since);
		const id = ++run.slow;
		began.slow = t0;
		began.part = "slow";
		began.reason = reason;
		walking = real ? "real" : "canary";
		if (real) {
			walkBeganAt = t0;
			sessionEnded = false;
		}
		running.slow = (async () => {
			try {
				const { after, ...out } = (await onSlow({ reason, reading })) ?? {};
				log({ loop: "slow", reason, ...out, ms: now() - t0, cpuMs: spent(cpu0) });
				// What the pass left for after it (`after`) runs before any other walk starts, and has a line of its own.
				if (after && id === run.slow) {
					const t1 = (began.slow = now());
					began.part = "clear";
					const cpu1 = cpuMs();
					try {
						log({ loop: "clear", reason, ...(await after()), ms: now() - t1, cpuMs: spent(cpu1) });
					} catch (e) {
						log({ loop: "clear", reason, ms: now() - t1, cpuMs: spent(cpu1), error: String(e?.message ?? e), class: errorClass("slow-loop", e) });
					}
				}
			} catch (e) {
				log({ loop: "slow", reason, ms: now() - t0, cpuMs: spent(cpu0), error: String(e?.message ?? e), class: errorClass("slow-loop", e) });
			} finally {
				if (id === run.slow) endSlow();
			}
		})();
	};

	return {
		state,
		tick() {
			hungCheck();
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
			else if (memHot && t - state.lastProcsAt >= (marks.memProcsEveryMs ?? MARKS.memProcsEveryMs)) fast("memory-hot", reading);
			else if (t - state.lastProcsAt >= marks.procsEveryMs) fast("every-30s", reading);

			// A session that ends while a real walk runs joins it: sessions end about every minute on a busy Mac, and a walk
			// for each would walk the whole tree back to back. Its leftovers are judged by the next walk.
			if (endedSessions().length > 0) sessionEnded = walking === null || walking === "canary";
			if (diskLow && !state.diskLow) slow("disk-low", reading);
			else if (sessionEnded && walking === null && (sessionWalkAt === null || t - sessionWalkAt >= marks.sessionWalkGapMs)) slow("session-end", reading);
			else if (walking === null && t - Math.max(wholeBeganAt, wholeEndedAt ?? -Infinity) >= marks.slowEveryMs) slow("every-15min", reading);

			Object.assign(state, { memHot, cpuHot, diskLow });

			const verdict = memHot || cpuHot ? "hot" : "cool";
			if (coolLine && verdict === "cool" && t - coolLine.at >= (marks.coolLogHoldMs ?? MARKS.coolLogHoldMs)) {
				log(coolLine.line);
				coolLine = null;
			}
			if (verdict !== state.verdict || t - state.lastVerdictAt >= marks.verdictEveryMs) {
				if (verdict === "cool" && state.verdict === "hot") coolLine = { at: t, line: { verdict, was: "hot", memory: reading.pressure ?? null, cpuPct: reading.cpuPct } };
				else if (verdict === "hot" && coolLine) coolLine = null;
				else if (verdict !== state.verdict) log({ verdict, was: state.verdict, memory: reading.pressure ?? null, cpuPct: reading.cpuPct });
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
