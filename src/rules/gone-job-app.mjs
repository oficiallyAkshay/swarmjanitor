/**
 * src/rules/gone-job-app.mjs — an app left running from a board job's folder: a process whose program (or, for a
 * script host, whose script) sits inside a board's run worktrees, once the run that owns that folder is over. A proof
 * app a job built and started keeps a core busy for nothing after its job ends. A live run keeps it; a folder no run
 * names, an unreadable board, or no board set keeps it too. Only the root of each tree is a candidate.
 */

import { isAbsolute } from "node:path";
import { boardOwner } from "../owners/board.mjs";
import { splitExe } from "../names.mjs";
import { isScriptHost, roots } from "../shapes.mjs";
import { pathKeys } from "../probes.mjs";
import { isInside } from "../platform/index.mjs";

/** The file a process runs from: its program, or the script a script host runs. Null when it is not a path. */
export function runsFrom(command) {
	if (typeof command !== "string" || !command.trim()) return null;
	const [exe, next] = splitExe(command);
	const file = isScriptHost(command) ? next : exe;
	return typeof file === "string" && isAbsolute(file) ? file : null;
}

/** True when `file` sits inside the run worktrees of one of `boards`. */
export function inJobFolder(file, boards = []) {
	if (!file) return false;
	const keys = pathKeys(file);
	return boards.some(({ worktrees }) => pathKeys(worktrees).some((root) => keys.some((k) => k !== root && isInside(k, root))));
}

/** Keeps an app whose run is live or unknown: only a run the board marks over lets it go. */
function runIsOver({ ranFrom, boards }) {
	if (!boards?.length) return "no board is set, so a live board run cannot be ruled out";
	try {
		const [said, why] = [boardOwner({ boards })({ path: ranFrom })].flat();
		if (said === "yes") return null;
		return said === "no" ? why : "no board run names its folder";
	} catch {
		return "board records unreadable";
	}
}

export default {
	name: "gone-job-app",
	about: "a process running from a board job's folder whose board run is over",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { graceMinutes: 2 },
	find({ processes, boards = [] }) {
		if (!boards.length) return [];
		const found = processes.map((p) => ({ ...p, ranFrom: runsFrom(p.command), boards })).filter((p) => inJobFolder(p.ranFrom, boards));
		return roots(found);
	},
	checks: [runIsOver],
	idle({ started, now }, { graceMinutes }) {
		return now - started >= graceMinutes * 60_000 ? null : `started less than ${graceMinutes} minutes ago`;
	},
};
