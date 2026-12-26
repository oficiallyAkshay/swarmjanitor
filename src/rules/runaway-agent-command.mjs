/**
 * src/rules/runaway-agent-command.mjs — one runaway command of an agent session, ended when memory is critical. Everything
 * under an open agent session is kept otherwise; this is the one narrow case. All of these must hold, and any one missing
 * keeps the command:
 *   - memory has been critical for `criticalSeconds` without a break (`look.criticalSince`, src/spells.mjs);
 *   - the command with everything it started holds over `sharePercent` of the Mac's memory by the real count (the memory
 *     macOS counts, compressed included: src/memreader.mjs);
 *   - an agent's shell started it: its parent is a shell whose parent is an agent session;
 *   - it is not the agent, the engine, an app, a service (a launchd job) or a tool server;
 *   - the check for unsaved work passes for the folder it runs in (src/judge.mjs workSaved).
 * Only that command is ended, with a normal stop first (src/act.mjs); the agent and its other commands stay, and the
 * agent sees its command end. The reason in the log names the size.
 */

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { totalmem } from "node:os";
import { dirname } from "node:path";
import { promisify } from "node:util";
import { ruleFacts } from "../facts.mjs";
import { workSaved } from "../judge.mjs";
import { realMb } from "../memreader.mjs";
import { childMap, pidMap, subtree } from "../proc.mjs";
import { isAgent, isShell, listsOf, neverEndAny, sameProcess, toolServers } from "../virama.mjs";

const execFileP = promisify(execFile);

/** The Mac's memory in MB: the look's `totalMb` when given, else this Mac's. */
const totalOf = (look) => look.totalMb ?? totalmem() / 2 ** 20;

/** The memory of a command and everything it started, in MB by the real count. */
function treeMb(p, procs) {
	return subtree(p, childMap(procs)).filter((q) => !q.stat.startsWith("Z")).reduce((sum, q) => sum + realMb(q), 0);
}

/** The shell above `p` when an agent's shell started it, else null. */
function shellOf(p, byPid) {
	const shell = byPid.get(p.ppid);
	const agent = shell && byPid.get(shell.ppid);
	return shell && agent && isShell(shell) && isAgent(agent) && !isShell(p) && !isAgent(p) ? shell : null;
}

/** The folder of `pid` as lsof reads it, or null when it cannot be read. */
async function readCwd(pid) {
	try {
		const { stdout } = await execFileP("lsof", ["-n", "-P", "-w", "-a", "-p", String(pid), "-d", "cwd", "-F", "n"], { encoding: "utf8", timeout: 10_000 });
		return stdout.split("\n").find((l) => l.startsWith("n"))?.slice(1) ?? null;
	} catch {
		return null;
	}
}

/** The git checkout that holds `dir`, or null when none does: a folder outside one is never scanned (a command may run in the home folder). */
function checkoutOf(dir) {
	for (let at = dir; ; at = dirname(at)) {
		if (existsSync(`${at}/.git`)) return at;
		if (dirname(at) === at) return null;
	}
}

const runaway = (it) => {
	const procs = it.look.procs;
	const total = totalOf(it.look);
	// The list's own process: the item carries the whole size as its memory, and the tree is summed again here.
	return { mb: treeMb(pidMap(procs).get(it.pid) ?? it, procs), total };
};

/**
 * The commands an agent's shell started that, with everything they started, hold over `sharePercent` of the Mac's memory
 * (`totalMb` MB). The same finding the rule's `find` gives once memory has been critical long enough; the memory-spell line
 * (src/spells.mjs, `heavy`) asks it of every pass of a spell.
 */
export function heavyCommands(procs, sharePercent, totalMb) {
	const byPid = pidMap(procs);
	const servers = new Set(toolServers(procs).map((s) => s.proc.pid));
	return procs
		.filter((p) => !servers.has(p.pid) && shellOf(p, byPid))
		.map((p) => ({ p, mb: treeMb(p, procs) }))
		.filter(({ mb }) => mb > (totalMb * sharePercent) / 100)
		.map(({ p, mb }) => ({ ...p, memMb: mb }));
}

export default {
	...ruleFacts("runaway-agent-command"),
	find(ctx, marks) {
		if (!(ctx.criticalSince != null)) return [];
		return heavyCommands(ctx.processes, marks.sharePercent, totalOf(ctx));
	},
	checks: [
		({ pid, startKey, look }) => (sameProcess(look.procs, { pid, startKey }) ? null : "the process is gone"),
		(it) => {
			const now = it.now ?? Date.now();
			const since = it.look.criticalSince;
			if (since == null) return "memory is not critical";
			return now - since >= it.marks.criticalSeconds * 1000 ? null : `memory has not been critical for ${it.marks.criticalSeconds} seconds`;
		},
		(it) => {
			const byPid = pidMap(it.look.procs);
			const shell = shellOf(it, byPid);
			if (!shell) return "no agent's shell started it";
			if (toolServers(it.look.procs).some((s) => s.proc.pid === it.pid)) return "it is a tool server";
			// The session is the protected list's own and is never signalled; the engine, an app or the user's list guard the rest.
			const why = neverEndAny([it, shell, ...subtree(it, childMap(it.look.procs))], listsOf(it.marks));
			if (why) return `never ended: ${why}`;
			// The protected list guards what is under the engine and every other entry too: only an open session's own parts are reached.
			if (it.memo.reach && it.memo.reach !== "open sessions") return `on the protected list: ${it.memo.reach}`;
			return null;
		},
		(it) => {
			const { mb, total } = runaway(it);
			const share = (mb / total) * 100;
			if (!(share > it.marks.sharePercent)) return `it holds ${Math.round(share)} percent of the memory, not over ${it.marks.sharePercent}`;
			it.found.mb = Math.round(mb);
			it.found.share = Math.round(share);
			return null;
		},
		async (it) => {
			const cwd = await (it.look.commandCwd ?? readCwd)(it.pid);
			if (typeof cwd !== "string" || !cwd) return "the folder it runs in cannot be read, so its unsaved work cannot be checked";
			// The check for unsaved work is the judge's own, run on the checkout the command works in; a folder in no checkout holds no git work.
			const checkout = checkoutOf(cwd);
			const why = checkout && (await workSaved({ path: checkout, found: it.found, memo: it.memo }));
			if (why) return `unsaved work: ${why}`;
			return {
				remove: `rule runaway-agent-command: memory has been critical for ${it.marks.criticalSeconds} seconds, and this command of an agent holds ${it.found.mb} MB, ${it.found.share} percent of the Mac's memory; ended with a normal stop first, the agent stays`,
				act: "end",
				rebuildable: false,
				waste: true,
			};
		},
	],
	idle() {
		return null;
	},
};
