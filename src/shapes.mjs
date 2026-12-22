/**
 * src/shapes.mjs — what the process rules (src/rules/) share: the shape of a command line, the root of a matched
 * tree, how long something stayed quiet across process lists, and the ports a candidate listens on. Nothing here
 * names a product; a rule describes its kind by shape.
 */

import { execFile } from "node:child_process";
import { basename } from "node:path";
import { splitExe } from "./names.mjs";
import { platform } from "./platform/index.mjs";

/** The program's own name: the last path part of the command's first word. */
export const programOf = (command) => basename(splitExe(String(command ?? ""))[0] ?? "");

/** A program that runs a script it is handed (node, python, ...): the script, not the host, is the shape. */
export const isScriptHost = (command) => /^(?:node|bun|deno|python[\d.]*|ruby)$/.test(programOf(command));

/** The key of one process: its id and start time, so a reused id is a new process. */
export const procKey = (p) => `${p.pid}@${p.startKey ?? p.started}`;

/** The processes in `found` whose parent is not also in `found`: the root of each matched tree. */
export function roots(found) {
	const pids = new Set(found.map((p) => p.pid));
	return found.filter((p) => !pids.has(p.ppid));
}

/**
 * How long each thing stayed quiet, kept across process lists. `quiet(key, now, value, moved)` gives the
 * milliseconds since `key` was first seen or since `moved(lastValue, value)` last said it was active (each call
 * keeps `value` as the next call's last value, so activity is read between two lists, not summed); `sweep(keys)`
 * forgets what is no longer there. A restart of the engine counts as activity, so nothing goes as idle before its
 * mark has passed under one engine.
 */
export function createQuiet() {
	const last = new Map();
	return {
		quiet(key, now, value, moved = () => false) {
			const seen = last.get(key);
			const at = !seen || moved(seen.value, value) ? now : seen.at;
			last.set(key, { at, value });
			return now - at;
		},
		sweep(keys) {
			const live = new Set(keys);
			for (const k of last.keys()) if (!live.has(k)) last.delete(k);
		},
	};
}

/**
 * The TCP ports of process `pid` from one lsof call on it alone: `{ listening, connected }`, or null when lsof could
 * not be read. A name with `->` is a live connection; one without is a port it listens on.
 */
export function tcpOf(pid, { execImpl = execFile } = {}) {
	return new Promise((done) => {
		execImpl(platform.LSOF_BIN, ["-a", "-n", "-P", "-w", "-p", String(pid), "-iTCP", "-F", "n"], { encoding: "utf8", timeout: 10_000 }, (err, out) => {
			// lsof exits 1 with no output when the process holds no TCP socket.
			if (err && (err.code !== 1 || out)) return done(null);
			const names = String(out ?? "")
				.split("\n")
				.filter((l) => l.startsWith("n"))
				.map((l) => l.slice(1));
			done({ listening: names.filter((n) => !n.includes("->")).length, connected: names.filter((n) => n.includes("->")).length });
		});
	});
}
