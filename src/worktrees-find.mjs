/**
 * src/worktrees-find.mjs — what the worktrees, plain-copies and session-scratch rules find: the repositories the
 * desktop app's registry names and those under the repo roots, their linked worktrees, the folders with no `.git`
 * that copy one of them, and each session's scratch folder. Finding only: the judge (src/judge.mjs) decides.
 */

import { execFile } from "node:child_process";
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import { homedir, uptime } from "node:os";
import { basename, dirname, isAbsolute, join } from "node:path";
import { promisify } from "node:util";
import { guardedGit, protectedBranches } from "./judge.mjs";
import { readWorktreeRegistry } from "./owners/desktop.mjs";
import { git } from "./probes.mjs";
import { isInside, platform } from "./platform/index.mjs";
import { parseWorktreePorcelain } from "./worktree-git.mjs";

const execFileP = promisify(execFile);

/** The test seams of `ctx`, each with its production default. */
export function seams(ctx = {}) {
	return {
		execImpl: ctx.execImpl ?? execFileP,
		home: ctx.home ?? homedir(),
		registryPath: ctx.registryPath === undefined ? platform.worktreeRegistryPath() : ctx.registryPath,
		// The last restart: nothing made before it can belong to a process that still runs.
		bootMs: ctx.bootMs ?? Date.now() - uptime() * 1000,
		scratchRoot: ctx.scratchRoot === undefined ? platform.scratchRoot() : ctx.scratchRoot,
		uid: ctx.uid ?? platform.userId(),
		cache: ctx.cache,
		gitMemo: ctx.gitMemo,
	};
}

/** A file's change print, "-" when it is missing. */
function statPrint(path) {
	try {
		const st = lstatSync(path);
		return `${st.mtimeMs}:${st.ino}`;
	} catch {
		return "-";
	}
}

/**
 * What git reads to say which worktrees a repository has, their branches and flags, and its remote default branch:
 * `.git/HEAD`, the remote HEAD, the worktree folder of `.git`, and in it each worktree's HEAD, gitdir and lock. Null
 * when `.git` is no folder (a worktree's `.git` file): its answers are then asked of git every time. The commit each
 * worktree is at is not in it: nothing reads that from these answers (the judge asks git about each worktree it
 * judges). Nor is whether a worktree's own folder is still there (git calls it prunable once it is gone): that would
 * be one read of every worktree on every walk, and a folder that is gone is kept by the judge's first look at it.
 */
export function gitStamp(realRepo) {
	const dotGit = join(realRepo, ".git");
	try {
		if (!lstatSync(dotGit).isDirectory()) return null;
	} catch {
		return null;
	}
	const admin = join(dotGit, "worktrees");
	const parts = [statPrint(join(dotGit, "HEAD")), statPrint(join(dotGit, "refs", "remotes", "origin", "HEAD")), statPrint(admin)];
	let names = [];
	try {
		names = readdirSync(admin).sort();
	} catch {}
	for (const name of names) {
		const dir = join(admin, name);
		parts.push(name, statPrint(join(dir, "HEAD")), statPrint(join(dir, "gitdir")), existsSync(join(dir, "locked")) ? "L" : "");
	}
	return parts.join("|");
}

/** What git's answer for a remote default branch's top-level names reads: the remote HEAD, the ref it names, packed refs. */
function topStamp(realRepo) {
	const dotGit = join(realRepo, ".git");
	let ref;
	try {
		ref = /^ref: (refs\/remotes\/\S+)$/m.exec(readFileSync(join(dotGit, "refs", "remotes", "origin", "HEAD"), "utf8"))?.[1];
	} catch {}
	return ref ? `${ref}|${statPrint(join(dotGit, ref))}|${statPrint(join(dotGit, "packed-refs"))}` : null;
}

/** Git answers unused for this long leave the memo: their repository is no longer found. */
const MEMO_DAYS_MS = 24 * 60 * 60_000;

/**
 * Git's answers for a repository (`{ defaultBranch, records }`), asked of git only when `memo` (kept in the engine's
 * cache: a restart keeps it) holds none under the repository's current gitStamp. A walk of tens of repositories so
 * runs git only for those that changed. Throws when it is no git repository.
 */
