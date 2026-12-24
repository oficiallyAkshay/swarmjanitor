/**
 * src/hourly.mjs — the hourly jobs, spread across the hour and measured.
 *
 * The hourly jobs (the hour line, the canary self-test with its slow run, the Spotlight check of the code folders and
 * the find of the backstop roots) each ran an hour after their own last run, and all began at one start, so they came
 * on the same tick: one minute used 10.7 percent of one core and lifted the average over the 1 percent mark. Each job
 * now has a phase: the minute of the hour (UTC clock) from which it may run. A job still waits its own hour since its
 * last run; it is also held until the clock reaches its phase, so the jobs fall in different minutes.
 * `jobMeter` logs the CPU and the time of each job as one `hourJob` line.
 */
export const HOUR_MS = 60 * 60_000;

/** The phase of each hourly job, in milliseconds after the top of the hour. The hour line keeps phase 0. */
export const HOUR_PHASES = { canary: 15 * 60_000, spotlight: 35 * 60_000, roots: 50 * 60_000 };

/** True when the clock `t` is at or past `phaseMs` in its hour (a phase of 0 or none always is). */
export const inPhase = (t, phaseMs = 0) => !(phaseMs > 0) || t % HOUR_MS >= phaseMs;

/**
 * Runs `work` and logs `{ hourJob: name, cpuMs, ms }`: this process's CPU time and the wall time while it ran. Work that
 * runs beside it counts in the CPU figure, so a job's figure is the most it cost. Child processes are not counted.
 */
export function jobMeter({ log, cpu = () => process.cpuUsage(), now = () => performance.now() }) {
	return async (name, work) => {
		const c0 = cpu();
		const t0 = now();
		try {
			return await work();
		} finally {
			const c1 = cpu();
			log({ hourJob: name, cpuMs: Math.round(((c1.user - c0.user) + (c1.system - c0.system)) / 1000), ms: Math.round(now() - t0) });
		}
	};
}
