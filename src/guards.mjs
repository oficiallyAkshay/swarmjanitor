/**
 * src/guards.mjs — the standing guards that run beside the engine's two loops, ticked by the same one-second watch:
 *
 *   fseventsd: one `top` reading a minute (every 5 minutes while it is under 50 MB) gives its memory, compressed memory included; past 200 MB it is
 *   restarted (fseventsd.mjs, through the Mac app's named helper), and the
 *   slow loop's deletes pause while it stays over 200 MB, for at most fseventsdPauseMaxMs (30 minutes) in a row: where no helper can
 *   restart it, deletes go on after that and the log names the fault once.
 *   Spotlight: every hour the code folders are found again and the ones Spotlight still indexes go to
 *   the app's named helper, or are named in the log where no helper is on (spotlight.mjs). A start checks a minute
 *   after it, or an hour after the last engine's check when that is later: a restart does not check again early.
 *   Services: a little before the Mac is hot the unused Apple services are switched off, paused or slowed, and once
 *   it has been cool for 5 unbroken minutes they are restored (services.mjs); it reads the watch's own reading.
 *
 * No guard runs twice at once, and none waits inside a tick.
 */

import { spawn } from "node:child_process";
import { closeSync, openSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createFseventsd, restartCommand as helperRestart } from "./fseventsd.mjs";
import { memoryReading, readTop } from "./memreader.mjs";
import { errorClass } from "./metrics.mjs";
import { servicesGuard } from "./services.mjs";
import { inPhase } from "./hourly.mjs";
import { spotlightCheck } from "./spotlight.mjs";

export const GUARD_MARKS = {
	readEveryMs: 60_000,
	// A `top` reading costs about 0.8 s of system CPU (it walks every process), so while fseventsd sits under the calm
	// mark it is read this often; from the calm mark up, every readEveryMs.
	calmEveryMs: 5 * 60_000,
	fseventsdCalmMb: 50,
	// The search for code folders cost about 9.8 s of CPU in one hour reading; folders to exclude change rarely, so it runs every 6 hours.
	spotlightEveryMs: 6 * 60 * 60_000,
	// The first Spotlight check waits this long after a start: finding the code folders costs about a second of CPU, and
	// a start keeps its first minute light.
	spotlightFirstMs: 60_000,
	fseventsdRestartMb: 200,
	fseventsdLogMb: 100,
	fseventsdRestartMinGapSec: 3600,
	// Deletes never stay paused longer than this in one stretch over the mark, whether or not a restart could run.
	fseventsdPauseMaxMs: 30 * 60_000,
};

/**
 * Starts a command without waiting. At timeoutMs the command and every process it started are ended (it leads its
 * own process group). onExit gets the exit code, or "timeout". False when it could not start. Copied from Virama.
 */
function runCommand(argv, { timeoutMs = 60_000, outFile, onExit = () => {} } = {}) {
	let out = "ignore";
	try {
		if (outFile) out = openSync(outFile, "w");
		const child = spawn(argv[0], argv.slice(1), { stdio: ["ignore", out, out], detached: true });
		let ended = false;
		let told = false;
		const t = setTimeout(() => {
			ended = true;
			try {
				process.kill(-child.pid, "SIGKILL");
			} catch {}
		}, timeoutMs);
		t.unref();
		const done = (code) => {
			clearTimeout(t);
			if (!told) onExit(ended ? "timeout" : code);
			told = true;
		};
		child.on("exit", (code, sig) => done(code ?? sig));
		child.on("error", () => done("error"));
		child.unref();
		return true;
	} catch {
		return false;
	} finally {
		if (typeof out === "number") closeSync(out);
	}
}

/**
 * The guards. `dir` is the settings folder, where the fseventsd state and its saved log lines go. `tick(reading)` is
 * the watch's one-second step, with its reading (`{ pressure, cpuPct }`) for the services guard; `deletesPaused()` is true while fseventsd is over its mark; `settled()` waits for a
 * running check. `spotlightAt` is when the last engine's Spotlight check began (null when unknown), and
 * `onSpotlight(at)` gets the time of each check, to keep for the next engine: the check finds the code folders under
 * the whole home folder and asks Spotlight about each, which was 3.4 s of the engine's CPU after every restart.
 */
export function createGuards({ dir, home = homedir(), sys = { run: runCommand }, top = readTop, spotlight = spotlightCheck, spotlightAt = null, onSpotlight = () => {}, restartCommand = () => helperRestart(home), services, now = Date.now, later, log = () => {}, marks = GUARD_MARKS, phaseMs = 0 }) {
	const readMb = async () => {
		const text = await top();
		return text === null ? null : memoryReading(text).fseventsdMb;
	};
	const cfg = { logPath: join(dir, "engine.log"), dryRun: false, fseventsdRestart: true, ...marks };
	const fseventsd = createFseventsd(cfg, { sys, log, readMb, restartCommand, now, ...(later ? { later } : {}) });
	services ??= servicesGuard({ dir, now, log });
	// The first check: a minute after the start, and no sooner than an hour after the last engine's (a time ahead of
	// the clock is not believed).
	const first = now() - marks.spotlightEveryMs + (marks.spotlightFirstMs ?? 0);
	const last = { fseventsd: -Infinity, spotlight: Number.isFinite(spotlightAt) && spotlightAt <= now() ? Math.max(first, spotlightAt) : first };
	const running = { fseventsd: null, spotlight: null };
	// The first check after a start with no check on record is not held to the phase; the checks after a run are.
	let ran = false;
	let overSince = null; // when deletes first paused for the present stretch over the mark
	let gaveUp = false;
	const readGap = () => {
		const { mb } = fseventsd.state();
		return mb !== null && mb < marks.fseventsdCalmMb ? marks.calmEveryMs : marks.readEveryMs;
	};
	const start = (name, job) => {
		last[name] = now();
		running[name] = job()
			.catch((e) => log({ guard: name, error: String(e?.message ?? e), class: errorClass(`guard-${name}`, e) }))
			.finally(() => {
				running[name] = null;
			});
	};
	return {
		tick(reading) {
			const t = now();
			services.tick(reading ?? {});
			if (!running.fseventsd && t - last.fseventsd >= readGap()) start("fseventsd", async () => fseventsd.sample(await readMb()));
			if (!running.spotlight && t - last.spotlight >= marks.spotlightEveryMs && (!ran || inPhase(t, phaseMs))) {
				ran = true;
				start("spotlight", () => spotlight({ home, run: sys.run, log }));
				onSpotlight(t);
			}
		},
		deletesPaused() {
			const { mb } = fseventsd.state();
			if (mb === null || mb <= marks.fseventsdRestartMb) {
				overSince = null;
				gaveUp = false;
				return false;
			}
			overSince ??= now();
			if (now() - overSince < marks.fseventsdPauseMaxMs) return true;
			if (!gaveUp) log({ guard: "fseventsd", result: "deletes resume: fseventsd stayed over its mark", mb, heldMs: now() - overSince });
			gaveUp = true;
			return false;
		},
		fseventsd: () => fseventsd.state(),
		async settled() {
			while (running.fseventsd || running.spotlight) await Promise.all([running.fseventsd, running.spotlight]);
			await services.settled();
		},
		/** The engine's stop: the services guard restores what it switched. */
		stop: () => services.stop(),
	};
}