export async function repoAnswers(realRepo, execImpl, memo = null, now = Date.now()) {
	const stamp = memo ? gitStamp(realRepo) : null;
	const hit = stamp ? memo[realRepo] : undefined;
	if (hit?.stamp === stamp) {
		hit.used = now;
		return hit;
	}
	await git(["-C", realRepo, "rev-parse", "--git-common-dir"], execImpl);
	let defaultBranch = null;
	try {
		defaultBranch = (await git(["-C", realRepo, "symbolic-ref", "--short", "refs/remotes/origin/HEAD"], execImpl)).replace(/^origin\//, "");
	} catch {
		// no origin HEAD: main and master stay protected regardless
	}
	const records = parseWorktreePorcelain(await git(["-C", realRepo, "worktree", "list", "--porcelain"], execImpl));
	const answers = { stamp, defaultBranch, records, used: now };
	if (stamp) {
		memo[realRepo] = answers;
		for (const k of Object.keys(memo)) if (!(now - memo[k].used < MEMO_DAYS_MS)) delete memo[k];
	}
	return answers;
}

/** The `repoRoots` mark as a list: "" means the known repositories' parent folders (null), "none" means no search. */
export function rootsOf(mark) {
	if (typeof mark !== "string" || !mark.trim()) return null;
	return mark.trim() === "none" ? [] : mark.split(":").filter((p) => isAbsolute(p));
}

/** One repository, resolved and checked, or null when it does not qualify. */
export async function resolveRepo(baseRepo, { home, execImpl, gitMemo = null }) {
	try {
		const realRepo = realpathSync(baseRepo);
		if (!isInside(realRepo, realpathSync(home))) return null;
		const wtRoot = join(realRepo, ".claude", "worktrees");
		// A repository with no session-copy folder still has its worktrees judged.
		const realWtRoot = existsSync(wtRoot) && lstatSync(wtRoot).isDirectory() ? realpathSync(wtRoot) : null;
		const { defaultBranch, records } = await repoAnswers(realRepo, execImpl, gitMemo);
		// The memo rides along unlisted, for the remote's top-level names (remoteTopNames).
		return Object.defineProperty({ realRepo, realWtRoot, defaultBranch, protectedBranches: protectedBranches(defaultBranch), records }, "memo", { value: gitMemo });
	} catch {
		return null;
	}
}

/**
 * Git repositories (a `.git` directory, never a worktree's `.git` file) up to two levels under each root, and the
 * folders there that hold no `.git` and are inside no checkout (`plain`, each a possible plain copy). A root that is
 * missing or a link is refused by name.
 */
export function findCodeRepos(repoRoots = []) {
	const found = [];
	const plain = [];
	const refused = [];
	const walk = (dir, depth, inCheckout = false) => {
		let ents;
		try {
			ents = readdirSync(dir, { withFileTypes: true });
		} catch {
			return;
		}
		for (const ent of ents) {
			if (!ent.isDirectory() || ent.name.startsWith(".") || ent.name === "node_modules") continue;
			const p = join(dir, ent.name);
			let dotGit = null;
			try {
				dotGit = lstatSync(join(p, ".git"));
			} catch {
				// not a checkout
			}
			if (dotGit?.isDirectory()) found.push(p);
			else {
				if (!dotGit && !inCheckout) plain.push(p);
				if (depth < 2) walk(p, depth + 1, inCheckout || dotGit !== null);
			}
		}
	};
	for (const root of repoRoots) {
		let st;
		try {
			st = lstatSync(root);
		} catch {
			refused.push(`${root} (missing)`);
			continue;
		}
		if (st.isSymbolicLink()) refused.push(`${root} (a link)`);
		else if (!st.isDirectory()) refused.push(`${root} (not a folder)`);
		else walk(root, 1);
	}
	return { found, plain, refused };
}

/**
 * The folders that hold the user's repositories when the setting names none: the parent folder of each known
 * repository. The home folder itself is never one: a walk of it reaches every private folder.
 */
export function defaultRepoRoots(repos, home = homedir()) {
	let realHome = home;
	try {
		realHome = realpathSync(home);
	} catch {
		// the literal path still counts
	}
	return [...new Set(repos.map((r) => dirname(r.realRepo)))].filter((d) => d !== realHome && isInside(d, realHome));
}

// The scans of one walk: its rules get one `ctx`, and the worktrees and plain-copies rules ask the same scan.
const scans = new WeakMap();

/**
 * Every repository to look in: those the app's registry names, then those under the repo roots. Nothing when the
 * registry cannot be read (it cannot tell which copies are leased): `ok` is false then. Scanned once per `ctx` and
 * repo roots: a second rule of the same walk gets the same scan.
 */
export function scanRepos(ctx, marks) {
	if (typeof ctx !== "object" || ctx === null) return scanOnce(ctx, marks);
	let byRoots = scans.get(ctx);
	if (!byRoots) scans.set(ctx, (byRoots = new Map()));
	const key = String(marks?.repoRoots ?? "");
	if (!byRoots.has(key)) byRoots.set(key, scanOnce(ctx, marks));
	return byRoots.get(key);
}

async function scanOnce(ctx, marks) {
	const s = seams(ctx);
	const none = { ...s, ok: false, repos: [], codeRepos: [], plain: [], refused: [] };
	const reg = readWorktreeRegistry(s.registryPath);
	if (!reg.ok) return none;
	const repos = [];
	for (const baseRepo of new Set(reg.entries.map((e) => e.baseRepo).filter((r) => typeof r === "string"))) {
		const repo = await resolveRepo(baseRepo, s);
		if (repo && !repos.some((r) => r.realRepo === repo.realRepo)) repos.push(repo);
	}
	const roots = rootsOf(marks.repoRoots) ?? defaultRepoRoots(repos, s.home);
	const { found, plain, refused } = findCodeRepos(roots);
	const seen = new Set(repos.map((r) => r.realRepo));
	const codeRepos = [];
	for (const path of found) {
		const repo = await resolveRepo(path, s);
		if (!repo || seen.has(repo.realRepo)) continue;
		seen.add(repo.realRepo);
		codeRepos.push(repo);
	}
	return { ...s, ok: true, repos, codeRepos, plain, refused };
}

/** Every linked worktree of the scanned repositories: never the main checkout, and outside `.claude/worktrees/` only with `anywhere`. */
export function linkedCopies(scan, { anywhere, idleDays }) {
	const out = [];
	const seen = new Set();
	for (const repo of [...scan.repos, ...scan.codeRepos]) {
		for (const rec of repo.records) {
			// Resolved once for a record and kept with it (in the git answers, while the repository's stamp holds): a walk
			// reads no worktree only to list it.
			let real = rec.real;
			if (real === undefined)
				try {
					real = rec.real = realpathSync(rec.path);
				} catch {
					continue;
				}
			const outside = dirname(real) !== repo.realWtRoot;
			// git lists the main checkout first; it is never judged, wherever the registry's repository path points.
			if (real === repo.realRepo || (outside && (!anywhere || rec.path === repo.records[0]?.path))) continue;
			// Two repositories can list the same worktree.
			if (seen.has(real)) continue;
			seen.add(real);
			out.push({ path: rec.path, rec, repo, execImpl: scan.execImpl, cache: scan.cache, idleDays, bootMs: scan.bootMs, scratchRoot: scan.scratchRoot });
		}
	}
	return out;
}

// The top-level names of a repository's remote default branch, read once per scan.
async function remoteTopNames(repo, execImpl) {
	if (repo.topNames !== undefined) return repo.topNames;
	// Kept in the memo while the remote branch it was read from is unchanged.
	const stamp = repo.memo?.[repo.realRepo] ? topStamp(repo.realRepo) : null;
	const held = repo.memo?.[repo.realRepo];
	if (stamp && held.top?.stamp === stamp) return (repo.topNames = held.top.names);
	const run = guardedGit(execImpl);
	// No remote branch, or a git that fails: nothing is a copy of it.
	const ask = (args) => git(["-C", repo.realRepo, ...args], run).catch(() => "");
	const ref = (await ask(["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])) || (await ask(["for-each-ref", "--count=1", "--sort=-committerdate", "--format=%(refname)", "refs/remotes"]));
	repo.topNames = ref ? (await ask(["ls-tree", "--name-only", ref])).split("\n").filter(Boolean) : null;
	if (stamp) held.top = { stamp, names: repo.topNames };
	return repo.topNames;
}

/**
 * The known repository a folder with no `.git` is a copy of, or null: the first whose remote default branch has
 * every one of its top-level names in the folder. A copy with changed files is still found, and judged.
 */
export async function copyOf(dir, repos, execImpl) {
	let names;
	try {
		names = new Set(readdirSync(dir));
	} catch {
		return null;
	}
	for (const repo of repos) {
		const top = await remoteTopNames(repo, execImpl);
		if (top?.length && top.every((n) => names.has(n))) return repo;
	}
	return null;
}

/** Every folder with no `.git` under the roots that copies a known repository. */
export async function plainCopies(scan, { idleDays }) {
	const known = [...scan.repos, ...scan.codeRepos];
	const knownPaths = new Set(known.map((r) => r.realRepo));
	const out = [];
	for (const dir of scan.plain) {
		let real;
		try {
			real = realpathSync(dir);
		} catch {
			continue;
		}
		if (knownPaths.has(real)) continue;
		const repo = await copyOf(real, known, scan.execImpl);
		if (repo) out.push({ path: real, id: basename(real), repo, execImpl: scan.execImpl, idleDays, bootMs: scan.bootMs, scratchRoot: scan.scratchRoot });
	}
	return out;
}

// The folders of the scratch root that group sessions: one per working directory (its path with `-` for every other
// character) and `s`, the short form. The root's other entries are not session folders.
const SCRATCH_GROUP_RE = /^(-|[A-Za-z]--|s$)/;

/** Every session scratch folder under the root, as `{ path, id, shortScratch?, realRoot, ... }`. */
export function scratchCandidates(ctx, { idleDays }) {
	const s = seams(ctx);
	let realRoot;
	try {
		realRoot = realpathSync(s.scratchRoot);
	} catch {
		return [];
	}
	const items = [];
	for (const top of readdirSync(realRoot, { withFileTypes: true })) {
		if (!top.isDirectory() || !SCRATCH_GROUP_RE.test(top.name)) continue;
		const parent = join(realRoot, top.name);
		let names;
		try {
			names = readdirSync(parent, { withFileTypes: true });
		} catch {
			continue;
		}
		for (const e of names) {
			if (e.isDirectory() || e.isSymbolicLink()) items.push({ path: join(parent, e.name), id: e.name, ...(top.name === "s" ? { shortScratch: e.name } : {}), realRoot, idleDays, bootMs: s.bootMs, uid: s.uid, execImpl: s.execImpl });
		}
	}
	return items;
}
