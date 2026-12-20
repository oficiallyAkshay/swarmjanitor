// Short, safe names for processes: never the full command line, which can hold secrets.

import { existsSync } from "node:fs";
import { basename } from "node:path";

const SHELLS = /^-?(bash|sh|zsh|fish|dash)$/;
const SCRIPT_HOSTS = /^(node|python[\d.]*|bun|deno|ruby)$/;
// Programs whose next bare words are subcommands ("npm run build", "claude plugin test").
const SUBCOMMANDS = /^(npm|pnpm|yarn|bun|npx|cargo|swift|go|make|claude|codex|uv|gradle|gradlew|docker|vitest|jest|next|vite|playwright|turbo|nx|deno|xcodebuild)$/;
const WORD = /^[a-z][a-z0-9:_-]{0,30}$/;
const FILE = /^[\w.-]{1,40}$/;

const exeCache = new Map();

/**
 * `ps` prints the command line unquoted, so a program path with a space ("Application Support")
 * splits in two. For an absolute path, take the shortest space-separated prefix that exists.
 */
export function splitExe(command, exists = existsSync) {
	const cmd = command.trim();
	if (!cmd.startsWith("/")) return cmd.split(/\s+/);
	if (exeCache.has(cmd)) return exeCache.get(cmd);
	let out = cmd.split(/\s+/);
	for (let i = cmd.indexOf(" "); i > 0; i = cmd.indexOf(" ", i + 1)) {
		const head = cmd.slice(0, i);
		if (exists(head)) {
			out = [head, ...cmd.slice(i + 1).trim().split(/\s+/)];
			break;
		}
	}
	if (exeCache.size > 5000) exeCache.clear();
	exeCache.set(cmd, out);
	return out;
}

export function label(command, exists) {
	const t = splitExe(command, exists);
	const head = basename(t[0] ?? "?");
	if (/^(node|python\d*|bash|sh|zsh|bun|deno)$/.test(head) && t[1] && !t[1].startsWith("-")) {
		return `${head} ${basename(t[1])}`;
	}
	return head;
}

/**
 * A command as a person reads it: the program, then only subcommand words, `--test`, `-m` and one file or
 * folder name. Any other flag ends the name, because its value may follow and may be a secret.
 */
export function commandName(command, exists) {
	const t = splitExe(command, exists);
	let head = basename(t[0] ?? "?");
	const out = [];
	let i = 1;
	if (SCRIPT_HOSTS.test(head) || SHELLS.test(head)) {
		for (; i < t.length; i++) {
			if (t[i] === "--test" || t[i] === "-m") out.push(t[i]);
			else if (!t[i].startsWith("-") || !t[i].includes("=")) break;
		}
		const arg = t[i];
		if (arg === undefined || arg.startsWith("-")) return [head, ...out].join(" ");
		const file = basename(arg);
		// A package's own command run through the host ("node …/node_modules/.bin/vitest run") reads as that command.
		if (!arg.includes("/node_modules/")) return [head, ...out, ...(FILE.test(file) ? [file] : [])].join(" ");
		head = file.replace(/\.[cm]?js$/, "");
		out.length = 0;
		i++;
	}
	if (SUBCOMMANDS.test(head)) for (; i < t.length && out.length < 2 && WORD.test(t[i]); i++) out.push(t[i]);
	return [head, ...out].join(" ");
}

/** The process a run is named after: the first in its tree that is not a shell. */
export function mainProc(run, exists) {
	const procs = run.procs?.length ? run.procs : [{ pid: run.rootPid, command: run.command }];
	return procs.find((p) => !SHELLS.test(basename(splitExe(p.command, exists)[0] ?? ""))) ?? procs[0];
}

/**
 * A run as "folder · command". The command is that of the first process in the tree that is not a shell, so a
 * run started through `zsh -c` reads as the tool it runs. The folder is that process's working folder; the
 * home folder, "/" or an unreadable one names nothing.
 */
export function runName(run, { cwdOf, home = process.env.HOME, exists } = {}) {
	const main = mainProc(run, exists);
	const name = commandName(main.command, exists);
	const dir = cwdOf?.([main.pid])?.get(main.pid);
	return dir && dir !== "/" && dir !== home ? `${basename(dir)} · ${name}` : name;
}
