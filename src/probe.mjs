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
 * `onExit` is called once if the probe ends while the engine still wants it.
 */
export function startProbe(bin, { spawnImpl = spawn, onExit = () => {}, replyMs = REPLY_MS } = {}) {
	const child = spawnImpl(bin, [], { stdio: ["pipe", "pipe", "ignore"] });
	let level = null;
	let gone = false;
	let stopping = false;
	const waiting = [];
	let rest = "";
	const settle = (value) => {
		const w = waiting.shift();
		if (!w) return;
		clearTimeout(w.timer);
		w.done(value);
	};
	child.stdout.setEncoding("utf8");
	child.stdout.on("data", (chunk) => {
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
			else if (msg.self) settle(msg.self.cpuMs ?? null);
		}
	});
	const end = () => {
		if (gone) return;
		gone = true;
		level = null;
		while (waiting.length) settle(null);
		if (!stopping) onExit();
	};
	child.on("exit", end);
	child.on("error", end);
	child.stdin.on("error", () => {});
	// The probe answers in the order it is asked, so one queue serves both requests.
	const ask = (line) => {
		if (gone) return Promise.resolve(null);
		return new Promise((done) => {
			// A late reply after a timeout would answer the next request: the probe is treated as gone.
			const timer = setTimeout(() => {
				child.kill();
				end();
			}, replyMs);
			waiting.push({ done, timer });
			child.stdin.write(`${line}\n`);
		});
	};
	return {
		pid: child.pid,
		pressure: () => level,
		processes: () => ask("procs"),
		cpuMs: () => ask("self"),
		stop() {
			stopping = true;
			child.stdin.end();
			child.kill();
		},
	};
}
