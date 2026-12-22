/**
 * src/rebuildables.mjs — what the rebuildable, idle-node-modules, module-cache, playwright and test-folder rules share:
 * the repositories to visit (the worktree registry's, then those under the repo roots), the bridge from the slow
 * loop's `look` to what the judge's checks for these kinds read, and the listed-folder checks.
 *
 * Test seams, all in `ctx`: `repos` (the repositories, instead of the registry and the repo roots), `registryPath`,
 * `repoRoots`, `home`, `execImpl`, `bootMs`, `alive`.
 */

import { execFile } from "node:child_process";
import { lstatSync, readdirSync, realpathSync } from "node:fs";
import { homedir, uptime } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { promisify } from "node:util";
import { readWorktreeRegistry } from "./owners/desktop.mjs";
import { platform, isInside } from "./platform/index.mjs";
import { git, pathKeys } from "./probes.mjs";
import { parseWorktreePorcelain } from "./worktree-git.mjs";

export const execFileP = promisify(execFile);

/**
 * The judge's checks for these kinds read `cwds`, `open` and `lowSpace` at the top of the item; the slow loop gives
 * them under `look`. This copies them over; it is a rule's first check and never keeps anything.
 */
export function fromLook(it) {
	const look = it.look ?? {};
	if (Object.hasOwn(look, "cwds")) it.cwds = look.cwds;
	if (Object.hasOwn(look, "openPaths")) it.open = look.openPaths;
	if (Object.hasOwn(look, "lowSpace")) it.lowSpace = look.lowSpace;
	return null;
}

/** The names in a string mark that lists folders, split on ":". */
export const listed = (mark) => String(mark ?? "").split(":").map((s) => s.trim()).filter(Boolean);

/** Why a listed folder is refused, or null: it must be an absolute, existing, real directory. */
export function refuseListed(dir) {
	if (!isAbsolute(dir)) return "not an absolute path";
	let st;
	try {
		st = lstatSync(dir);
	} catch {
		return "missing";
	}
	if (st.isSymbolicLink()) return "a link";
	return st.isDirectory() ? null : "not a directory";
}

/** Why a path that must be a plain folder is not one, or null. Run again at each judgement: it may have been swapped. */
export function notPlainFolder(it) {
	let st;
	try {
		st = lstatSync(it.path);
	} catch {
		return "gone";
	}
	if (st.isSymbolicLink()) return "a link";
	return st.isDirectory() ? null : "not a directory";
}

/** The real folder of each listed folder that passes `refuseListed`. */
export const realListed = (dirs) => dirs.filter((d) => refuseListed(d) === null).map((d) => realpathSync(d));

export const bootOf = (ctx) => ctx.bootMs ?? Date.now() - uptime() * 1000;
export const execOf = (ctx) => ctx.execImpl ?? execFileP;

// ── the repositories to visit ───────────────────────────────────────────────

async function resolveRepo(baseRepo, { home, execImpl }) {
	try {
		const realRepo = realpathSync(baseRepo);
		if (!isInside(realRepo, realpathSync(home))) return null;
		await git(["-C", realRepo, "rev-parse", "--git-common-dir"], execImpl);
		const records = parseWorktreePorcelain(await git(["-C", realRepo, "worktree", "list", "--porcelain"], execImpl));
		return { realRepo, records };
	} catch {
		return null;
	}
}

/** Git repositories (a `.git` directory, never a worktree's `.git` file) up to two levels under each root. */
function findCodeRepos(roots) {
	const found = [];
	const walk = (dir, depth) => {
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
			else if (depth < 2) walk(p, depth + 1);
		}
	};
	for (const root of roots) {
		try {
			if (lstatSync(root).isDirectory()) walk(root, 1);
		} catch {
			// a missing root or a link is not walked
		}
	}
	return found;
}

/** The parent folder of each known repository, inside the home folder and never the home folder itself. */
function defaultRepoRoots(repos, home) {
	let realHome = home;
	try {
		realHome = realpathSync(home);
	} catch {}
	return [...new Set(repos.map((r) => dirname(r.realRepo)))].filter((d) => d !== realHome && isInside(d, realHome));
}

// The slow loop asks every rule in one pass: the repositories are read once for it.
const looked = new WeakMap();
const LOOK_MS = 10_000;

/**
 * `{ repos: [{ realRepo, records }], listedKeys }`: the repositories the app's worktree registry names, then the ones
 * under the repo roots, and the path keys of every copy the registry lists (null when it cannot be read: then
 * nothing is owned). With `ctx.repos` set, those repositories and `ctx.listedPaths` are used as given.
 */
export async function visited(ctx = {}) {
	if (ctx.repos) return { repos: ctx.repos, listedKeys: new Set((ctx.listedPaths ?? []).flatMap(pathKeys)) };
	const hit = looked.get(ctx);
	if (hit && Date.now() - hit.at < LOOK_MS) return hit.value;
	const home = ctx.home ?? homedir();
	const execImpl = execOf(ctx);
	const reg = readWorktreeRegistry(ctx.registryPath ?? platform.worktreeRegistryPath(home));
	const repos = new Map();
	let listedKeys = null;
	if (reg.ok) {
		listedKeys = new Set(reg.entries.flatMap((e) => (typeof e.path === "string" ? pathKeys(e.path) : [])));
		for (const base of new Set(reg.entries.map((e) => e.baseRepo).filter((r) => typeof r === "string"))) {
			const repo = await resolveRepo(base, { home, execImpl });
			if (repo) repos.set(repo.realRepo, repo);
		}
		for (const p of findCodeRepos(ctx.repoRoots ?? defaultRepoRoots([...repos.values()], home))) {
			const repo = await resolveRepo(p, { home, execImpl });
			if (repo && !repos.has(repo.realRepo)) repos.set(repo.realRepo, repo);
		}
	}
	const value = { repos: [...repos.values()], listedKeys };
	looked.set(ctx, { at: Date.now(), value });
	return value;
}

/** True when the app lists `wt` (any spelling of it) in its worktree registry. */
export const isOwned = (wt, listedKeys) => Boolean(listedKeys) && pathKeys(wt).some((k) => listedKeys.has(k));

/**
 * The `node_modules` and Swift `.build` folders of the linked worktrees (never a repository's main checkout) of the
 * visited repositories, as items the judge's `rebuildable` checks read. `names` limits which folders.
 */
export async function rebuildableFolders(ctx, marks, names = ["node_modules", ".build"]) {
	const { repos, listedKeys } = await visited(ctx);
	const out = [];
	for (const repo of new Map(repos.map((r) => [r.realRepo, r])).values()) {
		for (const rec of repo.records) {
			let wt;
			try {
				wt = realpathSync(rec.path);
			} catch {
				continue;
			}
			if (wt === repo.realRepo) continue;
			for (const name of names) {
				const path = join(wt, name);
				if (!lstatOk(path)) continue;
				out.push({ path, wt, name, rec, repo: repo.realRepo, owned: isOwned(wt, listedKeys), idleDays: marks.idleDays, bootMs: bootOf(ctx), execImpl: execOf(ctx) });
			}
		}
	}
	return out;
}

function lstatOk(path) {
	try {
		lstatSync(path);
		return true;
	} catch {
		return false;
	}
}
