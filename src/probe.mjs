/**
 * src/probe.mjs — the engine's kernel reader. Node cannot read the kernel's memory pressure level or the process
 * list without starting a program, so the engine starts `swarmjanitor-probe` (mac/Sources/Probe) once, at its own
 * start, and keeps it: the probe writes the pressure level when it changes and answers each process-list request.
 * The fast loop then reads both from here and starts no program. The probe also answers the engine's own CPU time
 * (the self line): the engine's, its reaped programs' and the probe's, read by the kernel, not by a program.
 */

import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** The kernel's levels (kern.memorystatus_vm_pressure_level) by name. */
const LEVELS = { 1: "normal", 2: "warn", 4: "critical" };
const REPLY_MS = 10_000;
/** A probe that ends is started again; more than `max` ends within `withinMs` and the engine is told instead. */
export const RESTARTS = { max: 3, withinMs: 60_000 };

/** The probe program: SWARMJANITOR_PROBE, else the one built in mac/.build (release first); null when none is there. */
export function probePath(env = process.env, exists = existsSync) {
	if (env.SWARMJANITOR_PROBE) return exists(env.SWARMJANITOR_PROBE) ? env.SWARMJANITOR_PROBE : null;
	for (const kind of ["release", "debug"]) {
		const p = fileURLToPath(new URL(`../mac/.build/${kind}/swarmjanitor-probe`, import.meta.url));
		if (exists(p)) return p;
	}
	return null;
}

/** A probe record in the shape `parsePs` gives (src/proc.mjs), with `cpuMs` (CPU time so far) in place of a percent. */
const asProc = (p) => ({ pid: p.pid, ppid: p.ppid, uid: p.uid, stat: p.stopped ? "T" : "R", cpuMs: p.cpuMs, rssKb: p.rssKb, started: Math.round(p.startMs), startKey: String(Math.round(p.startMs)), command: p.command });

/**
 * Starts the probe once. `pressure()` is the last level it wrote ("normal", "warn", "critical") or null when
 * unknown; `processes()` asks for one process list and resolves to it, or to null when the probe is gone or slow;
 * `cpuMs()` likewise resolves to the CPU time of the engine, its reaped programs and the probe, in milliseconds.
 * `onExit(reason)` is called once if the probe ends while the engine still wants it; the reason is error-shaped for
 * `errorClass`: `{ name: "Exited", exit, signal }` (it ended by itself or by a signal), `{ name: "TimeoutError" }`
 * (it did not answer and was ended here) or `{ name: "Error", code }` (it could not be started or reached).
 */
export function startProbe(bin, { spawnImpl = spawn, onExit = () => {}, replyMs = REPLY_MS } = {}) {
	const child = spawnImpl(bin, [], { stdio: ["pipe", "pipe", "ignore"] });
	let level = null;
	let gone = false;
	let stopping = false;
	const waiting = [];
	let rest = "";
	// How many pieces the probe has written so far: a new piece shows that it is answering.
	let heard = 0;
	// The probe's own resident memory in KB, as of its last self reply.
	let rssKb = 0;
	// The physical footprint (KB) of the engine, of this probe and of the programs the engine has running, as of the last self reply; null until a reply holds them.
	let footprint = null;
	const settle = (value) => {
		const w = waiting.shift();
		if (!w) return;
		clearTimeout(w.timer);
		clearImmediate(w.turn);
		w.done(value);
	};
	child.stdout.setEncoding("utf8");
	child.stdout.on("data", (chunk) => {
		heard++;
		const lines = (rest + chunk).split("\n");
		rest = lines.pop();
		for (const line of lines) {
			let msg;
			try {
				msg = JSON.parse(line);
			} catch {
				continue;
			}
			if ("pressure" in msg) level = LEVELS[msg.pressure] ?? null;
			if (Array.isArray(msg.procs)) settle(msg.procs.map(asProc));
			else if (msg.self) {
				if (Number.isFinite(msg.self.rssKb)) rssKb = msg.self.rssKb;
				const { engineKb, footprintKb, programsKb } = msg.self;
				if ([engineKb, footprintKb, programsKb].every(Number.isFinite)) footprint = { engineMb: engineKb / 1024, probeMb: footprintKb / 1024, programsMb: programsKb / 1024 };
				settle(msg.self.cpuMs ?? null);
			}
		}
	});
	const end = (reason) => {
		if (gone) return;
		gone = true;
		level = null;
		while (waiting.length) settle(null);
		if (!stopping) onExit(reason);
	};
	child.on("exit", (exit, signal) => end({ name: "Exited", exit, signal }));
	child.on("error", (e) => end({ name: "Error", code: e?.code }));
	child.stdin.on("error", () => {});
	// The probe answers in the order it is asked, so one queue serves both requests.
	const ask = (line) => {
		if (gone) return Promise.resolve(null);
		return new Promise((done) => {
			const w = { done, timer: null, turn: null };
			// A late reply after a timeout would answer the next request: the probe is treated as gone. But when the
			// engine itself stood still (a long pass, a hot Mac), the timer is due before the reply that waits in the
			// pipe is read. So a due timer first lets the pipe be read once, and waits again if the probe had written.
			const wait = () => {
				w.timer = setTimeout(() => {
					const before = heard;
					w.turn = setImmediate(() => {
						if (heard !== before) return wait();
						child.kill();
						end({ name: "TimeoutError" });
					});
				}, replyMs);
			};
			wait();
			waiting.push(w);
			child.stdin.write(`${line}\n`);
		});
	};
	return {
		pid: child.pid,
		pressure: () => level,
		processes: () => ask("procs"),
		cpuMs: () => ask("self"),
		helperMb: () => rssKb / 1024,
		footprint: () => footprint,
		stop() {
			stopping = true;
			child.stdin.end();
			child.kill();
		},
	};
}

/**
 * The engine's probe for its whole life: `startProbe`, started again when it ends while the engine still wants it
 * (the kernel ended it under memory pressure, or it was slow to answer on a hot Mac and was treated as gone). The
 * requests the ended probe left open resolve to null, as a slow one's do, and the next ones go to the new probe.
 * `onRestart(pid, reason)` is called for each new start; `onExit(reason)` only once, when the probe ended more than
 * `marks.max` times within `marks.withinMs` and is not started again. `reason` is `startProbe`'s, of the last end.
 */
export function keepProbe(bin, { start = startProbe, onRestart = () => {}, onExit = () => {}, marks = RESTARTS, now = Date.now, ...opts } = {}) {
	const ends = [];
	let stopped = false;
	let probe = null;
	const begin = () => start(bin, { ...opts, onExit: ended });
	function ended(reason) {
		if (stopped) return;
		const at = now();
		ends.push(at);
		while (at - ends[0] > marks.withinMs) ends.shift();
		if (ends.length > marks.max) {
			stopped = true;
			return onExit(reason);
		}
		probe = begin();
		onRestart(probe.pid, reason);
	}
	probe = begin();
	return {
		get pid() {
			return probe.pid;
		},
		pressure: () => probe.pressure(),
		processes: () => probe.processes(),
		cpuMs: () => probe.cpuMs(),
		helperMb: () => probe.helperMb(),
		footprint: () => probe.footprint(),
		stop() {
			stopped = true;
			probe.stop();
		},
	};
}
