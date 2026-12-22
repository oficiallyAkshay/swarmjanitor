/**
 * src/hooks.mjs — runs the person's scripts when the Mac turns hot or cold. The engine already holds a reading before
 * it counts (CPU over its mark for a minute, memory pressure as the kernel gives it), so a script runs on the change of
 * the engine's own verdict: nothing is counted again here. The scripts are set in `hooks.json` in the settings folder,
 * read again whenever it changes:
 *
 *   { "onHot": ["/path/script", "arg"], "onCPUHot": [...], "onRAMHot": [...],
 *     "onCold": [...], "onCPUCold": [...], "onRAMCold": [...], "scriptTimeoutSec": 60 }
 *
 * Each script is a command and its arguments, started without waiting. It sees SWARMJANITOR_EVENT (hot, cpu-hot,
 * ram-hot, cold, cpu-cold or ram-cold), SWARMJANITOR_CPU (percent) and SWARMJANITOR_PRESSURE (normal, warn or
 * critical). onHot fires when the Mac was cold and either signal turns hot; onCold when both are cold again. The first
 * reading of a life only sets the start state, so a script never runs because the engine started. Nothing runs as root.
 * A script still running at scriptTimeoutSec is ended, with every process it started.
 */

import { spawn } from "node:child_process";
import { closeSync, openSync, readFileSync, statSync } from "node:fs";
import { basename, join } from "node:path";

/** Setting name -> the event a script sees in SWARMJANITOR_EVENT. */
export const EVENTS = Object.freeze({ onHot: "hot", onCPUHot: "cpu-hot", onRAMHot: "ram-hot", onCold: "cold", onCPUCold: "cpu-cold", onRAMCold: "ram-cold" });
export const SCRIPT_KEYS = Object.freeze(Object.keys(EVENTS));
export const DEFAULT_TIMEOUT_SEC = 60;

/** The user's file of scripts, in the settings folder. */
export const hooksFile = (dir) => join(dir, "hooks.json");

/** End a whole process group; the group may have ended already. */
export function killGroup(pid) {
	try {
		process.kill(-pid, "SIGKILL");
		return true;
	} catch {
		return false;
	}
}

/**
 * Starts a command without waiting: a slow one must not stall the engine's loops. At `timeoutMs` the command and every
 * process it started are ended (it leads its own process group). `onExit` gets the exit code, or "timeout" or "error".
 * Gives false when the command could not start.
 */
export function runScript(argv, { timeoutMs = 60000, env, outFile, onExit = () => {} } = {}) {
	let out = "ignore";
	try {
		if (outFile) out = openSync(outFile, "w");
		const child = spawn(argv[0], argv.slice(1), { stdio: ["ignore", out, out], detached: true, env: env ?? process.env });
		let ended = false;
		let told = false;
		const t = setTimeout(() => {
			ended = true;
			killGroup(child.pid);
		}, timeoutMs);
		t.unref();
		const done = (code) => {
			clearTimeout(t);
			if (!told) onExit(ended ? "timeout" : code);
			told = true;
		};
		child.on("exit", (code, sig) => done(code ?? sig));
		child.on("error", () => done("error"));
		child.unref();
		return true;
	} catch {
		return false;
	} finally {
		if (typeof out === "number") closeSync(out);
	}
}

const isArgv = (v) => Array.isArray(v) && v.length > 0 && v.every((a) => typeof a === "string" && a !== "");

/**
 * The scripts in a parsed hooks file: `{ scripts: { onHot: argv, ... }, timeoutSec, refused: [why] }`. A part that
 * does not fit is named in `refused` and left out; the rest holds.
 */
