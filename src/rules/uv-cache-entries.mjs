/**
 * src/rules/uv-cache-entries.mjs — an archive entry of uv's cache, judged only while a uv holds the cache lock (with
 * no holder, `uv cache prune` is the way and this rule finds nothing). An entry a running uv holds, one an open file
 * or process names, or a young one is a plain keep with its reason: never an error, so the false alerts of
 * 2026-12-20 (a held lock counted as a failure, uv failing in a removed folder, an entry gone since its listing)
 * do not come back.
 */

import { execFile } from "node:child_process";
import { lstatSync, realpathSync } from "node:fs";
import { listDir, listDirStrict } from "../walk.mjs";
import { homedir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { JUDGE_CHECKS } from "../judge.mjs";
import { platform } from "../platform/index.mjs";

const execFileP = promisify(execFile);
const UV_ARCHIVE = "archive-v0";
// A command line that runs uv or uvx: the program's own name, at any path.
const UV_COMMAND = /(?:^|\/)uvx?(?:\s|$)/;

/**
 * The links in the cache's `environments-v*` folders, by the archive entry each points to. A bucket that cannot be
 * read throws: with its links unknown, an entry a live process names could be offered, so the rule finds nothing.
 */
function uvEnvLinks(cacheDir) {
	const links = new Map();
	for (const bucket of listDir(cacheDir).filter((n) => /^environments-v\d+$/.test(n))) {
		for (const { name } of listDirStrict(join(cacheDir, bucket))) {
			const link = join(cacheDir, bucket, name);
			try {
				const target = realpathSync(link);
				links.set(target, [...(links.get(target) ?? []), link]);
			} catch {
				// a dangling link names no entry
			}
		}
	}
	return links;
}

// An entry removed since it was listed has nothing left to judge: a keep, not a failed check.
const stillThere = ({ path }) => (lstatSync(path, { throwIfNoEntry: false }) ? null : "gone since it was listed");

export default {
	name: "uv-cache-entries",
	about: "an archive entry of uv's cache, found while a uv holds the cache lock, which no process uses and which is a day old",
	subject: "folder",
	owner: "none",
	checks: [stillThere, ...JUDGE_CHECKS.uvEntry],
	rebuildable: true,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: {},
	// uv always runs from the home folder: a run a session started sits in that session's folder, which can be removed.
	// `processes` is the walk's process list (the slow loop gives it): the lock's holder is a uv, so only the uv
	// processes are asked for it, and with none running nothing holds it and no program starts at all.
	async find({ uvBin = platform.findUv?.() ?? null, execImpl = execFileP, fileHolders = platform.fileHolders, cwd = homedir(), processes } = {}) {
		if (!uvBin) return [];
		const pids = Array.isArray(processes) ? processes.filter((p) => UV_COMMAND.test(p.command ?? "")).map((p) => p.pid) : null;
		if (pids && !pids.length) return [];
		try {
			const cacheDir = String((await execImpl(uvBin, ["cache", "dir"], { timeout: 60_000, cwd })).stdout).trim();
			if (!cacheDir) return [];
			const holders = await fileHolders(join(cacheDir, ".lock"), { execImpl, ...(pids ? { pids } : {}) });
			if (!Array.isArray(holders) || !holders.length) return [];
			const archive = realpathSync(join(cacheDir, UV_ARCHIVE));
			const links = uvEnvLinks(cacheDir);
			return listDir(archive).map((name) => {
				const path = join(archive, name);
				return { path, links: links.get(path) ?? [] };
			});
		} catch {
			// uv or its cache could not be read: nothing is found, and nothing fails
			return [];
		}
	},
	idle: () => null,
};
