/**
 * src/worktree-liveness.mjs — "is any live process standing inside this
 * worktree?", asked the one way that sees every session, harness, and shell.
 *
 * WHY THIS EXISTS. A worktree lock is a signal a session has to remember to
 * set; a Claude app session never sets one, and a merged-branch prune has
 * deleted a live session's worktree that way. The kernel already knows which
 * processes have their working directory inside a folder; asking it needs no
 * cooperation from the session. Every deleter checks this before the delete.
 *
 * FAIL CLOSED. The working-folder list failing, timing out, or exiting
 * non-zero returns `null` ("could not verify"), and every caller treats `null`
 * exactly like "in use" — an instrument failure is never permission to delete.
 * The list itself comes from the platform module (src/platform/).
 */

import { realpathSync } from "node:fs";
import { platform, within } from "./platform/index.mjs";

export const { LSOF_BIN, parseLsofCwds, liveCwds } = platform;

/**
 * Pure: `true` when any cwd is `dir` or inside it, `false` when none is,
 * `null` when the cwd list itself is unknown or a process that could not be
 * read may be inside. Compares against both the path
 * as given and its resolved form, since the list holds resolved paths.
 */
export function dirHasLiveCwd(cwds, dir, { realpathImpl = realpathSync } = {}) {
	if (!Array.isArray(cwds)) return null;
	// A process whose working folder could not be read may be inside.
	if (cwds.unreadableMayBeIn?.(dir)) return null;
	const roots = new Set([dir.replace(/[\\/]+$/, "")]);
	try {
		roots.add(realpathImpl(dir).replace(/[\\/]+$/, ""));
	} catch {
		// the folder is gone or unreadable — the literal path is still checked
	}
	for (const cwd of cwds) {
		for (const root of roots) {
			if (within(cwd, root)) return true;
		}
	}
	return false;
}
