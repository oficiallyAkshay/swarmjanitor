#!/usr/bin/env node
// The swarmjanitor command. With no command it prints its version; `help` lists every command. `run` is the one background engine process
// (launchd starts it); `session-end --pid <pid>` tells the engine that a session is ending, so the slow loop runs
// once that process has exited; `metrics [on|off]` shows or sets the anonymous metrics (docs/telemetry.md); `resume`
// lifts the stop a lost canary put on removals. `report --before [--from <date>] [--to <date>]` prints Virama and Trash
// Panda's numbers for a 7-day window from their logs (src/before.mjs). `report --since <date> [--to <date>] [--json]`
// prints this Mac's numbers since the swap from the engine log, then the old tools' numbers for the 7 days before it
// (src/after.mjs). `stats [--days <n>]` prints what each rule found
// and would act on in the last days, from the history log (src/history.mjs).
// `explain <pid or folder>` prints its rule, owner, verdict and why; `preview` lists what a run would do and does
// nothing (src/explain.mjs). `services` shows what the services guard has switched off; `services restore` restores
// all of it now (src/services.mjs). `setup` moves the old tools' settings in and installs the jobs, the session hook
// and auto-update; `retire` removes Virama and Trash Panda, keeping their logs; `update [--auto]` updates the
// installed copy (src/setup.mjs). `api-standin [<socket>]` serves the examples of the engine API contract (docs/api/openapi.json)
// on a socket, with no engine (src/api-standin.mjs).
// On a system with no platform part every command prints the refusal and exits 78.

