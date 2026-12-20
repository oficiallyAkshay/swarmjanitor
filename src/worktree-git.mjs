/**
 * src/worktree-git.mjs — porcelain parsing of `git worktree list`. Node
 * built-ins only, so a script run from a session copy with no
 * installed packages (the session-start leftovers cleanup) can import it.
 */

import { sep } from "node:path";

/**
 * Parse `git worktree list --porcelain` into records. Pure — no I/O — so the
 * shape can be pinned against real git output without a subprocess.
 * @param {string} text
 * @returns {Array<{path:string, headSha:string|null, branch:string|null, detached:boolean, prunable:boolean, locked:boolean}>}
 */
// git on Windows writes `C:/a/b`; the rest of the tool, and Node, write `C:\\a\\b`.
const nativePath = (p, windows = sep === "\\") => (windows ? p.replaceAll("/", "\\") : p);

export function parseWorktreePorcelain(text) {
	const records = [];
	let cur = null;
	for (const rawLine of String(text ?? "").split("\n")) {
		const line = rawLine.trimEnd();
		if (line.startsWith("worktree ")) {
			if (cur) records.push(cur);
			cur = { path: nativePath(line.slice("worktree ".length)), headSha: null, branch: null, detached: false, prunable: false, locked: false };
		} else if (!cur) {
			// Preamble before the first `worktree ` line — nothing to attach it to.
		} else if (line.startsWith("HEAD ")) {
			cur.headSha = line.slice("HEAD ".length);
		} else if (line.startsWith("branch ")) {
			cur.branch = line.slice("branch refs/heads/".length);
		} else if (line === "detached") {
			cur.detached = true;
		} else if (line.startsWith("prunable")) {
			cur.prunable = true;
		} else if (line === "locked" || line.startsWith("locked ")) {
			cur.locked = true;
		}
	}
	if (cur) records.push(cur);
	return records;
}

