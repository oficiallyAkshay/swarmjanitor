/**
 * src/owners/process.mjs — who owns a process, from one process list alone (no
 * record is read, so a record reader that fails never blocks memory relief).
 * An item is `{ pid, sessionPid? }`: `sessionPid` is the session process a rule
 * knows it ran under (a headless session's pid, a board run's job).
 *
 *   yes       its session process is gone, or its parent is gone (the system
 *             took it over: parent pid 1, or a parent not in the list)
 *   no        its parent process runs
 *   not mine  the process is not in the list (it vanished: never over)
 *
 * The system also starts its own services with parent pid 1: a rule hands this
 * reader only processes the system never starts (a headless browser, a test
 * runner). A tree goes from its root: a child of an orphan is kept by its parent.
 * No list throws, which keeps every process.
 */

import { pidMap } from "../proc.mjs";

export function processOwner({ procs }) {
	if (!Array.isArray(procs)) throw new Error("no process list");
	const byPid = pidMap(procs);
	return (item) => {
		const p = byPid.get(item.pid);
		if (!p) return "not mine";
		if (item.sessionPid != null && !byPid.has(item.sessionPid)) return ["yes", "its session process is gone"];
		if (p.ppid <= 1 || !byPid.has(p.ppid)) return ["yes", "its parent process is gone"];
		return ["no", "its parent process runs"];
	};
}