export function readHooks(parsed) {
	const scripts = {};
	const refused = [];
	let timeoutSec = DEFAULT_TIMEOUT_SEC;
	if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return { scripts, timeoutSec, refused: ["hooks.json is not an object"] };
	for (const [key, value] of Object.entries(parsed)) {
		if (SCRIPT_KEYS.includes(key)) {
			if (value === null) continue;
			if (isArgv(value)) scripts[key] = value;
			else refused.push(`${key} is not a command and its arguments, e.g. ["/path/to/script"]`);
		} else if (key === "scriptTimeoutSec") {
			if (Number.isInteger(value) && value >= 1) timeoutSec = value;
			else refused.push("scriptTimeoutSec is not a whole number of seconds, 1 or more");
		} else refused.push(`no setting named ${key}`);
	}
	return { scripts, timeoutSec, refused };
}

/**
 * Returns `observe(reading)`, called with each fast-loop verdict reading `{ memHot, cpuHot, cpuPct?, pressure? }`; it
 * returns the events that fired. `settings()` gives `{ scripts, timeoutSec }` (read again at each call, so the file
 * counts live); `run` starts a script (`runScript`'s shape).
 */
export function createHooks({ settings, run = runScript, log = () => {}, env = process.env, getuid = () => process.getuid() }) {
	let hot = null;
	let cpu = null;
	let ram = null;

	function fire(key, reading) {
		const { scripts, timeoutSec } = settings();
		const argv = scripts[key];
		if (!argv) return;
		const event = EVENTS[key];
		const tool = basename(argv[0]);
		if (getuid() === 0) return log({ script: { event, tool, result: "refused: root" } });
		const ok = run(argv, {
			timeoutMs: timeoutSec * 1000,
			env: { ...env, SWARMJANITOR_EVENT: event, SWARMJANITOR_CPU: String(Math.round(reading.cpuPct ?? 0)), SWARMJANITOR_PRESSURE: String(reading.pressure ?? "") },
			onExit: (r) => log({ script: { event, tool, result: r === "timeout" ? `ended at ${timeoutSec} s` : r === 0 ? "done" : `failed: ${r}` } }),
		});
		log({ script: { event, tool, result: ok ? "started" : "failed to start" } });
	}

	return function observe(reading) {
		const cpuHot = reading.cpuHot === true;
		const ramHot = reading.memHot === true;
		// The first reading of a life only sets the start state.
		if (hot === null) {
			cpu = cpuHot;
			ram = ramHot;
			hot = cpuHot || ramHot;
			return [];
		}
		const fired = [];
		if (cpuHot !== cpu) fired.push(cpuHot ? "onCPUHot" : "onCPUCold");
		if (ramHot !== ram) fired.push(ramHot ? "onRAMHot" : "onRAMCold");
		const isHot = cpuHot || ramHot;
		if (!hot && isHot) fired.push("onHot");
		if (hot && !isHot) fired.push("onCold");
		[cpu, ram, hot] = [cpuHot, ramHot, isHot];
		for (const k of fired) fire(k, reading);
		return fired.map((k) => EVENTS[k]);
	};
}

/**
 * The settings of `file`, read again only when it changed (one stat). A missing file is no scripts; one that cannot be
 * read as JSON keeps the last good settings and is named once in `log`.
 */
export function hooksSettings(file, { log = () => {} } = {}) {
	let stamp;
	let current = { scripts: {}, timeoutSec: DEFAULT_TIMEOUT_SEC, refused: [] };
	return () => {
		let st = null;
		try {
			st = statSync(file);
		} catch {}
		const now = st ? `${st.mtimeMs}:${st.size}:${st.ino}` : "none";
		if (now === stamp) return current;
		stamp = now;
		if (!st) return (current = { scripts: {}, timeoutSec: DEFAULT_TIMEOUT_SEC, refused: [] });
		try {
			current = readHooks(JSON.parse(readFileSync(file, "utf8")));
		} catch (e) {
			log({ hooks: { refused: [`not read, the last good settings hold: ${e.message}`] } });
			return current;
		}
		if (current.refused.length) log({ hooks: { refused: current.refused } });
		return current;
	};
}
