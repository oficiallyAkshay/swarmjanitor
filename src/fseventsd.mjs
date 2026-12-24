// macOS's file-event service (fseventsd) can grow to gigabytes, mostly as compressed memory. The guard reads what it
// holds, saves the log lines that name the program making it grow, then restarts it through the Swarm Janitor Mac
// app's named, removable helper (mac/Sources/SpotlightHelper), the same one that keeps code folders out of Spotlight.
// With no app, or with its helper off, it tries the old one-command rule once (`sudo -n`, which never asks for a
// password), and that works only on a Mac that already holds the rule. launchd starts fseventsd again (KeepAlive in
// com.apple.fseventsd.plist). Swarm Janitor never writes, changes or asks for a sudo rule. Copied from Virama (MIT).

import { appendFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { judgeService } from "./judge.mjs";
import { appProgram, findApp, HELPER_OFF } from "./spotlight.mjs";

/** `<app program> --fseventsd-restart`: the app asks its helper to restart fseventsd; with the helper off it exits HELPER_OFF. */
export const RESTART_FLAG = "--fseventsd-restart";
/** The restart command, or null where the Mac app is not installed. */
export const restartCommand = (home) => {
	const app = findApp({ home });
	return app ? Object.freeze([appProgram(app), RESTART_FLAG]) : null;
};
/** The old one-command rule: it works only where the rule is already there, and fails at once where it is not. */
export const LEGACY_RESTART = Object.freeze(["sudo", "-n", "/usr/bin/killall", "fseventsd"]);
export const LOG_SHOW = Object.freeze(["log", "show", "--last", "1h", "--style", "compact", "--predicate", 'process == "fseventsd"']);
const CLIENT_LINE = /failed to send|SLOWDOWN|too many clients/i;

/**
 * sample(mb) takes the guard's one `top` reading a minute (memreader.mjs), so `top` never runs twice for it.
 * readMb() reads it once more, a minute after a restart. state() is what the guard reads back.
 */
export function createFseventsd(cfg, { sys, log, readMb, judge = judgeService, restartCommand: command = () => null, now = () => Date.now(), later = (fn, ms) => setTimeout(fn, ms).unref() }) {
	const dir = dirname(cfg.logPath);
	const statePath = join(dir, "fseventsd.json"); // the last restart, so an engine restart cannot shorten the gap
	const rawLog = join(dir, "fseventsd-log.txt");
	const savedPath = join(dir, "fseventsd-clients.log");
	mkdirSync(dir, { recursive: true });
	let mb = null;
	let saved = false; // the log lines of this crossing are saved
	let lastRestartAt = null;
	let named = false; // the missing helper is named once for each crossing
	try {
		lastRestartAt = JSON.parse(readFileSync(statePath, "utf8")).lastRestartAt ?? null;
	} catch {}

	const text = (path) => {
		try {
			return readFileSync(path, "utf8");
		} catch {
			return "";
		}
	};

	function saveLog(before, then) {
		sys.run(LOG_SHOW, {
			timeoutMs: 60_000,
			outFile: rawLog,
			onExit: () => {
				const kept = text(rawLog).split("\n").filter((l) => CLIENT_LINE.test(l));
				rmSync(rawLog, { force: true });
				appendFileSync(savedPath, `--- ${new Date(now()).toISOString()} fseventsd ${before} MB\n${kept.map((l) => `${l}\n`).join("")}`);
				log({ action: "fseventsd-log", result: "saved", mb: before, lines: kept.length, file: savedPath });
				then();
			},
		});
	}

	/** The one judge decides first: a keep, or a judge that cannot answer, stops the restart. It may answer at once or later. */
	function restart(before) {
		if (cfg.dryRun) return restartNow(before);
		const go = (v) => {
			if (v?.remove && !v.keep) return restartNow(before);
			log({ action: "fseventsd-restart", result: `kept: ${v?.keep ?? "the judge could not answer"}`, beforeMb: before, limitMb: cfg.fseventsdRestartMb });
		};
		let said;
		try {
			said = judge({ label: "fseventsd", command: "/usr/libexec/fseventsd" });
		} catch {
			return go(null);
		}
		if (typeof said?.then === "function") said.then(go, () => go(null));
		else go(said);
	}

	function restartNow(before) {
		if (cfg.dryRun) return log({ action: "fseventsd-restart", result: "dry-run", beforeMb: before, limitMb: cfg.fseventsdRestartMb });
		writeFileSync(statePath, `${JSON.stringify({ lastRestartAt })}\n`);
		const noHelper = () => {
			if (!named) log({ action: "fseventsd-restart", result: "no helper and no sudo rule: install the Swarm Janitor Mac app and turn its helper on", beforeMb: before, limitMb: cfg.fseventsdRestartMb });
			named = true;
		};
		const restarted = () =>
			later(async () => {
				const after = await readMb().catch(() => null);
				mb = after;
				log({ action: "fseventsd-restart", result: "restarted", beforeMb: before, afterMb: after, limitMb: cfg.fseventsdRestartMb });
			}, 60_000);
		// With no app, or its helper off: the old command, once. Where it fails, the fault is named once for the crossing.
		const legacy = () => {
			const ok = sys.run(LEGACY_RESTART, { timeoutMs: 30_000, onExit: (code) => (code === 0 ? restarted() : noHelper()) });
			if (!ok) noHelper();
		};
		const argv = command();
		if (!argv) return legacy();
		const ok = sys.run(argv, {
			timeoutMs: 30_000,
			onExit: (code) => {
				if (code === HELPER_OFF) return legacy();
				// A failure is logged once; the gap holds the next try.
				if (code !== 0) return log({ action: "fseventsd-restart", result: `failed: ${code}`, beforeMb: before, limitMb: cfg.fseventsdRestartMb });
				restarted();
			},
		});
		if (!ok) log({ action: "fseventsd-restart", result: "failed to start", beforeMb: before });
	}

	function act(v) {
		const save = v >= cfg.fseventsdLogMb && !saved;
		if (v < cfg.fseventsdLogMb) saved = false;
		if (v < cfg.fseventsdRestartMb) named = false;
		const due = cfg.fseventsdRestart && v >= cfg.fseventsdRestartMb && (lastRestartAt === null || now() - lastRestartAt >= cfg.fseventsdRestartMinGapSec * 1000);
		if (due) lastRestartAt = now();
		// The cause is saved first, then the restart runs.
		if (save) {
			saved = true;
			saveLog(v, () => due && restart(v));
		} else if (due) restart(v);
	}

	return {
		/** fseventsd's memory in MB from the minute's reading, or null when it is not listed or the reading failed. */
		sample(v) {
			mb = v;
			if (v !== null) act(v);
		},
		// A dry run's would-be restart is not a restart.
		state: () => ({ mb, limitMb: cfg.fseventsdRestart ? cfg.fseventsdRestartMb : null, lastRestartAt: cfg.dryRun || lastRestartAt === null ? null : new Date(lastRestartAt).toISOString() }),
	};
}
