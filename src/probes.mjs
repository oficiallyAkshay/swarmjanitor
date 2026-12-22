/**
 * src/probes.mjs — the small helpers every cleanup rule shares: free space,
 * folder size, the open-file list, path keys, one git call, the one check of
 * what no remote that still exists holds (plain git, no host asked), the last check before a delete and the delete itself. It imports only the platform module
 * (src/platform/), so the rule modules can share it without importing each other.
 */

import { lstatSync, readdirSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { platform, within } from "./platform/index.mjs";

// The system calls (free space, folder size, the open-file list) are the platform's.
export const { DATA_VOLUME, diskSpace, duBytes, openFilePaths } = platform;

/** True when `dir` or a folder inside it is on another device than `dev`. No link is followed. */
function holdsOtherVolume(dir, dev, lstat) {
	if (lstat(dir).dev !== dev) return true;
	return readdirSync(dir, { withFileTypes: true }).some((e) => e.isDirectory() && holdsOtherVolume(join(dir, e.name), dev, lstat));
}

/**
 * Delete one directory: refuses a symlink or non-directory, and re-checks that
 * its resolved path is still directly inside `realRoot` right before the rm.
 * A folder with a volume mounted in it stays: the rm would empty that volume.
 */
export async function removeDirectChild(path, realRoot, { lstat = lstatSync } = {}) {
	const st = lstatSync(path);
	if (st.isSymbolicLink() || !st.isDirectory()) throw new Error("not a plain directory");
	const real = realpathSync(path);
	if (dirname(real) !== realRoot) throw new Error("escapes its root");
	if (holdsOtherVolume(real, lstat(realRoot).dev, lstat)) throw new Error("holds another volume");
	await platform.removeTree(real);
}

/**
 * The last word before a delete: runs every check of `item` again
 * (`item.check()`); only a plain `true` lets it go, anything else or a throw keeps it.
 */
export async function stillGoes(item) {
	try {
		return (await item.check()) === true;
	} catch {
		return false;
	}
}

/**
 * `dir` as path.join spells it, with its separator: a name read from a folder listing, added to it, is the path
 * `join(dir, name)` gives. join normalizes the whole path again at each call: for the 50,000 folders of a temp folder
 * and the 20,000 of the history folder that was over a second of the engine's CPU in every walk.
 */
export const under = (dir) => join(dir, "x").slice(0, -1);

// Paths compared by the platform's path key: on a case-insensitive volume two spellings are one folder.
export function pathKeys(p) {
	const keys = [platform.pathKey(String(p).replace(/\/+$/, ""))];
	const real = realOf(p);
	// gone — the literal path still counts as listed
	if (real !== null) keys.push(platform.pathKey(real));
	return keys;
}

// How long a path's resolved form is reused, and the most paths held.
export const REAL_REUSE_MS = 10_000;
const REAL_MAX = 20_000;
const reals = new Map();
let realsSince = 0;
let realsTimer = null;

/**
 * `p` with its links followed (realpathSync), or null when it cannot be resolved. A resolved path is reused for
 * REAL_REUSE_MS: each owner reader asks for the keys of the same folder, a look asks for those of every session
 * record, and a pass and the clearing after it ask seconds apart, which was 3,000 resolutions and a quarter of a
 * walk's CPU. A path that did not resolve is asked again each time, so a folder made since is seen at once. The
 * paths are let go when the time is up, so none is held between walks.
 */
export function realOf(p, now = Date.now()) {
	if (now - realsSince >= REAL_REUSE_MS || reals.size >= REAL_MAX) {
		reals.clear();
		realsSince = now;
	}
	let real = reals.get(p);
	if (real !== undefined) return real;
	try {
		real = realpathSync(p);
	} catch {
		return null;
	}
	reals.set(p, real);
	realsTimer ??= setTimeout(() => {
		realsTimer = null;
		reals.clear();
	}, REAL_REUSE_MS).unref();
	return real;
}

export async function git(args, execImpl) {
	const { stdout } = await execImpl("git", args, { timeout: 60_000, maxBuffer: 64 * 1024 * 1024 });
	return String(stdout ?? "").trim();
}

/** The folder on this disk a remote's address names, or null for a host (`scheme://` or `host:path`). */
function localRemote(path, url) {
	// A Windows drive path (`C:\\repo`) is here.
	if (!url.startsWith("file://") && /^[^/]+:/.test(url) && !/^[A-Za-z]:[\\/]/.test(url)) return null;
	return url.startsWith("file://") ? fileURLToPath(url) : resolve(path, url);
}

/**
 * Commits on `revs` that no remote that still exists holds, read by plain git from this copy alone: no host is
 * asked. A remote holds what its tracking branches (`refs/remotes/<name>/`, as of the last fetch or push) hold. A
 * remote that is a folder on this disk still exists while that folder does and is not under `doomed`, a folder about
 * to be removed; a host remote exists while a tracking branch of it is left. No remote at all means every commit is
 * missing. Null when git could not say. `anyOnly` stops at the first one, so the count is 0 or 1.
 */
export async function commitsMissingFromRemote(path, execImpl, { revs = ["HEAD"], doomed = null, anyOnly = false } = {}) {
	try {
		const remotes = (await git(["-C", path, "remote"], execImpl)).split("\n").filter(Boolean);
		const shas = [];
		for (const r of remotes) {
			const dir = localRemote(path, await git(["-C", path, "remote", "get-url", r], execImpl));
			if (dir !== null) {
				let real;
				try {
					real = realpathSync(dir);
				} catch {
					continue; // the folder is gone
				}
				if (doomed && within(real, doomed)) continue;
			}
			for (const sha of (await git(["-C", path, "for-each-ref", "--format=%(objectname)", `refs/remotes/${r}/`], execImpl)).split("\n")) {
				if (/^[0-9a-f]{40,64}$/.test(sha)) shas.push(sha);
			}
		}
		const n = Number.parseInt(await git(["-C", path, "rev-list", "--count", ...(anyOnly ? ["--max-count=1"] : []), ...revs, "--not", ...shas], execImpl), 10);
		return Number.isInteger(n) && n >= 0 ? n : null;
	} catch {
		return null;
	}
}