import { readFileSync } from "node:fs";
import { refusal } from "../src/platform/index.mjs";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const no = refusal();
// The one table of commands: `help` prints from it, and a test checks every dispatched command has a row.
const COMMANDS = [
	{ name: "run", usage: "run", description: "run the background engine (launchd starts it)" },
	{ name: "load-check", usage: "load-check", description: "load the engine modules and start nothing (update tries a new copy with it)" },
	{ name: "session-end", usage: "session-end --pid <pid>", description: "tell the engine a session is ending" },
	{ name: "metrics", usage: "metrics [on|off]", description: "show or set the anonymous metrics" },
	{ name: "report", usage: "report --before | --since <date>", description: "print the numbers for a window, from the logs" },
	{ name: "stats", usage: "stats [--days <n>]", description: "print what each rule found in the last days" },
	{ name: "explain", usage: "explain <pid or folder>", description: "print the rule, owner and verdict for one thing" },
	{ name: "preview", usage: "preview", description: "list what a run would do, and do nothing" },
	{ name: "services", usage: "services [restore] [--json]", description: "show or restore what the services guard switched off" },
	{ name: "api-standin", usage: "api-standin [<socket>]", description: "serve the engine API examples on a socket, with no engine" },
	{ name: "setup", usage: "setup", description: "move the old tools' settings in and install the jobs" },
	{ name: "retire", usage: "retire", description: "remove the old tools, keeping their logs" },
	{ name: "update", usage: "update [--auto]", description: "update the installed copy" },
	{ name: "resume", usage: "resume", description: "lift the stop a lost canary put on removals" },
	{ name: "help", usage: "help", description: "print this list" },
];
const [first, ...args] = process.argv.slice(2);
// --help and -h are the help command; --version prints the version on one line.
const command = first === "--help" || first === "-h" ? "help" : first;
if (no) {
	process.stderr.write(`${no.line}\n`);
	process.exitCode = no.code;
} else if (command === "run") {
	// The engine starts again in place, with the same process id, under its node options; a node with no execve, or
	// one that refuses it, runs the engine as it is.
	const { ENGINE_NODE_FLAGS } = await import("../src/engine.mjs");
	const missing = ENGINE_NODE_FLAGS.filter((f) => !process.execArgv.includes(f));
	if (missing.length && typeof process.execve === "function") {
		try {
			process.execve(process.execPath, [process.execPath, ...process.execArgv, ...missing, ...process.argv.slice(1)], process.env);
		} catch {}
	}
	const { runDaemon } = await import("../src/daemon.mjs");
	// Leaves at once: a program the engine still waits on must not keep a stopped engine alive.
	process.exit(await runDaemon());
} else if (command === "load-check") {
	// The dry start of `update`: loads the engine's modules and starts nothing; a fault exits non-zero.
	await import("../src/daemon.mjs");
	await import("../src/setup.mjs");
	process.stdout.write("loaded\n");
} else if (command === "session-end") {
	const { noteSessionEnd } = await import("../src/daemon.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const at = args.indexOf("--pid");
	const pid = at >= 0 ? Number(args[at + 1]) : process.ppid;
	if (!Number.isInteger(pid) || pid <= 0) {
		process.stderr.write("swarmjanitor: session-end needs --pid <a process id>\n");
		process.exitCode = 64;
	} else noteSessionEnd(platform.settingsDir(), pid);
} else if (command === "metrics") {
	const { metricsStatus, setMetrics } = await import("../src/metrics.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const dir = platform.settingsDir();
	if (args[0] === "on" || args[0] === "off") setMetrics(dir, args[0] === "on");
	else if (args[0] !== undefined) {
		process.stderr.write("swarmjanitor: metrics takes on, off or nothing\n");
		process.exitCode = 64;
	}
	if (!process.exitCode) process.stdout.write(`${metricsStatus(dir)}\n`);
} else if (command === "report" && args.includes("--since")) {
	const { afterNumbers, formatReport, readEngineLog, windowsOf } = await import("../src/after.mjs");
	const { beforeNumbers, readOldLogs } = await import("../src/before.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const { homedir, hostname } = await import("node:os");
	const windows = windowsOf(args);
	if (windows.error) {
		process.stderr.write(`swarmjanitor: ${windows.error}\n`);
		process.exitCode = 64;
	} else {
		const mac = hostname().replace(/\.local$/, "");
		const report = { mac, after: afterNumbers(readEngineLog(platform.settingsDir()), windows.after), before: beforeNumbers(readOldLogs(homedir()), windows.before) };
		process.stdout.write(args.includes("--json") ? `${JSON.stringify(report)}\n` : formatReport(report));
	}
} else if (command === "report") {
	const { beforeNumbers, formatBefore, readOldLogs, windowOf } = await import("../src/before.mjs");
	const { homedir } = await import("node:os");
	const window = args.includes("--before") ? windowOf(args) : { error: "report needs --since <date> (this Mac since the swap) or --before (the old tools' numbers)" };
	if (window.error) {
		process.stderr.write(`swarmjanitor: ${window.error}\n`);
		process.exitCode = 64;
	} else process.stdout.write(formatBefore(beforeNumbers(readOldLogs(homedir()), window)));
} else if (command === "stats") {
	const { formatStats, historyStats, readHistory } = await import("../src/history.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const at = args.indexOf("--days");
	const days = at >= 0 ? Number(args[at + 1]) : 7;
	if (!(days > 0)) {
		process.stderr.write("swarmjanitor: --days needs a number of days\n");
		process.exitCode = 64;
	} else process.stdout.write(formatStats(historyStats(readHistory(platform.settingsDir()), { days })));
} else if (command === "explain" || command === "preview") {
	const { engineView, explainFolder, explainProcess, formatExplain, formatPreview, preview } = await import("../src/explain.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const [what] = args;
	if (command === "explain" && !what) {
		process.stderr.write("swarmjanitor: explain needs a process id or a folder\n");
		process.exitCode = 64;
	} else {
		const { processLook, ...parts } = await engineView(platform.settingsDir());
		if (command === "preview") process.stdout.write(formatPreview(await preview(parts.view, { ...parts, processLook })));
		else if (/^\d+$/.test(what)) process.stdout.write(formatExplain(await explainProcess(Number(what), { ...parts, look: processLook })));
		else process.stdout.write(formatExplain(await explainFolder(what, parts)));
	}
} else if (command === "services") {
	const { readRecord, restoreAll } = await import("../src/services.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const dir = platform.settingsDir();
	const json = args.includes("--json");
	const word = args.filter((a) => a !== "--json")[0];
	const plural = (n, w) => `${n} ${w}${n === 1 ? "" : "s"}`;
	if (word === "restore") {
		const done = await restoreAll(dir);
		process.stdout.write(json ? `${JSON.stringify(done)}\n` : done.restored ? `Restored ${plural(done.restored, "service")}.\n` : "Nothing to restore.\n");
	} else if (word === undefined) {
		const rec = readRecord(dir);
		const n = (k) => rec?.[k]?.length ?? 0;
		process.stdout.write(
			json
				? `${JSON.stringify(rec ?? { acted: false })}\n`
				: rec
					? `The services guard has acted since ${rec.at}: ${n("off")} switched off, ${n("paused")} paused, ${n("slowed")} slowed.\n`
					: "The services guard has switched nothing off.\n",
		);
	} else {
		process.stderr.write("swarmjanitor: services takes restore or nothing\n");
		process.exitCode = 64;
	}
} else if (command === "api-standin") {
	const { createStandin } = await import("../src/api-standin.mjs");
	const { apiSocket } = await import("../src/api.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const standin = createStandin({ file: args[0] ?? apiSocket(platform.settingsDir()) });
	await standin.listen();
	process.stdout.write("serving the examples of docs/api/openapi.json\n");
	for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => standin.close().then(() => process.exit(0)));
} else if (command === "setup" || command === "retire" || command === "update") {
	const { refreshEngineJob, retire, setup, update } = await import("../src/setup.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const { homedir } = await import("node:os");
	const { fileURLToPath } = await import("node:url");
	const home = homedir();
	const scriptPath = fileURLToPath(import.meta.url);
	const { changes, problems } =
		command === "setup"
			? await setup({ home, scriptPath })
			: command === "retire"
				? await retire({ home })
				: await (async () => {
						const auto = args.includes("--auto");
						const moved = update({ dir: platform.settingsDir(), root: fileURLToPath(new URL("..", import.meta.url)), auto });
						const job = await refreshEngineJob({ home, dir: platform.settingsDir(), auto });
						return { changes: [...moved.changes, ...job.changes], problems: [...moved.problems, ...job.problems] };
					})();
	process.stdout.write(changes.length ? `${changes.join("\n")}\n` : "Nothing to change.\n");
	for (const p of problems) process.stderr.write(`swarmjanitor: ${p}\n`);
	if (problems.length) process.exitCode = 1;
} else if (command === "resume") {
	const { isHalted, resume } = await import("../src/canary.mjs");
	const { platform } = await import("../src/platform/index.mjs");
	const was = isHalted(platform.settingsDir());
	resume(platform.settingsDir());
	process.stdout.write(was ? "Removals are no longer stopped.\n" : "Removals were not stopped, so there was nothing to resume.\n");
} else if (first === "--version") {
	process.stdout.write(`swarmjanitor ${version}\n`);
} else if (command === "help") {
	const lines = [
		["run", "run the background engine (launchd starts it)"],
		["session-end --pid <pid>", "tell the engine a session is ending"],
		["metrics [on|off]", "show or set the anonymous metrics"],
		["report --before | --since <date>", "print the numbers for a window, from the logs"],
		["stats [--days <n>]", "print what each rule found in the last days"],
		["explain <pid or folder>", "print the rule, owner and verdict for one thing"],
		["preview", "list what a run would do, and do nothing"],
		["services [restore]", "show or restore what the services guard switched off"],
		["setup", "move the old tools' settings in and install the jobs"],
		["retire", "remove the old tools, keeping their logs"],
		["update [--auto]", "update the installed copy"],
		["resume", "lift the stop a lost canary put on removals"],
		["help", "print this list"],
	];
	process.stdout.write(`swarmjanitor ${version}\n\n${lines.map(([c, d]) => `  ${c.padEnd(34)} ${d}`).join("\n")}\n`);
} else if (command === undefined) {
	process.stdout.write(`swarmjanitor ${version}\nRun "swarmjanitor help" to list the commands.\n`);
} else {
	process.stderr.write(`swarmjanitor: unknown command ${command}. Run "swarmjanitor help" to list the commands.\n`);
	process.exitCode = 64;
}
