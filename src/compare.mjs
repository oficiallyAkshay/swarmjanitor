/**
 * src/compare.mjs — the hourly compare line: both engines measured the same way, with the programs they start.
 *
 * Node reports only its own process, so an engine could look light by handing work to other programs (rm, du, lsof,
 * git). Each engine is read as two parts, `own` (its process) and `programs` (the programs it started), and the line
 * gives their sum. Memory is the physical footprint in MB, the highest of the hour; CPU is the CPU time of the hour in
 * ms. `floorMb` is the smallest possible program read the same way (an empty program), kept beside them.
 * A sample is one reading: `{ own: { mb, cpuMs }, programs: { mb, cpuMs, started } }`; `cpuMs` and `started` count
 * from the engine's start. `computeHour` is pure over the recorded samples, so an hour computed again gives the same.
 */
export const MB_DECIMALS = 3;
export const CPU_DECIMALS = 1;

const round = (n, d) => Math.round(n * 10 ** d) / 10 ** d;
const num = (v) => (Number.isFinite(v) ? v : 0);

/** One engine's hour from its recorded samples (oldest first), or null when it has none. */
export function engineHour(samples) {
	if (!Array.isArray(samples) || samples.length === 0) return null;
	const part = (key) => {
		const mbs = samples.map((s) => num(s[key]?.mb));
		return { memMb: Math.max(...mbs), cpuMs: num(samples.at(-1)[key]?.cpuMs) - num(samples[0][key]?.cpuMs), started: num(samples.at(-1)[key]?.started) - num(samples[0][key]?.started) };
	};
	const own = part("own");
	const programs = part("programs");
	// The total's memory is the highest sum at one moment, never the sum of two highs.
	const memMb = Math.max(...samples.map((s) => num(s.own?.mb) + num(s.programs?.mb)));
	return { memMb, cpuMs: own.cpuMs + programs.cpuMs, own, programs };
}

const out = (h) => (h ? { memMb: round(h.memMb, MB_DECIMALS), cpuMs: round(h.cpuMs, CPU_DECIMALS) } : { memMb: null, cpuMs: null });
const outPart = (p) => ({ memMb: round(p.memMb, MB_DECIMALS), cpuMs: round(p.cpuMs, CPU_DECIMALS), started: p.started });

/**
 * The two log lines of an hour. `compare` has the form the proofs read:
 * `{ at, compare: { differs, rustActs, node: { memMb, cpuMs }, rust: { memMb, cpuMs } } }`; `compareParts` counts each
 * engine's own process and the programs it started apart, with the empty program's footprint (`floorMb`).
 */
export function computeHour({ at, node, rust, differs = 0, rustActs = 0, floorMb = null }) {
	const n = engineHour(node);
	const r = engineHour(rust);
	return {
		compare: { at, compare: { differs, rustActs, node: out(n), rust: out(r) } },
		parts: {
			at,
			compareParts: {
				floorMb: floorMb == null ? null : round(floorMb, MB_DECIMALS),
				node: n && { own: outPart(n.own), programs: outPart(n.programs) },
				rust: r && { own: outPart(r.own), programs: outPart(r.programs) },
			},
		},
	};
}

/** Records the samples of the hour; `line()` computes it, logs nothing itself and starts the next hour. */
export function compareMeter({ now = () => new Date().toISOString() } = {}) {
	let node = [];
	let rust = [];
	return {
		sample(engine, s) {
			(engine === "rust" ? rust : node).push(s);
		},
		line({ differs = 0, rustActs = 0, floorMb = null } = {}) {
			const hour = computeHour({ at: now(), node, rust, differs, rustActs, floorMb });
			node = [];
			rust = [];
			return hour;
		},
	};
}
