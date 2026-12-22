/**
 * test/_lib/worktrees-scene.mjs — the real things the worktrees, plain-copies and session-scratch tests are made of:
 * one repository with a live remote (a bare repository), its worktree folder, the app's registry, session records and
 * a history folder, and the look the judge reads. Real files and real git; nothing is faked but the process lists.
 */

import { git } from "./git.mjs";
import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { openCache } from "../../src/cache.mjs";
import { judge, useRules } from "../../src/judge.mjs";
import { loadOwners } from "../../src/owners/index.mjs";
import { claudeScratchName } from "../../src/owners/transcripts.mjs";
import { isAlive } from "../../src/proc.mjs";

export const DAY = 24 * 60 * 60 * 1000;
/** A clock past the idle days, so fixtures made now count as idle. */
export const LATER = Date.now() + 31 * DAY;
export const execFileP = promisify(execFile);

export const base = (prefix = "worktrees-") => realpathSync(mkdtempSync(join(tmpdir(), prefix)));

/** Registers `rules` for the judge, each on with its default marks (or `marks[name]`). */
export function register(rules, marks = {}) {
	useRules(() => ({ rules: new Map(rules.map((rule) => [rule.name, { rule, on: true, marks: { ...rule.marks, ...marks[rule.name] } }])) }));
}

/** One repository with a live remote, a worktree folder, an app registry, session records and a history folder. */
export function scene(prefix) {
	const root = base(prefix);
	const repo = join(root, "repo");
	const remote = join(root, "remote.git");
	execFileSync("git", ["init", "-q", "--bare", "-b", "trunk", remote]);
	mkdirSync(repo);
	git(repo, "init", "-q", "-b", "trunk");
	writeFileSync(join(repo, ".gitignore"), "node_modules/\n*.log\n");
	writeFileSync(join(repo, "a.txt"), "a\n");
	git(repo, "add", ".");
	git(repo, "commit", "-q", "-m", "init");
	git(repo, "remote", "add", "origin", remote);
	git(repo, "push", "-q", "origin", "trunk");
	const wtRoot = join(repo, ".claude", "worktrees");
	mkdirSync(wtRoot, { recursive: true });
	const fx = { root, repo, remote, wtRoot, sessions: join(root, "sessions"), history: join(root, "history"), registry: join(root, "git-worktrees.json"), listed: {}, sessionCount: 0 };
	mkdirSync(fx.sessions);
	mkdirSync(fx.history);
	fx.wt = (name, { branch = `claude/${name}`, push = true, detached = false } = {}) => {
		const path = join(wtRoot, name);
		if (detached) git(repo, "worktree", "add", "-q", "--detach", path, "trunk");
		else git(repo, "worktree", "add", "-q", "-b", branch, path, "trunk");
		writeFileSync(join(path, `${name}.wt.txt`), `${name}\n`);
		git(path, "add", ".");
		git(path, "commit", "-q", "-m", name);
		const head = git(path, "rev-parse", "HEAD");
		if (push && !detached) git(path, "push", "-q", "origin", branch);
		return { path, branch, head };
	};
	fx.session = (cwd, isArchived, cliSessionId) => {
		const dir = join(fx.sessions, "account", "org");
		mkdirSync(dir, { recursive: true });
		writeFileSync(join(dir, `local_${fx.sessionCount++}.json`), JSON.stringify({ cwd, isArchived, cliSessionId }));
	};
	fx.list = (name, path) => {
		fx.listed[name] = { name, path, leasedBy: "local_1", baseRepo: repo };
	};
	fx.writeRegistry = (entries = {}, baseRepo = repo) => {
		// An entry for a copy that is gone, so the repository is always named.
		const worktrees = { pool: { name: "pool", path: join(wtRoot, "pool-gone"), leasedBy: null, baseRepo }, ...fx.listed, ...entries };
		writeFileSync(fx.registry, JSON.stringify({ schemaVersion: 2, worktrees }));
	};
	return fx;
}

/** Session scratch folders `names` under one project folder of a scratch root; `{ id, dir }` each. */
export function scratchDirs(fx, names) {
	fx.scratch = join(fx.root, "scratch");
	const project = join(fx.scratch, claudeScratchName(fx.repo));
	mkdirSync(project, { recursive: true });
	const out = {};
	for (const n of names) {
		out[n] = { id: n, dir: join(project, n) };
		mkdirSync(join(out[n].dir, "tasks"), { recursive: true });
		writeFileSync(join(out[n].dir, "tasks", "out.txt"), "x");
	}
	return out;
}

/** The finder's test seams for a scene: its registry, home and scratch root, and every git call logged in `log`. */
export function ctxOf(fx, { log = [], ...more } = {}) {
	const execImpl = async (cmd, args, opts) => {
		log.push([cmd, ...args]);
		return execFileP(cmd, args, opts);
	};
	return { registryPath: fx.registry, home: fx.root, scratchRoot: fx.scratch ?? join(fx.root, "no-scratch"), execImpl, ...more };
}

/** What the judge reads: the owner readers over the scene's records, and the process lists given. */
export function lookOf(fx, { cwds = [], openPaths = [], procs = [], lowSpace = false } = {}) {
	const cache = openCache(join(fx.root, "cache"));
	const owners = loadOwners({ sessionsDir: fx.sessions, headlessDir: join(fx.root, "headless"), historyDir: fx.history, registryPath: fx.registry, alive: isAlive, cache });
	return { owners, cwds, openPaths, procs, lowSpace };
}

/** The judge's verdict on each candidate `rule` finds, by path. */
export async function judged(rule, ctx, look, { marks = {}, now = LATER } = {}) {
	const found = await rule.find(ctx, { ...rule.marks, ...marks });
	const out = {};
	for (const c of found) out[c.path] = await judge(rule.name, { ...c, look, now });
	return out;
}

/** The keep reason of `path`, or a note that it was not kept. */
export const keptReason = (verdicts, path) => (path in verdicts ? (verdicts[path].keep ?? "(not kept)") : "(not found)");
/** True when the judge would remove `path`. */
export const goes = (verdicts, path) => verdicts[path]?.keep === undefined && path in verdicts;
