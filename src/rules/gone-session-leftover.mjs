/**
 * src/rules/gone-session-leftover.mjs — what a gone agent session left running: a process tree started through the
 * session's own shell (its command sources the session's shell snapshot or writes the session's working-folder file),
 * or one that runs from the session's scratch folder, whose parent, the session, is gone. Nothing will read its
 * output again. Only the root of each tree is a candidate; the tree goes with it.
 */

import { platform } from "../platform/index.mjs";
import { roots } from "../shapes.mjs";

// The session's shell: it sources a snapshot of the person's shell, and writes its working folder to a temp file.
const SESSION_SHELL = /\/\.claude\/shell-snapshots\/|\/claude-[0-9a-f]{4,}-cwd(?:\s|$)/;

/** True when `command` was started by an agent session's shell or runs from its scratch folder under `scratchRoot`. */
export function sessionShaped(command, scratchRoot) {
	if (typeof command !== "string") return false;
	return SESSION_SHELL.test(command) || (!!scratchRoot && command.includes(`${scratchRoot}/`));
}

export default {
	name: "gone-session-leftover",
	about: "a process tree a gone agent session started through its shell or from its scratch folder",
	subject: "process",
	owner: "parent",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { graceMinutes: 2 },
	find({ processes, scratchRoot = platform?.scratchRoot?.() }) {
		return roots(processes.filter((p) => sessionShaped(p.command, scratchRoot)));
	},
	idle({ started, now }, { graceMinutes }) {
		return now - started >= graceMinutes * 60_000 ? null : `started less than ${graceMinutes} minutes ago`;
	},
};
