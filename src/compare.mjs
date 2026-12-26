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
import { ChildProcess } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

export const MB_DECIMALS = 3;
export const CPU_DECIMALS = 1;

/** The smallest possible program, an empty one that sleeps, read as a physical footprint on the dev Mac (docs/rust.md, 2026-12-24). */
export const EMPTY_PROGRAM_MB = 1.2;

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
	// The preview's counts run from its start: the hour takes the change since the last line.
	let counts = null;
	let base = null;
	return {
		sample(engine, s, c) {
			(engine === "rust" ? rust : node).push(s);
			if (engine === "rust" && c) {
				counts = { acts: num(c.acts), differs: num(c.differs) };
				// The first reading ever seen is the start of the count; a preview restarted counts from zero again.
				base ??= counts;
				if (counts.acts < base.acts || counts.differs < base.differs) base = { acts: 0, differs: 0 };
			}
		},
		line({ differs, rustActs, floorMb = null } = {}) {
			const d = differs ?? Math.max(0, (counts?.differs ?? 0) - (base?.differs ?? 0));
			const a = rustActs ?? Math.max(0, (counts?.acts ?? 0) - (base?.acts ?? 0));
			const hour = computeHour({ at: now(), node, rust, differs: d, rustActs: a, floorMb });
			if (counts) base = counts;
			node = [];
			rust = [];
			return hour;
		},
	};
}

const REPORT = "rust-report.json";

/**
 * The Rust preview's last report, `rust-report.json` in the settings folder: the flat object `rust/src/report.rs`
 * writes (`docs/rust.md`, "The report file"), the one format. Fields read: `peakFootprintBytes` (physical footprint,
 * highest value so far), `cpuMs`, `programsStarted`, and `acts` and `differs` (counted from the preview's start).
 * Null when it is absent, unreadable or not that object.
 */
export function readRustReport(dir) {
	try {
		const r = JSON.parse(readFileSync(join(dir, REPORT), "utf8"));
		return r && typeof r === "object" && Number.isFinite(r.peakFootprintBytes) && Number.isFinite(r.cpuMs) ? r : null;
	} catch {
		return null;
	}
}

/** The report as a sample in the form `engineHour` takes: the preview's process is `own`; it starts no program. */
export function rustSample(r) {
	return { own: { mb: num(r.peakFootprintBytes) / 1048576, cpuMs: num(r.cpuMs) }, programs: { mb: 0, cpuMs: 0, started: num(r.programsStarted) } };
}

/**
 * Counts the programs this process starts (every spawn, which execFile and spawn go through), from now on. Returns
 * `{ started(), stop() }`. A program started by a synchronous call (execFileSync) is not counted: the engine starts
 * one such git call every few minutes, and the probe's own count of running programs is read beside it.
 */
export function countStarts(cp = ChildProcess) {
	const original = cp.prototype.spawn;
	let n = 0;
	cp.prototype.spawn = function (...args) {
		n++;
		return original.apply(this, args);
	};
	return {
		started: () => n,
		stop() {
			cp.prototype.spawn = original;
		},
	};
}

/**
 * One reading of the Node engine in the form `engineHour` takes, memory as the physical footprint. `footprint` is the
 * probe's reading ({ engineMb, probeMb, programsMb }); the engine's own memory is its process plus the probe it keeps.
 * Without it (no probe, or an old one) the resident size stands in, and programs hold nothing.
 */
export function nodeSample({ footprint, rssMb, ownCpuMs, totalCpuMs, started }) {
	const own = footprint ? footprint.engineMb + footprint.probeMb : rssMb;
	const programs = footprint ? footprint.programsMb : 0;
	return { own: { mb: own, cpuMs: ownCpuMs }, programs: { mb: programs, cpuMs: totalCpuMs == null ? 0 : Math.max(0, totalCpuMs - ownCpuMs), started } };
}
