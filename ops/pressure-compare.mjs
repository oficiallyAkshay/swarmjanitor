#!/usr/bin/env node
/**
 * ops/pressure-compare.mjs — samples the Mac's memory pressure and CPU on its own, then compares the hot spells it
 * saw with the `hot_changes` the engine logged over the same hours.
 *
 *   node ops/pressure-compare.mjs sample --out <file> [--hours 6] [--every 1]   (macOS; one JSON line each second)
 *   node ops/pressure-compare.mjs compare --samples <file> --log <engine log>
 *
 * The sampler is a separate process that reads `sysctl kern.memorystatus_vm_pressure_level` and `ps` itself, so it
 * does not share the engine's reading. The verdict rule is the engine's (src/engine.mjs): hot while memory pressure
 * is warn or critical, or CPU has stayed over 80 percent for 1 minute; a return to hot within 1 minute of cool is
 * not counted (docs/telemetry.md, `hot_changes`).
 */

import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { cpus } from "node:os";

export const CPU_HOT_PCT = 80;
export const CPU_HOT_MS = 60_000;
export const REJOIN_MS = 60_000;

/** The kernel's pressure level (1 normal, 2 warn, 4 critical) by name. */
export const levelName = (n) => (n === 4 ? "critical" : n === 2 ? "warn" : "normal");

/** Times the verdict became hot over `samples` ({ t (ms), pressure, cpuPct }), by the engine's rule. */
export function countHot(samples) {
	let over = null;
	let hot = false;
	let coolAt = null;
	let count = 0;
	for (const s of samples) {
		if (s.cpuPct > CPU_HOT_PCT) over ??= s.t;
		else over = null;
		const now = s.pressure === "warn" || s.pressure === "critical" || (over !== null && s.t - over >= CPU_HOT_MS);
		if (now && !hot) {
			if (coolAt === null || s.t - coolAt >= REJOIN_MS) count++;
		} else if (!now && hot) coolAt = s.t;
		hot = now;
	}
	return count;
}

/** The hot verdict lines of the engine's log (JSON lines with `at`) between `from` and `to` (ms), same rejoin rule. */
export function loggedHot(text, from, to) {
	let count = 0;
	let coolAt = null;
	for (const raw of text.split("\n")) {
		let l;
		try {
			l = JSON.parse(raw);
		} catch {
			continue;
		}
		const t = Date.parse(l.at);
		if (l.verdict === undefined || l.error !== undefined || !(t >= from && t <= to)) continue;
		if (l.verdict === "cool") coolAt = t;
		else if (coolAt === null || t - coolAt >= REJOIN_MS) count++;
	}
	return count;
}

export function compare(samples, logText) {
	const sampled = countHot(samples);
	const logged = loggedHot(logText, samples[0].t, samples.at(-1).t);
	const hours = (samples.at(-1).t - samples[0].t) / 3_600_000;
	return { hours: Number(hours.toFixed(2)), samples: samples.length, sampledHot: sampled, hotChanges: logged, differ: sampled !== logged };
}

export function readSample() {
	const level = Number(execFileSync("/usr/sbin/sysctl", ["-n", "kern.memorystatus_vm_pressure_level"], { encoding: "utf8" }));
	const sum = execFileSync("/bin/ps", ["-A", "-o", "%cpu="], { encoding: "utf8" }).split("\n").reduce((a, v) => a + (Number(v) || 0), 0);
	return { t: Date.now(), pressure: levelName(level), cpuPct: Math.round((sum / cpus().length) * 10) / 10 };
}

const arg = (name, d) => {
	const i = process.argv.indexOf(`--${name}`);
	return i > 0 ? process.argv[i + 1] : d;
};

async function main() {
	const [cmd] = process.argv.slice(2);
	if (cmd === "sample") {
		const out = arg("out");
		const end = Date.now() + Number(arg("hours", 6)) * 3_600_000;
		const every = Number(arg("every", 1)) * 1000;
		while (Date.now() < end) {
			appendFileSync(out, `${JSON.stringify(readSample())}\n`);
			await new Promise((r) => setTimeout(r, every));
		}
	} else if (cmd === "compare") {
		const samples = readFileSync(arg("samples"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
		console.log(JSON.stringify(compare(samples, readFileSync(arg("log"), "utf8"))));
	} else {
		console.error("usage: pressure-compare.mjs sample|compare");
		process.exit(2);
	}
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
