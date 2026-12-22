/** test/_lib/rebuildables-fixtures.mjs — real git repositories, folders and looks for the rebuildable, cache and test-folder rules. */

import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { openFilePaths } from "../../src/probes.mjs";
import { liveCwds } from "../../src/worktree-liveness.mjs";
import { parseWorktreePorcelain } from "../../src/worktree-git.mjs";
import { git as sh } from "./git.mjs";

export { sh };
export const execFileP = promisify(execFile);

/** A fresh real folder. */
export const base = (prefix = "rebuildables-") => realpathSync(mkdtempSync(join(tmpdir(), prefix)));

/** A folder with a file in it. */
export const fill = (dir) => {
	mkdirSync(join(dir, "pkg"), { recursive: true });
	writeFileSync(join(dir, "pkg", "index.js"), "x".repeat(2048));
};

/**
 * A main checkout `main` with an origin that already holds trunk, package files for npm and Swift committed, and
 * node_modules / .build ignored. `ignoreLock` leaves package-lock.json ignored and uncommitted instead. `addWt` adds a
 * linked worktree; `ctx()` is what the rules' `find` takes for these repositories.
 */
export function makeRepo({ ignoreLock = false, root = base() } = {}) {
	const repo = join(root, "main");
	mkdirSync(repo);
	const remote = join(root, "remote.git");
	mkdirSync(remote);
	execFileSync("git", ["init", "-q", "--bare", remote]);
	sh(repo, "init", "-q", "-b", "trunk");
	writeFileSync(join(repo, ".gitignore"), `node_modules\n.build\n${ignoreLock ? "package-lock.json\n" : ""}`);
	writeFileSync(join(repo, "package.json"), '{"name":"x"}\n');
	writeFileSync(join(repo, "package-lock.json"), '{"lockfileVersion":3}\n');
	writeFileSync(join(repo, "Package.swift"), "// swift\n");
	writeFileSync(join(repo, "Package.resolved"), "{}\n");
	sh(repo, "add", ".gitignore", "package.json", "Package.swift", "Package.resolved", ...(ignoreLock ? [] : ["package-lock.json"]));
	sh(repo, "commit", "-q", "-m", "init");
	sh(repo, "remote", "add", "origin", remote);
	sh(repo, "push", "-q", "origin", "trunk");
	const wtDir = join(root, "wts");
	mkdirSync(wtDir);
	const wts = [];
	const addWt = (name) => {
		const p = join(wtDir, name);
		sh(repo, "worktree", "add", "-q", "-b", `b-${name}`, p, "trunk");
		const real = realpathSync(p);
		wts.push(real);
		if (ignoreLock) writeFileSync(join(real, "package-lock.json"), '{"lockfileVersion":3}\n');
		return real;
	};
	const repos = () => [{ realRepo: repo, records: parseWorktreePorcelain(sh(repo, "worktree", "list", "--porcelain")) }];
	return { root, repo, addWt, wts, repos, ctx: (extra = {}) => ({ repos: repos(), listedPaths: wts, ...extra }) };
}

/** What the slow loop gives the judge under `look`, from this Mac. */
export const realLook = async (extra = {}) => ({ cwds: await liveCwds(), openPaths: await openFilePaths(), procs: [], owners: [], lowSpace: false, ...extra });
