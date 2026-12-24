/**
 * src/heat.mjs — CPU heat: what the bulk-work rules must never touch (`listenerPids`, `serves`), and one line per
 * CPU-hot spell. Slowing and pausing bulk work is the rules' (src/rules/lower-bulk-work.mjs, pause-bulk-work.mjs),
 * judged by the one judge; nothing here acts on a process.
 *
 *   spell line  a spell starts when CPU stays over 80 percent for 1 minute (src/engine.mjs) and ends at the first
 *               reading back under: `{ cpuSpell: { start, end, lengthMs, slowed, paused, handStep } }`, its start the
 *               moment CPU went over, the names slowed and paused in it, and the hand step asked (the stays-hot alert,
 *               src/report.mjs) or null. High CPU never starts the slow loop.
 */

import { execFile } from "node:child_process";
import { label } from "./names.mjs";
import { platform } from "./platform/index.mjs";
import { protectedBy } from "./protected.mjs";

// busyForMs: how long a process must stay over busyPct, reading after reading, before it is bulk work.
export const HEAT = { busyPct: 20, busyForMs: 60_000, pauseAfterMs: 120_000 };

/**
 * The pids that listen on a TCP port or a local socket, from two lsof calls: a program that does so serves other
 * programs. An empty set when lsof cannot be read.
 */
export async function listenerPids({ execImpl = execFile } = {}) {
	const run = (args) =>
		new Promise((done) => execImpl(platform.LSOF_BIN, args, { encoding: "utf8", timeout: 20_000, killSignal: "SIGKILL", maxBuffer: 64 * 1024 * 1024 }, (err, out) => done(err && (err.code !== 1 || out) ? "" : String(out ?? ""))));
	const [tcp, local] = await Promise.all([run(["-n", "-P", "-w", "-iTCP", "-sTCP:LISTEN", "-F", "p"]), run(["-n", "-P", "-w", "-U", "-F", "pn"])]);
	const pids = new Set();
	for (const line of tcp.split("\n")) if (line.startsWith("p")) pids.add(Number(line.slice(1)));
	let pid = null;
	for (const line of local.split("\n")) {
		if (line.startsWith("p")) pid = Number(line.slice(1));
		// A socket with a path of its own and no peer is one it listens on (a connected end shows `->`).
		else if (line.startsWith("n/") && !line.includes("->") && pid) pids.add(pid);
	}
	pids.delete(NaN);
	return pids;
}

/**
 * True when process `p` serves other programs and is never slowed or paused: it listens on a port or a local socket
 * (`listening`, the pids from listenerPids), or it is a direct child of an open app. Its own busy children are not covered.
 */
export function serves(p, byPid, listening, protectedList) {
	if (listening?.has(p.pid)) return true;
	const parent = byPid.get(p.ppid);
	return Boolean(parent && parent.pid > 1 && protectedBy(parent, [], protectedList) === "apps");
}

/**
 * The spell line. `tick({ hot, since })` once a second with the engine's CPU state (`cpuHot`, `cpuOverSince`);
 * `acted(item)` for each slow or pause in the spell; `handStep(what)` when a person is asked to act. Logs one
 * `cpuSpell` line when the spell ends.
 */
export function cpuSpells({ now = Date.now, log = () => {} } = {}) {
	let spell = null;
	return {
		tick({ hot, since }) {
			if (hot && !spell) spell = { start: since ?? now(), slowed: [], paused: [], handStep: null };
			else if (!hot && spell) {
				const end = now();
				log({ cpuSpell: { start: new Date(spell.start).toISOString(), end: new Date(end).toISOString(), lengthMs: end - spell.start, slowed: spell.slowed, paused: spell.paused, handStep: spell.handStep } });
				spell = null;
			}
		},
		acted(item) {
			if (!spell) return;
			const list = item.act === "pause" ? spell.paused : item.act === "slow" ? spell.slowed : null;
			const name = `${label(item.command ?? "")} (${item.pid})`;
			if (list && !list.includes(name)) list.push(name);
		},
		handStep(what) {
			if (spell) spell.handStep ??= what;
		},
		/** When the spell in progress started, or null. */
		since: () => spell?.start ?? null,
	};
}
