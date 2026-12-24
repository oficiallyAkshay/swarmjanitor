// Each process's memory as macOS counts it, compressed memory included: `top`'s MEM column. RSS alone
// misses a process macOS has compressed (fseventsd once held 28 GB compressed while RSS showed 240 MB).
// One reading takes about a quarter second, so the daemon takes it once a minute, never inside a check.

import { execFile } from "node:child_process";

const MB = { B: 1 / 2 ** 20, K: 1 / 1024, M: 1, G: 1024, T: 1024 * 1024 };

/** Parse `top -l 1 -stats pid,command,mem`: pid -> memory in MB, and fseventsd's memory (null when absent). */
export function memoryReading(text) {
	const byPid = new Map();
	let fseventsdMb = null;
	let body = false;
	for (const line of text.split("\n")) {
		if (/^PID\s+COMMAND\s+MEM\b/.test(line.trim())) {
			body = true;
			continue;
		}
		// A command name may hold spaces; the size is the last field, with a trailing + or - at times.
		const m = body && /^\s*(\d+)\s+(.+?)\s+([\d.]+)([BKMGT])[+-]?\s*$/.exec(line);
		if (!m) continue;
		const mb = Number(m[3]) * MB[m[4]];
		byPid.set(Number(m[1]), mb);
		if (m[2] === "fseventsd") fseventsdMb = Math.round(mb);
	}
	return { byPid, fseventsdMb };
}

/** One `top` sample, without blocking the readings: its text, or null when it fails. */
export function readTop() {
	return new Promise((done) => {
		execFile("top", ["-l", "1", "-stats", "pid,command,mem"], { encoding: "utf8", timeout: 20_000, maxBuffer: 16 * 1024 * 1024 }, (err, out) => done(err ? null : out));
	});
}

/** A process's memory in MB as macOS counts it (`memMb`, from `top`) when read, else its resident size. */
export const realMb = (p) => p.memMb ?? (p.rssKb ?? 0) / 1024;

/**
 * Gives each process its `memMb` from one `top` reading (`text`); a process `top` did not list keeps its resident size.
 * Returns the same list, so every ranking and log line after it uses the real size.
 */
export function withRealMemory(processes, text) {
	if (!Array.isArray(processes) || typeof text !== "string") return processes;
	const { byPid } = memoryReading(text);
	for (const p of processes) if (byPid.has(p.pid)) p.memMb = byPid.get(p.pid);
	return processes;
}
