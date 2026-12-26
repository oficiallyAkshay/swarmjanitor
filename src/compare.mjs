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
 * `{ at, compare: { differs, rustActs, node: { memMb, cpuMs }, rust: { memMb, cpuMs }, diffs } }`, `diffs` being each verdict that differs ({ item, node: { verdict, reason }, rust: { verdict, reason } }); `compareParts` counts each
 * engine's own process and the programs it started apart, with the empty program's footprint (`floorMb`).
 */
export function computeHour({ at, node, rust, differs = 0, rustActs = 0, floorMb = null, diffs = [], missed = null }) {
	const n = engineHour(node);
	const r = engineHour(rust);
	return {
		// With no Rust reading the hour counts no difference: a null never stands for "0 differences".
		compare: { at, compare: { differs: r ? differs : null, rustActs: r ? rustActs : null, node: out(n), rust: out(r), diffs } },
		parts: {
			at,
			compareParts: {
				floorMb: floorMb == null ? null : round(floorMb, MB_DECIMALS),
				node: n && { own: outPart(n.own), programs: outPart(n.programs) },
				rust: r && { own: outPart(r.own), programs: outPart(r.programs) },
				// Why the Rust side is empty: how many reads of the preview's report found it absent, stale or unreadable.
				rustReport: { read: rust.length, ...missed },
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
	// The differing verdicts the preview lists, from its start, and how many the last line already gave.
	let list = [];
	let listed = 0;
	let missed = {};
	return {
		/** A read of the preview's report that gave none: `why` is "absent", "stale" or "unreadable". */
		missed(why) {
			missed[why] = (missed[why] ?? 0) + 1;
		},
		sample(engine, s, c) {
			(engine === "rust" ? rust : node).push(s);
			if (engine === "rust" && c) {
				counts = { acts: num(c.acts), differs: num(c.differs) };
				// The first reading ever seen is the start of the count; a preview restarted counts from zero again.
				base ??= counts;
				if (counts.acts < base.acts || counts.differs < base.differs) {
					base = { acts: 0, differs: 0 };
					listed = 0;
				}
				list = Array.isArray(c.diffs) ? c.diffs : [];
			}
		},
		line({ differs, rustActs, floorMb = null } = {}) {
			const d = differs ?? Math.max(0, (counts?.differs ?? 0) - (base?.differs ?? 0));
			const a = rustActs ?? Math.max(0, (counts?.acts ?? 0) - (base?.acts ?? 0));
			// Each difference: the item, and each engine's verdict and reason; only the strings are kept.
			const diffs = list.slice(listed).map((x) => ({ item: String(x?.item), node: { verdict: String(x?.node?.verdict), reason: String(x?.node?.reason) }, rust: { verdict: String(x?.rust?.verdict), reason: String(x?.rust?.reason) } }));
			const hour = computeHour({ at: now(), node, rust, differs: d, rustActs: a, floorMb, diffs, missed });
			listed = list.length;
			if (counts) base = counts;
			node = [];
			rust = [];
			missed = {};
			return hour;
		},
	};
}

const REPORT = "rust-report.json";

/**
 * The Rust preview's last report, `rust-report.json` in the settings folder: `{ own, programs, acts, differs }` with
 * memory as physical footprint in MB, CPU in ms, and `acts` (what the preview would have done) and `differs` (its
 * verdicts that differ from the Node engine's) counted from its start. Null when it is absent or unreadable.
 */
export function readRustReport(dir, now = Date.now()) {
	return rustReportRead(dir, now).report;
}

/** A report this old (ms) is from a preview that stopped: it is no reading of the hour. */
export const REPORT_STALE_MS = 5 * 60_000;

/** As `readRustReport`, with why there is none: `{ report, why }`, `why` being "absent", "unreadable" or "stale". */
export function rustReportRead(dir, now = Date.now()) {
	let text;
	try {
		text = readFileSync(join(dir, REPORT), "utf8");
	} catch {
		return { report: null, why: "absent" };
	}
	try {
		const r = JSON.parse(text);
		if (!r || typeof r !== "object" || !r.own || !r.programs) return { report: null, why: "unreadable" };
		const at = Date.parse(r.at);
		if (Number.isFinite(at) && now - at > REPORT_STALE_MS) return { report: null, why: "stale" };
		return { report: r, why: null };
	} catch {
		return { report: null, why: "unreadable" };
	}
}

/** The report as a sample in the form `engineHour` takes. */
export function rustSample(r) {
	return { own: { mb: num(r.own?.mb), cpuMs: num(r.own?.cpuMs) }, programs: { mb: num(r.programs?.mb), cpuMs: num(r.programs?.cpuMs), started: num(r.programs?.started) } };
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
