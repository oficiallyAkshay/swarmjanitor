/**
 * src/judge.mjs — the one judge of what may be removed. A finder hands it a
 * kind and an item; it runs that kind's checks (KINDS, at the end) in order and
 * answers `{ keep: why }` or `{ remove: why }`. A check that fails or cannot run
 * keeps the item. The finder asks again just before it deletes. The judge
 * removes nothing.
 *
 * A finder hands over every item of its kind and picks none out itself.
 *
 * "Is this item's session over?" is asked of the owner readers (src/owners/),
 * which answer yes, no or not mine: any no keeps it. Proof comes first: an item
 * whose session is over goes at once. What nothing can prove or attribute goes
 * once it is unchanged since the last restart or for `idleDays` days, whichever
 * is sooner. Nothing here names a product.
 *
 * A check answers null to pass, a string to keep, or `{ remove }` to decide
 * early. It may leave what it found in `item.found`, which comes back with a
 * remove.
 */

import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, existsSync, lstatSync, openSync, readFileSync, readSync, readdirSync, readlinkSync, realpathSync, statSync } from "node:fs";
import { basename, dirname, join, resolve, sep } from "node:path";
import { promisify } from "node:util";
import { processOwner } from "./owners/process.mjs";
import { DEFAULT_PROTECTED, neverReached, protectedBy } from "./protected.mjs";
import { commitsMissingFromRemote, git } from "./probes.mjs";
import { parseWorktreePorcelain } from "./worktree-git.mjs";
import { dirHasLiveCwd } from "./worktree-liveness.mjs";
import { RELIEF, holdsBytes } from "./relief.mjs";
import { holdsAny, isInside, platform, within } from "./platform/index.mjs";

const { OPEN_FILES_FAILED, PROCESSES_FAILED } = platform;

/** The owner the questions found, added to a verdict: `agent` (the owner reader that knew it) and `session`. */
const owned = (it, v) => ({ ...v, ...(it.memo.agent ? { agent: it.memo.agent } : {}), ...(it.memo.session ? { session: it.memo.session } : {}) });

/** `{ keep, error? }` or `{ remove, ... }` for one item of one kind, with its `agent` and `session` when known. */
export async function judge(kind, item) {
	const it = { ...item, found: {}, memo: {} };
	let name = null;
	let question;
	try {
		const checks = Object.hasOwn(KINDS, kind) ? KINDS[kind] : ruleChecks(kind);
		if (!checks) return { keep: "no rule judges this kind" };
		for (const [i, check] of checks.entries()) {
			name = check.name || `${kind} check ${i + 1}`;
			question = check.question;
			const v = await check(it);
			if (typeof v === "string") return owned(it, { keep: v, ...(check.question ? { question: check.question } : {}), ...(it.memo.liftsAt ? { liftsAt: it.memo.liftsAt, liftsAtLow: it.memo.liftsAtLow } : {}) });
			if (v) return owned(it, { ...it.found, ...v });
		}
		return owned(it, { ...it.found, remove: true });
	} catch (e) {
		// The reason is plain words, never the thrown text: a judge that fails keeps the item (the error stays beside it).
		// A plain Error a check threw on purpose carries its own words; a system or programming error never does.
		const plain = e?.constructor === Error && !e.code && typeof e.message === "string";
		const keep = plain ? e.message : `kept: the judge could not finish its check${name ? ` (${name})` : ""}, so it left the item alone`;
		return owned(it, question ? { keep, error: e, question } : { keep, error: e });
	}
}

// ── in use ──────────────────────────────────────────────────────────────────

// A process's command line and start time, as the engine's process list gives them (the probe's and ps's `command` and `started`).
const argsOf = (p) => p.command ?? "";
const startOf = (p) => p.started;

// Every command line of one look as one string, so a path is searched for once.
const commandText = new WeakMap();
function namedByProcess(procs, roots) {
	let text = commandText.get(procs);
	if (text === undefined) commandText.set(procs, (text = procs.map(argsOf).join("\n")));
	return roots.some((r) => text.includes(r));
}

/** What keeps a path in use: a process inside, a file open inside, a process naming it; or null. */
function inUse(path, { cwds, openPaths, procs }) {
	if (dirHasLiveCwd(cwds, path) !== false) return "a process is inside, or that could not be checked";
	if (!Array.isArray(openPaths)) return "open files could not be checked";
	// Callers resolved the path just before; a throw here keeps the item.
	const roots = [path, realpathSync(path)];
	if (roots.some((r) => holdsAny(openPaths, r))) return "a process has a file open inside";
	if (!Array.isArray(procs)) return "processes could not be checked";
	if (namedByProcess(procs, roots)) return "a live process names it";
	return null;
}
const notInUse = (it) => inUse(it.path, it.look);

// A uv run may still be filling an entry it made in the last day.
const UV_ENTRY_IDLE_MS = 24 * 60 * 60 * 1000;
/** A uv archive entry: no live process names a cache environment linked to it, and it is a day old. */
function uvEntryFree({ path, look, links, now }) {
	if (links.some((l) => holdsAny(look.openPaths, l) || namedByProcess(look.procs, [l]))) return "a live process names an environment linked to it";
	return now - lstatSync(path).mtimeMs < UV_ENTRY_IDLE_MS ? "changed in the last day" : null;
}

// A process whose open files could not be read may be inside.
const unreadableInside = (path, open) => (open.unreadableMayBeIn?.(path) ? "a process that could not be read may be inside" : null);

/** True when a folder holds a `<pid>-*` child of a running process. */
const holdsLiveChild = (path, alive) =>
	readdirSync(path).some((n) => {
		const m = /^(\d+)-./.exec(n);
		return m !== null && alive(Number(m[1]));
	});

/** A folder that is not a link; a linked one is never removed. */
function plainDir(it) {
	const st = lstatSync(it.path);
	return st.isSymbolicLink() || !st.isDirectory() ? "not a plain directory" : null;
}

// ── unsaved work ────────────────────────────────────────────────────────────

const DIRTY_REASON = "uncommitted or untracked files";
const IGNORED_REASON = "ignored files outside caches";
// Ignored paths a merged repo copy may still hold: dependencies, coverage and
// the code graph, which a fresh checkout rebuilds. Generic names (build, dist,
// .cache) are not here: a hand-placed file there, a secret included, keeps the
// copy. Any other ignored file keeps it too.
const CACHE_SEGMENTS = new Set(["node_modules", "coverage", ".nyc_output", "graphify-out", "__pycache__", ".pytest_cache"]);
// One status scan with both modes named, so the user's git config cannot hide a
// file; `matching` lists an ignored folder as one line, never its contents. `-z`
// keeps git from quoting a path with a space or a non-ASCII letter.
const STATUS_ARGS = ["status", "--porcelain", "-z", "--ignored=matching", "--untracked-files=all"];

/** One copy's status lines; throws when git could not say. */
const readStatus = async (path, execImpl) => (await git(["--no-optional-locks", "-C", path, ...STATUS_ARGS], execImpl)).split("\0").filter(Boolean);
/** The same, or null when git could not say. */
const statusLines = (path, execImpl) => readStatus(path, execImpl).catch(() => null);

/** Why one copy's status lines keep it, or null when nothing does. */
function filesThatKeep(lines) {
	if (lines === null) return DIRTY_REASON;
	if (lines.some((l) => !l.startsWith("!! "))) return DIRTY_REASON;
	// The ignored entry itself must be a cache: a file only under a folder with such a name is not one.
	if (lines.some((l) => !CACHE_SEGMENTS.has(basename(l.slice(3))))) return IGNORED_REASON;
	return null;
}

/**
 * Why a folder's own tree keeps it, or null: a `.git` below its top (a nested
 * repository) or a link resolving outside it. Never follows a link.
 */
function nestedRepoOrLinkOut(dir, { links = true } = {}) {
	try {
		const realDir = realpathSync(dir);
		const stack = [dir];
		while (stack.length) {
			const cur = stack.pop();
			for (const ent of readdirSync(cur, { withFileTypes: true })) {
				const p = join(cur, ent.name);
				if (ent.name === ".git" && cur !== dir) return "a nested repository";
				if (ent.isSymbolicLink()) {
					if (!links) continue;
					let target;
					try {
						target = realpathSync(p);
					} catch {
						return "a link out";
					}
					if (!within(target, realDir)) return "a link out";
				} else if (ent.isDirectory() && !(ent.name === ".git" && cur === dir)) stack.push(p);
			}
		}
		return null;
	} catch {
		return "files unreadable";
	}
}

// ── idle ────────────────────────────────────────────────────────────────────

export const DEFAULT_IDLE_DAYS = 7;
const DAY_MS = 24 * 60 * 60 * 1000;

/**
 * The idle days while space is low (the slow loop's low mark): a swarm leaves tens of gigabytes a day in the temp and
 * scratch folders, and a Mac that seldom restarts would hold them all for the full idle days.
 */
export const LOW_SPACE_IDLE_DAYS = 1;

/**
 * What an item nothing proves or attributes must have been unchanged since: the later of the last restart and `idleDays`
 * days ago, or at most LOW_SPACE_IDLE_DAYS ago while space is low.
 */
const idleMsOf = (it, low = it.lowSpace || it.look?.lowSpace) => {
	const days = it.idleDays ?? DEFAULT_IDLE_DAYS;
	return (low ? Math.min(days, LOW_SPACE_IDLE_DAYS) : days) * DAY_MS;
};
const backstopOf = (it) => Math.max(it.bootMs ?? 0, it.now - idleMsOf(it));

/**
 * The entry inside a folder that the last walk of it stopped at (changed too lately), by folder. The next walk asks that
 * entry first: while it is still as new, one stat answers and the folder is not walked again. A session scratch folder
 * or a worktree of thousands of files, asked every while by the slow loop, took 20 to 40 ms each time. A folder that
 * is its own newest entry is not held: its walk stops at once anyway. Only a keep comes from it, and the walk runs
 * whenever the entry is gone or no longer new.
 */
const lastYoung = new Map();
const LAST_YOUNG_MAX = 5000;

/** The time of the entry held for `key` when it is still after `since` (or at it, with `orAt`), else null: the entry is then let go. */
function stillYoung(key, since, orAt = false, ctime = true) {
	const entry = lastYoung.get(key);
	if (entry === undefined) return null;
	try {
		const st = lstatSync(entry);
		const at = ctime ? Math.max(st.birthtimeMs, st.ctimeMs, st.mtimeMs) : st.mtimeMs;
		if (orAt ? at >= since : at > since) return at;
	} catch {}
	lastYoung.delete(key);
	return null;
}

function holdYoung(key, path, entry) {
	if (entry === path) return;
	if (lastYoung.size >= LAST_YOUNG_MAX) lastYoung.clear();
	lastYoung.set(key, entry);
}

/** The time (ms) the folder `path` itself last changed when that is after `since`, else null; nothing inside it is read. */
function changedAtTop(path, since) {
	try {
		const st = lstatSync(path);
		const at = Math.max(st.mtimeMs, st.ctimeMs);
		return st.isDirectory() && at > since ? at : null;
	} catch {
		return null;
	}
}

/**
 * The time (ms) of the first change after `since` found in `path` or anything inside it but `skip`, Infinity when it
 * could not be read, or null when nothing changed after `since`. No link is followed.
 */
function changeAfter(path, since, skip, ctime = true) {
	const key = `${skip ? `${path}\0${skip}` : path}${ctime ? "" : "\0mtime"}`;
	const held = stillYoung(key, since, false, ctime);
	if (held !== null) return held;
	try {
		const stack = [path];
		while (stack.length) {
			const cur = stack.pop();
			const st = lstatSync(cur);
			const at = ctime ? Math.max(st.mtimeMs, st.ctimeMs) : st.mtimeMs;
			if (at > since) {
				holdYoung(key, path, cur);
				return at;
			}
			if (st.isDirectory()) for (const name of readdirSync(cur)) if (join(cur, name) !== skip) stack.push(join(cur, name));
		}
		return null;
	} catch {
		return Number.POSITIVE_INFINITY;
	}
}

/**
 * The time (ms) of a change after `since` in the worktree at `path`: in its files, or a checkout or commit in its git
 * folder. Infinity when that could not be read, null when nothing changed. The index is left out, since a
 * `git status`, ours included, rewrites it.
 */
async function worktreeChange(path, since, execImpl, skip) {
	const at = changeAfter(path, since, skip);
	if (at !== null) return at;
	try {
		const admin = await git(["-C", path, "rev-parse", "--absolute-git-dir"], execImpl);
		for (const f of ["HEAD", "logs/HEAD"].map((f) => join(admin, f))) {
			const changed = existsSync(f) ? changeAfter(f, since) : null;
			if (changed !== null) return changed;
		}
		return null;
	} catch {
		return Number.POSITIVE_INFINITY;
	}
}

/** True when the worktree at `path` had no change after `since` (worktreeChange). */
const idleLongEnough = async (path, since, execImpl, skip) => (await worktreeChange(path, since, execImpl, skip)) === null;

/**
 * Notes when a keep for a change at `at` (ms) can lift at the soonest: once that change is the idle days old. Only a
 * restart of the Mac or low space lifts it sooner: the first is in the walk's look and the second is noted too, so the
 * slow loop holds the keep until then without asking again (src/slow.mjs). A time that is not known notes nothing.
 */
function liftsAfter(it, at) {
	if (!Number.isFinite(at)) return;
	it.memo.liftsAt = at + idleMsOf(it);
	// When low space would lift it: the slow loop holds the keep through a turn to low space until then.
	it.memo.liftsAtLow = at + idleMsOf(it, true);
}

// ── Chrome copies ───────────────────────────────────────────────────────────

// The browser executable itself: the command up to its first option ends in
// the app's own binary name. An app that only names Chromium in its options
// (an Electron or CEF helper) is not a running Chrome.
const CHROME_EXEC_RE = /(?:^|\/)(?:Google Chrome|Chromium)$/;
const isChrome = (args) => CHROME_EXEC_RE.test(args.split(" -")[0].trimEnd());
// ps gives a start time to the second only: a Chrome this close to the copy's
// birth counts as started before it.
const PS_CLOCK_SLACK_MS = 5_000;

const chromeListsKnown = ({ look }) => (!Array.isArray(look?.openPaths) ? OPEN_FILES_FAILED : !Array.isArray(look?.procs) ? PROCESSES_FAILED : null);
const noOpenFile = ({ path, look }) => (holdsAny(look.openPaths, path) ? "a process has a file open inside" : null);
function noOlderChrome({ path, look }) {
	const st = lstatSync(path);
	// The later of birth and change time: a file system without birth times,
	// or a copy changed since, only makes more running Chromes count as older.
	const made = Math.max(st.birthtimeMs || 0, st.ctimeMs);
	// A Chrome whose start time cannot be read counts as older.
	return look.procs.some((p) => isChrome(argsOf(p)) && !(startOf(p) > made + PS_CLOCK_SLACK_MS)) ? "a Chrome started before it is running" : null;
}

// ── replaceable: caches ─────────────────────────────────────────────────────

const LOCKFILES = ["package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"];

// A developer cache downloads or builds again; it is worth removing only under the low mark.
/** A folder under 1 MB frees nothing worth the act, and a tool often makes it again at once. */
const worthRemoving = ({ path }) => (holdsBytes(path, RELIEF.backMinBytes) ? null : "it is under 1 MB, too small to free anything");
// A tool in daily use makes its cache again within minutes of its removal, so a cache whose newest file changed within this time stays.
export const DEV_CACHE_USED_MS = 60 * 60 * 1000;
function usedLately({ path, now = Date.now() }) {
	return changeAfter(path, now - DEV_CACHE_USED_MS, undefined, false) === null ? null : "a file in it changed within the last hour, or that could not be checked";
}
const spaceIsLow = ({ look }) => (look.lowSpace ? null : "space is not low");

const moduleListsKnown = ({ cwds, open }) => (!Array.isArray(cwds) || !Array.isArray(open) ? OPEN_FILES_FAILED : null);
// `orig` is the cache's own name, `path` where it is now (it may be set aside).
function noRepoLinks({ orig, repoPaths }) {
	for (const p of repoPaths) {
		const link = join(p, "node_modules");
		try {
			if (lstatSync(link).isSymbolicLink() && within(resolve(dirname(link), readlinkSync(link)), orig)) return "a repository links to it";
		} catch {
			// no node_modules there
		}
	}
	return null;
}
function noLockfileNeeds({ name, repoPaths }) {
	for (const p of repoPaths) {
		for (const f of LOCKFILES) {
			try {
				if (createHash("sha256").update(readFileSync(join(p, f))).digest("hex").startsWith(name.toLowerCase())) return "a repository's lockfile hash needs it";
			} catch {
				// no such lockfile
			}
		}
	}
	return null;
}
const noInstallRuns = ({ path, cwds, open }) => (dirHasLiveCwd(cwds, path) !== false || holdsAny(open, path) ? "in use, or an install runs in it" : null);

const openKnown = ({ open }) => (Array.isArray(open) ? null : OPEN_FILES_FAILED);
const noPlaywrightNeeds = ({ name, needed }) => (needed.has(name) ? "needed by an installed playwright" : null);
const buildNotInUse = ({ path, open }) => (holdsAny(open, path) ? "in use" : unreadableInside(path, open));

// ── owners ──────────────────────────────────────────────────────────────────

const sessionsReadable = ({ look }) => (Array.isArray(look.owners) ? null : "session records unreadable");

/** `yes`, `no` with its reason, or `not mine`, over every owner reader: one no is enough. */
async function askOwners(owners, item) {
	let answer = "not mine";
	let reader = null;
	for (const ask of owners) {
		const [said, why] = [await ask(item)].flat();
		if (said === "yes") {
			answer = "yes";
			reader ??= ask.reader ?? null;
		} else if (said !== "not mine") return { answer: "no", why: why ?? "its session is not over", reader: ask.reader ?? null };
	}
	return { answer, reader };
}

/** The session scratch folder `path` is inside, as an owner item, or null. */
function scratchSessionOf(path, scratchRoot) {
	if (!scratchRoot) return null;
	try {
		const root = realpathSync(scratchRoot);
		const real = realpathSync(path);
		if (!isInside(real, root)) return null;
		const [group, name] = real.slice(root.length + 1).split(sep);
		return name ? { path: join(root, group, name), id: name, shortScratch: group === "s" ? name : undefined } : null;
	} catch {
		return null;
	}
}

/**
 * Keeps an item whose session is not over; `memo.over` says whether a reader
 * knew it to be over. An item inside a session's scratch folder is kept by a
 * session of that folder that is not over.
 */
async function sessionOver(it) {
	const own = { path: it.path, id: it.id, shortScratch: it.shortScratch };
	// The scratch folder around an item can only keep it: its session being over proves nothing about the item.
	for (const [item, proves] of [[own, true], [scratchSessionOf(it.path, it.scratchRoot), false]]) {
		if (!item) continue;
		const { answer, why, reader } = await askOwners(it.look.owners, item);
		if (answer === "no") return why;
		if (proves && answer === "yes") {
			it.memo.over = true;
			it.memo.reader = reader;
			it.memo.agent ??= reader;
		}
	}
	return null;
}

// ── owner done: worktrees ───────────────────────────────────────────────────

const PROTECTED_BRANCHES = ["main", "master"];
export const protectedBranches = (defaultBranch) => new Set([...PROTECTED_BRANCHES, defaultBranch].filter(Boolean));

const gitAllows = ({ rec }) => (rec.locked ? "locked" : rec.prunable ? "registration only" : null);
const copyNotInUse = ({ path, look }) => inUse(path, look);
const notDefaultBranch = ({ rec, repo }) => (!rec.detached && repo.protectedBranches.has(rec.branch) ? "default branch" : null);

function isLinked({ path }) {
	try {
		return lstatSync(join(path, ".git")).isFile() ? null : "not a linked worktree";
	} catch {
		return "not a linked worktree";
	}
}

async function unownedIdle(it) {
	if (it.memo.over) return null;
	const at = await worktreeChange(it.path, backstopOf(it), it.execImpl);
	if (at === null) return null;
	liftsAfter(it, at);
	return "no session owns it, and it changed since the last restart and within the idle days, or that could not be checked";
}

// What a half-done operation keeps only in the worktree's own git folder.
const HALF_DONE = ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"];

/** A detached HEAD goes with its worktree, so a branch, tag or remote ref must hold it. */
const headHeld = async (dir, sha, execImpl) => (await git(["-C", dir, "for-each-ref", "--count=1", "--contains", sha, "refs/heads", "refs/tags", "refs/remotes"], execImpl)) !== "";

async function nothingOnlyHere({ rec, path, execImpl }) {
	const gitDir = await git(["-C", path, "rev-parse", "--absolute-git-dir"], execImpl);
	if (HALF_DONE.some((n) => existsSync(join(gitDir, n)))) return "a git operation is half done";
	return rec.detached && !(await headHeld(path, "HEAD", execImpl)) ? "detached HEAD that no ref holds" : null;
}

/**
 * What of a linked worktree's git state changes when a commit, checkout or
 * staging happens there, and its top folder; null when any part cannot be read.
 */
function fingerprint(path) {
	try {
		const gitDir = resolve(path, /^gitdir: (.+)$/m.exec(readFileSync(join(path, ".git"), "utf8"))[1].trim());
		const stamp = (p) => {
			const st = statSync(p);
			return `${st.mtimeMs}:${st.size}`;
		};
		const log = join(gitDir, "logs", "HEAD");
		return [readFileSync(join(gitDir, "HEAD"), "utf8").trim(), stamp(join(gitDir, "HEAD")), stamp(join(gitDir, "index")), existsSync(log) ? stamp(log) : "", statSync(path).mtimeMs].join("|");
	} catch {
		return null;
	}
}

/**
 * The keep a past status scan of a copy found, while its fingerprint holds, or
 * null. Asked before the idle walk too: a reused keep spares a walk of every
 * file of a copy that stays anyway. Only a keep is ever reused.
 */
function cachedKeep({ path, cache }, print = cache && fingerprint(path)) {
	const hit = print ? cache.data.verdicts[path] : undefined;
	// No cache (the check before a delete) means no hit: undefined === undefined must not pass.
	if (!hit || hit.print !== print) return null;
	cache.hit?.("verdicts");
	return hit.keep;
}

/**
 * The one git status scan of a copy. A keep it found is reused while the
 * fingerprint holds; the check before a delete passes no
 * cache, so it always looks again.
 */
export async function cleanCopy({ path, execImpl, cache, now }) {
	const before = cache && fingerprint(path);
	const kept = cachedKeep({ path, cache }, before);
	if (kept) return kept;
	const lines = await statusLines(path, execImpl);
	const why = filesThatKeep(lines) ?? nestedRepoOrLinkOut(path);
	if (cache) {
		delete cache.data.verdicts[path];
		if (why && lines !== null && before && fingerprint(path) === before) cache.data.verdicts[path] = { print: before, keep: why, at: now };
	}
	return why;
}

const worktreeGoes = (it) => ({ remove: `${it.memo.over ? "its session is over" : "no session owns it and it was unchanged since the last restart or for the idle days"}, it is clean, and the repository keeps its commits` });

// ── rebuildable folders ─────────────────────────────────────────────────────

async function rebuildable(it) {
	const { wt, name, rec, owned, lowSpace, cwds, open, execImpl } = it;
	if (!Array.isArray(cwds) || !Array.isArray(open)) return OPEN_FILES_FAILED;
	const st = lstatSync(join(wt, name));
	if (st.isSymbolicLink()) return "a link";
	if (!st.isDirectory()) return "not a directory";
	if (rec.locked) return "locked";
	if (rec.prunable) return "registration only";
	if (dirHasLiveCwd(cwds, wt) !== false || holdsAny(open, wt)) return "in use";
	const files = name === "node_modules" ? ["package.json", LOCKFILES.find((f) => existsSync(join(wt, f))) ?? "no-lockfile"] : ["Package.swift", "Package.resolved"];
	// An idle checkout's folder goes even with unsaved work, which stays untouched: only the folder is removed.
	if (it.now !== undefined && (await idleLongEnough(wt, backstopOf(it), execImpl, join(wt, name)))) {
		if (!files.every((f) => existsSync(join(wt, f)))) return "package file or lockfile missing";
		it.found.idle = true;
	}
	// Before any git run: an unowned worktree on a disk with room never goes.
	else if (!lowSpace && !owned) return "no owner and space is not low";
	else
		try {
			if (await git(["--no-optional-locks", "-C", wt, "status", "--porcelain", "--untracked-files=all"], execImpl)) return "unfinished: local changes";
		} catch {
			return "unfinished: local changes";
		}
	try {
		await git(["-C", wt, "check-ignore", "-q", name], execImpl);
	} catch {
		return "not ignored by git";
	}
	try {
		if (await git(["-C", wt, "ls-files", "--", name], execImpl)) return "git tracks files in it";
	} catch {
		return "git tracks files in it";
	}
	if (it.found.idle) return null;
	for (const f of files) {
		try {
			await git(["-C", wt, "ls-files", "--error-unmatch", "--", f], execImpl);
			if (await git(["--no-optional-locks", "-C", wt, "status", "--porcelain", "--", f], execImpl)) throw new Error("changed");
		} catch {
			return "package file or lockfile not committed and unchanged";
		}
	}
	return null;
}

// ── test folders ────────────────────────────────────────────────────────────

function testFolderDone({ path, pid, alive, open }) {
	if (!Array.isArray(open)) return OPEN_FILES_FAILED;
	if (alive(pid)) return `process ${pid} is running`;
	if (holdsAny(open, path)) return "a process has a file open inside";
	return unreadableInside(path, open);
}

// ── scratch ─────────────────────────────────────────────────────────────────

/**
 * One walk. A folder whose session is over goes whole, at once; any other
 * waits for the backstop. What the walk saw serves the checkout checks.
 */
function scratchWalk(it) {
	const seen = inspect(it.path, it.memo.over ? Number.POSITIVE_INFINITY : backstopOf(it), it.uid);
	if (seen.keep) {
		liftsAfter(it, seen.at);
		return seen.keep;
	}
	it.memo.seen = seen;
	it.found.bytes = seen.bytes;
	return null;
}

// Keeps a session's end lifts (question 2) and keeps the passing of time lifts (question 7): the slow loop never caches the first, and the second only for a while (slow.mjs).
sessionOver.question = 2;
scratchWalk.question = 7;

const scratchGoes = ({ memo }) => ({ remove: `${memo.over ? "its session is over" : "nothing in it changed since the last restart or for the idle days"}, nothing uses it, and no git copy inside holds unsaved work` });

// ── temp entries ────────────────────────────────────────────────────────────

export const HELD_OPEN = "a process has it open or works inside";
const LIVE_CHILD = "holds the folder of a running process";
/** The keep reasons a temp pass counts as "in use". */
export const IN_USE = new Set([HELD_OPEN, LIVE_CHILD]);
const TOO_YOUNG = "changed too recently";
const OTHER_USERS_FILE = "holds a file of another user";

// Names apps use for their own entries: never an unlisted leftover.
const APP_NAME_STARTS = [".", "com.", "org.", "net.", "io.", "notion.", "group.", "claude"];
const APP_NAMES = new Set(["homed", "temporaryitems"]);
const isAppName = (name) => {
	const n = name.toLowerCase();
	return APP_NAMES.has(n) || APP_NAME_STARTS.some((s) => n.startsWith(s));
};
// A listed prefix is the person's word that the entries are leftovers, an app's own name included.
const notAnAppName = ({ name, listed }) => (!listed && isAppName(name) ? "an app's own name" : null);

// A bare repository holds these three; its folder is not named `.git`.
const BARE_PARTS = ["head", "objects", "refs"];

// macOS file flags that make rm fail (uchg, schg, uappnd, sappnd, sunlnk), by the names find(1) knows.
const NO_REMOVE_FLAGS = "+uchg,schg,uappnd,sappnd,sunlnk";

// The paths under `part` that carry a flag forbidding rm, each ended by a NUL; no flags to read off macOS.
const findFlagged = (part) =>
	process.platform === "darwin" ? execFileSync("/usr/bin/find", [...part, "-flags", NO_REMOVE_FLAGS, "-print0", "-prune"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], maxBuffer: 64 * 1024 * 1024 }) : "";

const SYSTEM_PROTECTS = "the system protects it from removal";

/**
 * systemProtected() for many entries with one find for each chunk of them:
 * a Map from each entry checked to its answer. A chunk find could not read in
 * full is left out, so each of its entries is asked alone. `find` stands in
 * for find(1) in tests.
 */
export function systemProtectedMany(paths, chunk = 500, find = findFlagged) {
	const answers = new Map();
	for (let i = 0; i < paths.length; i += chunk) {
		const part = paths.slice(i, i + chunk);
		let out;
		try {
			out = find(part);
		} catch {
			continue;
		}
		const tops = new Set(part);
		for (const p of part) answers.set(p, false);
		for (let hit of out.split("\0").filter(Boolean)) {
			while (!tops.has(hit) && dirname(hit) !== hit) hit = dirname(hit);
			if (tops.has(hit)) answers.set(hit, true);
		}
	}
	return answers;
}

/** True when the file flags forbid removing `path` or anything inside it (macOS only; any failure to read them counts as not protected). */
export const systemProtected = (path) => systemProtectedMany([path]).get(path) === true;

/**
 * One walk of an unlisted entry: `{ keep }` with the reason it stays (and `at`, the time of the change found, when it
 * changed too recently), or
 * `{ isDir, checkouts, bares, bytes }`, the folders inside it that hold a `.git`,
 * those that are bare repositories and the space it takes. No link is followed;
 * a folder that cannot be read throws. `flags` holds answers of
 * systemProtectedMany() read just before; an entry it lacks is asked alone;
 * `false` reads no flags (the judge asks them last, only for a folder about to go).
 */
export function inspect(path, cutoff, uid, flags) {
	const top = lstatSync(path);
	if (!top.isDirectory() && !top.isFile()) return { keep: "a link, socket or pipe" };
	if (top.uid !== uid) return { keep: "owned by another user" };
	const young = stillYoung(path, cutoff, true);
	if (young !== null) return { keep: TOO_YOUNG, at: young };
	const checkouts = [];
	const bares = [];
	const stack = [[path, top, false]];
	// A file with several names takes its space once, and frees it only when every name is inside the entry.
	const linked = new Map();
	let bytes = 0;
	while (stack.length) {
		const [at, st, inGit] = stack.pop();
		const changed = Math.max(st.birthtimeMs, st.ctimeMs, st.mtimeMs);
		if (changed >= cutoff) {
			holdYoung(path, path, at);
			return { keep: TOO_YOUNG, at: changed };
		}
		if (st.dev !== top.dev) return { keep: "holds another volume" };
		// An installer's root-owned file: neither read nor removed.
		if (process.getuid && st.uid !== uid) return { keep: OTHER_USERS_FILE };
		const size = st.blocks === undefined ? st.size : st.blocks * 512;
		if (st.nlink < 2 || st.isDirectory()) bytes += size;
		else {
			const l = linked.get(st.ino) ?? { size, names: 0, nlink: st.nlink };
			l.names += 1;
			linked.set(st.ino, l);
		}
		if (!st.isDirectory()) continue;
		const names = readdirSync(at);
		const lower = new Set(names.map((n) => n.toLowerCase()));
		if (!inGit && basename(at).toLowerCase() !== ".git" && BARE_PARTS.every((n) => lower.has(n))) bares.push(at);
		for (const n of names) {
			const child = join(at, n);
			const isGit = n.toLowerCase() === ".git";
			if (isGit) checkouts.push(at);
			stack.push([child, lstatSync(child), inGit || isGit]);
		}
	}
	for (const l of linked.values()) if (l.names >= l.nlink) bytes += l.size;
	// One look at the whole tree, only for an entry that may go: a flag that forbids rm keeps it.
	if (flags !== false && (flags?.get(path) ?? systemProtected(path))) return { keep: SYSTEM_PROTECTS };
	return { isDir: top.isDirectory(), checkouts, bares, bytes };
}

/** The walk of an entry that may go: a session that is over (`age.over`) lets it go at once; anything else must be unchanged since `age.backstop`. */
const inspectEntry = (path, { over, backstop }, uid, flags) => inspect(path, over ? Number.POSITIVE_INFINITY : backstop, uid, flags);

/**
 * What the owner readers say of a temp entry, and so how it is walked:
 * `{ keep }`, or `{ over, backstop }` for `inspectEntry`. Without readers
 * (`owners` undefined) nothing is known.
 */
export async function tempAge({ path, owners, now, idleDays, bootMs, look }) {
	const backstop = backstopOf({ now, idleDays, bootMs, look });
	if (owners === undefined) return { over: false, backstop };
	if (owners === null) return { keep: "session records unreadable" };
	const { answer, why } = await askOwners(owners, { path });
	return answer === "no" ? { keep: why } : { over: answer === "yes", backstop };
}

async function entryAge(it) {
	const age = await tempAge(it);
	if (age.keep) return age.keep;
	it.age = age;
	return null;
}
entryAge.question = 2;

/** Why an entry itself stays, or null; what inspect saw goes to `found`. */
function looseAndFree(it) {
	const { path, name, uid, used, procs, rootForms, alive, flags } = it;
	const seen = inspectEntry(path, it.age, uid, flags);
	if (seen.keep) {
		liftsAfter(it, seen.at);
		return seen.keep;
	}
	if (used.has(name)) return HELD_OPEN;
	if (!Array.isArray(procs)) return "processes could not be checked";
	if (namedByProcess(procs, rootForms.map((r) => join(r, name)))) return "a live process names it";
	if (seen.isDir && holdsLiveChild(path, alive)) return LIVE_CHILD;
	Object.assign(it.found, { isDir: seen.isDir, bytes: seen.bytes });
	it.memo.seen = seen;
	return null;
}

// Git in a folder anyone may have written: no hook, no file monitor, no `ext::`
// remote, no index write (it would make the entry young), no prompt, and no
// variable that points git at another repository.
const GIT_SAFE = ["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "protocol.ext.allow=never"];
const GIT_POINTERS = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE", "GIT_CONFIG_PARAMETERS"];
// A repository's own settings that run a command, or make git look elsewhere.
const UNSAFE_KEY = /^(filter\.|include|url\.|credential\.|protocol\.|core\.(sshcommand|gitproxy|alternaterefscommand|worktree)$|remote\..*\.(uploadpack|receivepack|vcs|proxy)$)/;

export function guardedGit(execImpl) {
	return (cmd, args, opts) => {
		const env = { ...process.env, GIT_TERMINAL_PROMPT: "0" };
		for (const name of GIT_POINTERS) delete env[name];
		return execImpl(cmd, [...GIT_SAFE, ...args], { ...opts, env });
	};
}

const UNCHECKED = "a git checkout that could not be checked";
const NO_REMOTE = "a git checkout with no remote";
const NO_HEAD = "a git checkout whose git folder has no HEAD";

const isThere = (path) => {
	try {
		lstatSync(path);
		return true;
	} catch {
		return false;
	}
};

/**
 * True when the git folder of the checkout at `dir` has no HEAD: to git it is then no repository, and every git run
 * there only fails. macOS empties an old checkout in the temp folder so: the files go, the folders stay. Read before
 * any git run, as a keep that is about the folder: the slow loop caches it, and a failed git run it would ask again on
 * every walk. False when unsure: git then says.
 */
function headGone(dir) {
	const dotGit = join(dir, ".git");
	try {
		const st = lstatSync(dotGit);
		if (st.isDirectory()) return !isThere(join(dotGit, "HEAD"));
		// A linked worktree's `.git` file names its git folder.
		if (!st.isFile() || st.size > 4096) return false;
		const to = /^gitdir: (.+)$/m.exec(readFileSync(dotGit, "utf8"))?.[1]?.trim();
		return Boolean(to) && !isThere(join(resolve(dir, to), "HEAD"));
	} catch {
		return false;
	}
}

/**
 * True when the config file of the repository at `gitDir` names no remote and
 * pulls in no other file. Read before any git run: most copies made by a test
 * have none, and starting git in each takes minutes. False when unsure.
 */
function namesNoRemote(gitDir) {
	try {
		return !/^\s*\[(remote|include)/im.test(readFileSync(join(gitDir, "config"), "utf8"));
	} catch {
		return false;
	}
}

/** A clone or bare repository takes its worktrees' records with it: none may be outside the entry. */
async function worktreeOutside(dir, entry, run) {
	const trees = parseWorktreePorcelain(await git(["-C", dir, "worktree", "list", "--porcelain"], run));
	// The first is the repository itself.
	return trees.slice(1).some((t) => !t.prunable && !within(t.path, entry));
}

/**
 * The unsaved work of every git checkout and bare repository inside the entry;
 * the linked worktrees git must remove first go to `found.worktrees`. Every
 * one's settings are read before any status runs.
 */
async function checkoutsSaved(it) {
	const { path: entry, realRoot, execImpl } = it;
	const { checkouts, bares } = it.memo.seen;
	const run = guardedGit(execImpl);
	// A clone or bare repository with no remote holds its commits alone: it stays.
	if (checkouts.some((dir) => namesNoRemote(join(dir, ".git"))) || bares.some(namesNoRemote)) return NO_REMOTE;
	if (checkouts.some(headGone)) return NO_HEAD;
	for (const dir of [...checkouts, ...bares]) {
		if (!bares.includes(dir)) {
			const dotGit = lstatSync(join(dir, ".git"));
			if (!dotGit.isDirectory() && !dotGit.isFile()) return UNCHECKED;
		}
		const keys = (await git(["-C", dir, "config", "--list", "--show-scope", "--name-only"], run)).split("\n");
		const unsafe = keys.some((line) => {
			const [scope, key = ""] = line.split("\t");
			return (scope === "local" || scope === "worktree") && UNSAFE_KEY.test(key);
		});
		if (unsafe) return "git settings that run a command or point elsewhere";
	}
	const worktrees = [];
	// Then each clone's commits are looked up on its remotes' tracking branches.
	const remote = [];
	for (const dir of checkouts) {
		const [top, ...gitDirs] = (await git(["-C", dir, "rev-parse", "--show-toplevel", "--git-dir", "--git-common-dir"], run)).split("\n");
		if (realpathSync(top) !== realpathSync(dir)) return UNCHECKED;
		const files = filesThatKeep(await readStatus(dir, run));
		if (files) return files === DIRTY_REASON ? "a git checkout with local changes" : `a git checkout with ${files}`;
		const [gitDir, commonDir] = gitDirs.map((p) => realpathSync(resolve(dir, p)));
		const linked = gitDir !== commonDir && lstatSync(join(dir, ".git")).isFile();
		if (linked) {
			if (existsSync(join(gitDir, "locked"))) return "a locked git worktree";
			if (HALF_DONE.some((n) => existsSync(join(gitDir, n)))) return "a git checkout with a half-done operation";
			worktrees.push({ dir, commonDir });
			// Its repository stays outside the entry, and a branch stays in it.
			if (!within(commonDir, realpathSync(entry))) {
				const onBranch = await git(["-C", dir, "symbolic-ref", "-q", "HEAD"], run).catch(() => "");
				if (!onBranch && !(await headHeld(dir, "HEAD", run))) return "a git checkout with a detached HEAD that no ref holds";
				continue;
			}
		} else if (await worktreeOutside(dir, entry, run)) return "a git checkout with a worktree outside it";
		// A linked worktree's branch stays; a clone takes every branch and stash with it.
		remote.push({ dir, revs: linked ? ["HEAD"] : ["--all", "HEAD"] });
	}
	for (const dir of bares) {
		if (realpathSync(await git(["-C", dir, "rev-parse", "--absolute-git-dir"], run)) !== realpathSync(dir)) return UNCHECKED;
		if (await worktreeOutside(dir, entry, run)) return "a git checkout with a worktree outside it";
		remote.push({ dir, revs: ["--all", "HEAD"] });
	}
	for (const { dir } of remote) if (!(await git(["-C", dir, "remote"], run))) return NO_REMOTE;
	for (const { dir, revs } of remote) {
		// A remote anywhere in the swept folder may go in the same pass, so it holds nothing.
		if ((await commitsMissingFromRemote(dir, run, { revs, doomed: realRoot, anyOnly: true })) !== 0) return "a git checkout with commits no remote that still exists holds, or git could not say";
	}
	// Deepest first, so no worktree is removed from under another.
	it.found.worktrees = worktrees.sort((a, b) => b.dir.length - a.dir.length);
	return null;
}

// git takes a while: look at the entry again.
const stillLooseAfterGit = (it) => (it.memo.seen.checkouts.length || it.memo.seen.bares.length ? looseAndFree(it) : null);

// ── plain copies ────────────────────────────────────────────────────────────

/** Bytes of one file, hashed as a git blob in pieces, so a large file never sits whole in memory. */
function blobHash(path, size, algo) {
	const h = createHash(algo).update(`blob ${size}\0`);
	const fd = openSync(path, "r");
	try {
		const buf = Buffer.alloc(1 << 20);
		let n;
		while ((n = readSync(fd, buf, 0, buf.length, null)) > 0) h.update(buf.subarray(0, n));
	} finally {
		closeSync(fd);
	}
	return h.digest();
}

/**
 * The git tree id (`algo` sha1 or sha256) of the folder `dir` as git would
 * store it, with the cache folders git ignores left out and empty folders
 * dropped; null for an empty folder. Throws on a file git cannot store (a
 * socket, a pipe). No link is followed: a link is stored as its target, as git does.
 */
export function folderTreeId(dir, algo = "sha1") {
	const entries = [];
	for (const ent of readdirSync(dir, { withFileTypes: true })) {
		if (CACHE_SEGMENTS.has(ent.name)) continue;
		const p = join(dir, ent.name);
		const st = lstatSync(p);
		let mode;
		let id;
		if (st.isSymbolicLink()) {
			const target = Buffer.from(readlinkSync(p));
			[mode, id] = ["120000", createHash(algo).update(`blob ${target.length}\0`).update(target).digest()];
		} else if (st.isDirectory()) {
			const sub = folderTreeId(p, algo);
			if (!sub) continue;
			[mode, id] = ["40000", Buffer.from(sub, "hex")];
		} else if (st.isFile()) [mode, id] = [st.mode & 0o100 ? "100755" : "100644", blobHash(p, st.size, algo)];
		else throw new Error("a file git cannot store");
		// git orders a folder as if its name ended in a slash.
		entries.push({ key: Buffer.from(mode === "40000" ? `${ent.name}/` : ent.name), head: Buffer.from(`${mode} ${ent.name}\0`), id });
	}
	if (!entries.length) return null;
	const body = Buffer.concat(entries.sort((a, b) => Buffer.compare(a.key, b.key)).flatMap((e) => [e.head, e.id]));
	return createHash(algo).update(`tree ${body.length}\0`).update(body).digest("hex");
}

const noGitLink = ({ path }) => (existsSync(join(path, ".git")) ? "it has a git link" : null);

function plainIdle(it) {
	const at = changeAfter(it.path, backstopOf(it));
	if (at === null) return null;
	liftsAfter(it, at);
	return "something in it changed since the last restart and within the idle days, or that could not be checked";
}
plainIdle.question = 7;
unownedIdle.question = 7;

const noNestedOrLinkOut = ({ path }) => nestedRepoOrLinkOut(path);

export const UNMATCHED_COPY = "its files match no commit on the remote";

/**
 * The first commit on a remote branch whose tree is `tree`, or null: the history is read as git prints it, a chunk at a
 * time, and the read ends at the match, so a repository of a million commits is never held as one text or one list of lines.
 */
export function commitOfTree(repoPath, tree, { cmd = "git", timeoutMs = 60_000 } = {}) {
	const env = { ...process.env, GIT_TERMINAL_PROMPT: "0" };
	for (const name of GIT_POINTERS) delete env[name];
	return new Promise((done, fail) => {
		const child = spawn(cmd, [...GIT_SAFE, "-C", repoPath, "log", "--remotes", "--format=%T %H"], { env, stdio: ["ignore", "pipe", "ignore"] });
		const want = `${tree} `;
		let rest = "";
		let found = null;
		let over = false;
		const timer = setTimeout(() => {
			over = true;
			child.kill();
		}, timeoutMs);
		const take = (line) => {
			if (found === null && line.startsWith(want)) found = line.slice(want.length).trim();
		};
		child.stdout.setEncoding("utf8");
		child.stdout.on("data", (chunk) => {
			const parts = (rest + chunk).split("\n");
			rest = parts.pop();
			for (const line of parts) take(line);
			if (found !== null) child.kill();
		});
		child.on("error", (e) => {
			clearTimeout(timer);
			fail(e);
		});
		child.on("close", (code) => {
			clearTimeout(timer);
			take(rest);
			if (found !== null) return done(found);
			// A history git could not print whole proves nothing about a missing match.
			return code === 0 && !over ? done(null) : fail(new Error(over ? "git log timed out" : `git log exited ${code}`));
		});
	});
}

/**
 * The copy's files, all of them, are the tree of one commit the known
 * repository has from its remote, and that remote still exists and holds it.
 */
async function matchesPushedCommit(it) {
	const { path, repo, execImpl } = it;
	const run = guardedGit(execImpl);
	const algo = (await git(["-C", repo.realRepo, "rev-parse", "--show-object-format"], run).catch(() => "sha1")) || "sha1";
	const tree = folderTreeId(path, algo);
	if (!tree) return "an empty folder";
	const commit = await commitOfTree(repo.realRepo, tree);
	if (!commit) return UNMATCHED_COPY;
	if ((await commitsMissingFromRemote(repo.realRepo, run, { revs: [commit], anyOnly: true })) !== 0) return "the commit it matches is on no remote that still exists, or git could not say";
	it.found.commit = commit;
	return null;
}

const plainCopyGoes = ({ found }) => ({ remove: `a plain copy whose files all match commit ${found.commit.slice(0, 12)} on the remote, unchanged since the last restart or for the idle days, and nothing uses it` });

// ── registered rules: the eight questions ───────────────────────────────────

const execFileP = promisify(execFile);

// A lock a program holds in a folder: never a package manager's lockfile, which only lists versions.
const LOCK_NAME = /(?:\.lock|^lock|^singletonlock)$/i;
function lockInside(path) {
	return readdirSync(path).some((n) => LOCK_NAME.test(n) && !LOCKFILES.includes(n)) ? "a lock is held inside" : null;
}

/** The git checkouts and bare repositories inside a folder, its top included; no link is followed. */
function gitCopiesIn(path) {
	const checkouts = [];
	const bares = [];
	const stack = [path];
	while (stack.length) {
		const at = stack.pop();
		const ents = readdirSync(at, { withFileTypes: true });
		const lower = new Set(ents.map((e) => e.name.toLowerCase()));
		if (basename(at).toLowerCase() !== ".git" && BARE_PARTS.every((n) => lower.has(n))) bares.push(at);
		for (const e of ents) {
			if (e.name.toLowerCase() === ".git") checkouts.push(at);
			else if (e.isDirectory()) stack.push(join(at, e.name));
		}
	}
	return { checkouts, bares };
}

/**
 * Why a folder's work is not saved, checked by its kind, or null when it is. A folder holding a git checkout or bare
 * repository: by plain git, nothing uncommitted and every commit on a remote that still exists. A plain copy of a known
 * repository (`repo`): its files match a pushed commit. Any other folder, a rebuildable cache among them, holds no git
 * work; a cache goes by being rebuildable, under pressure (question 8). No host is asked.
 */
export async function workSaved(it) {
	it.memo ??= {};
	it.found ??= {};
	const execImpl = it.execImpl ?? execFileP;
	it.memo.seen = gitCopiesIn(it.path);
	if (it.memo.seen.checkouts.length || it.memo.seen.bares.length) return checkoutsSaved({ ...it, realRoot: it.realRoot ?? realpathSync(it.path), execImpl });
	if (it.repo) return matchesPushedCommit({ ...it, execImpl });
	return null;
}

/** The keep of a folder no owner is known for that changed lately: the backstop lets it go once unchanged long enough. */
export const BACKSTOP_KEEP = "no owner is known, and it changed since the last restart and within the idle days";

/** What the pressure on a subject is read from, and how it is named in a reason. */
const PRESSURE = { folder: ["lowSpace", "space is not low"], process: ["memHot", "memory is not hot"] };

/** True when `entry` of the protected list covers the item: a path holds it or sits in it, a name is in its command. */
function protects(entry, it, folder) {
	if (typeof entry !== "string" || !entry) return false;
	if (folder) return entry.startsWith("/") && (within(it.path, entry) || within(entry, it.path));
	return typeof it.command === "string" && it.command.includes(entry);
}

/**
 * The questions the one judge asks of every rule's candidate, in order; the first keep wins, and a check that fails
 * or cannot run keeps. Each answers null to go on, a string to keep, or a verdict. `memo.owner` carries what the owner
 * questions found: "over", "alive", "unknown" (the backstop decides) or "none" (the rule says it has no owner).
 */
function questions(kind, { rule, marks }) {
	const folder = rule.subject === "folder";
	const [pressureKey, noPressure] = PRESSURE[rule.subject];
	const ask = (n, name, fn) => Object.defineProperty(Object.assign(fn, { question: n }), "name", { value: `${kind} ${name}` });
	return [
		ask(1, "owner readable", ({ look }) => {
			if (rule.owner === "session") return Array.isArray(look?.owners) ? null : "its owner cannot be read: session records unreadable";
			if (rule.owner === "parent") return Array.isArray(look?.procs) ? null : "its owner cannot be read: the process list is unknown";
			return null;
		}),
		ask(2, "owner alive", async (it) => {
			let answer;
			let why;
			if (rule.owner === "none") answer = "none";
			else if (rule.owner === "parent") [answer, why] = [processOwner({ procs: it.look.procs })({ pid: it.pid, sessionPid: it.sessionPid })].flat();
			else {
				for (const [item, proves] of [[{ path: it.path, id: it.id, shortScratch: it.shortScratch }, true], [folder && scratchSessionOf(it.path, it.scratchRoot), false]]) {
					if (!item) continue;
					it.memo.session ??= item.id;
					const said = await askOwners(it.look.owners, item);
					if (said.answer !== "not mine") it.memo.agent ??= said.reader;
					if (said.answer === "no") [answer, why] = ["no", said.why];
					else if (proves) answer = said.answer;
					if (answer === "no") break;
				}
			}
			if (answer === "not mine" && !folder) return "the process is no longer in the list";
			if (answer === "no") {
				// A process with a live owner is never ended: it is paused when CPU is hot or memory stays hot, else kept (asked after 6).
				// A folder with a live owner is kept, unless it can be rebuilt: then only pressure lets it go.
				if (folder && !rule.rebuildable) return `its owner is alive: ${why ?? "its session is not over"}`;
				it.memo.ownerWhy = why;
			}
			it.memo.owner = { yes: "over", no: "alive", none: "none" }[answer] ?? "unknown";
			return null;
		}),
		// A rule's own early checks (cheap, and never cleared by time) come before the backstop, so their reason is the one given.
		...(rule.checks ?? []).filter((c) => c.early).map((c) => Object.assign(c, { question: c.question ?? 6 })),
		// Most of a walk is folders no owner knows that changed lately: the folder's own times say so in one stat, before
		// the open-file, process and git questions that would only keep it too.
		ask(7, "changed lately", (it) => {
			if (!folder || it.memo.owner !== "unknown") return null;
			const at = changedAtTop(it.path, backstopOf(it));
			if (at === null) return null;
			// It cannot lift before that change is the idle days old (or the Mac restarts): the slow loop holds it until then.
			liftsAfter(it, at);
			return BACKSTOP_KEEP;
		}),
		ask(3, "in use", (it) => (folder ? (inUse(it.path, it.look) ?? lockInside(it.path) ?? unreadableInside(it.path, it.look.openPaths ?? {})) : null)),
		ask(4, "unsaved work", (it) => (folder ? workSaved(it) : null)),
		ask(5, "protected", (it) => {
			const list = it.look.protected ?? [];
			if (!Array.isArray(list)) return "the protected list cannot be read";
			const hit = list.find((e) => protects(e, it, folder));
			return hit ? `it is protected (${hit})` : null;
		}),
		ask(6, "safe to touch", (it) => {
			const uid = it.uid ?? platform.userId();
			// The file flags cost one find(1) of the whole tree: they are read last, below, only for a folder about to go.
			if (folder) {
				const seen = plainDir(it) ?? inspect(it.path, Number.POSITIVE_INFINITY, uid, false);
				if (typeof seen === "string" || seen.keep) return seen.keep ?? seen;
				// The space it takes, for relief (largest first) and the act line: no `du` runs for it.
				it.found.bytes = seen.bytes;
				return null;
			}
			if (!(it.pid > 1)) return "a system process";
			if (it.uid === undefined) return "its user cannot be read";
			return it.uid === platform.userId() ? null : "a process of another user";
		}),
		...(rule.checks ?? []).filter((c) => !c.early).map((c) => Object.assign(c, { question: c.question ?? 6 })),
		ask(6, "busy", (it) => {
			if (folder || it.memo.owner !== "alive") return null;
			const why = it.memo.ownerWhy ?? "its parent process runs";
			// Memory that stays hot past the spell's pause mark (src/spells.mjs) pauses it too, so the spell ends.
			const hot = it.look.cpuHot ? "CPU is hot" : it.look.memLong ? "memory has stayed hot" : null;
			if (!hot || rule.act === "name") return `its owner is alive: ${why}`;
			return { pause: `its owner is alive (${why}) and ${hot}: paused, never ended`, act: "pause" };
		}),
		ask(7, "idle", (it) => {
			const own = rule.idle(it, marks);
			if (own) return own;
			if (!folder || it.memo.owner !== "unknown") return null;
			const at = changeAfter(it.path, backstopOf(it));
			if (at === null) return null;
			// It cannot lift before that change is the idle days old (or the Mac restarts): the slow loop holds it until then.
			liftsAfter(it, at);
			return BACKSTOP_KEEP;
		}),
		ask(8, "rebuildable", (it) => (it.memo.owner !== "over" && rule.rebuildable && !it.look[pressureKey] ? `it can be rebuilt, and ${noPressure}` : null)),
		ask(6, "system flags", (it) => (folder && systemProtected(it.path) ? SYSTEM_PROTECTS : null)),
		(it) => {
			// What a rule reaches under a session is rebuildable: it goes under pressure alone.
			if (it.memo.reach) return { remove: `rule ${kind}: ${rule.about}; under ${it.memo.reach}, it can be rebuilt and memory is hot`, act: rule.act, rebuildable: true, waste: false };
			// Waste goes on every run; a thing kept only for being rebuildable goes under pressure alone.
			const waste = it.memo.owner === "over" || !rule.rebuildable;
			const why = { over: "its owner is gone", alive: "it can be rebuilt and there is pressure", unknown: "no owner is known and it is idle past the backstop", none: "it is idle past its mark" }[it.memo.owner];
			const rest = folder ? ", nothing uses it, nothing in it is saved only here, it is not protected and it is safe to touch" : "";
			return { remove: `rule ${kind}: ${rule.about}; ${why}${rest}`, act: rule.act, rebuildable: rule.rebuildable, waste };
		},
	];
}

/**
 * What no rule matches: a folder in the temp, scratch and code folders is judged by the owner questions and the
 * backstop alone; a process is only named, since ending an unknown process is unsafe.
 */
export const NO_RULE = {
	"no-rule-folder": {
		name: "no-rule-folder",
		about: "a folder no rule matches",
		subject: "folder",
		owner: "session",
		rebuildable: false,
		act: "remove",
		idle: () => null,
		checks: [Object.assign(Object.defineProperty(({ path }) => (isAppName(basename(path)) ? "an app's own name" : null), "name", { value: "no-rule-folder app name" }), { early: true })],
	},
	"no-rule-process": { name: "no-rule-process", about: "a process no rule matches", subject: "process", owner: "parent", rebuildable: false, act: "name", idle: () => null },
};

let ruleView = () => null;

/**
 * The judge runs every registered rule (src/rules.mjs): `view()` gives the registry's current
 * `{ rules: Map(name -> { rule, on, marks }) }`, read at each judgement, so a switch or mark changed by the user's
 * file counts at once.
 */
export function useRules(view) {
	ruleView = view ?? (() => null);
}

/**
 * What no rule touches (src/protected.mjs): a folder in or holding one the rules never reach, in code, and a process
 * on the protected list, from the rules config. It is question 5, "is it protected?", but it is asked first: it costs
 * no probe, and a never-reached folder (the home folder, Downloads) must not be walked by the questions before it.
 * The verdict is the same as asking it in order: a keep is a keep.
 */
function untouchable(list, rule) {
	return (it) => {
		const never = typeof it.path === "string" ? neverReached(it.path) : null;
		if (never) return `no rule reaches ${never}`;
		if (typeof it.pid !== "number") return null;
		// What an entry matches itself (a session, an app) is never touched; what is only under one may be, in a memory spell.
		const own = protectedBy(it, [], list);
		if (own) return `on the protected list: ${own}`;
		const by = protectedBy(it, it.look?.procs, list);
		if (!by) return null;
		// A rule whose finds are by shape a session's spare parts (`inSessions`) reaches under it in a memory spell (the
		// kernel's pressure at warn or critical, never CPU heat): what it finds there goes as a rebuildable thing,
		// largest first, only until memory is cool again.
		if (rule.inSessions && it.look?.memSpell) return void (it.memo.reach = by);
		return `on the protected list: ${by}`;
	};
}

/** The acts that only slow a process or let it go on, and are undone by the next pass: Virama's bulk-work steps. */
const GENTLE_ACTS = new Set(["lower", "pause", "resume"]);

/**
 * The protected list as a rule with a gentle act reads it: an entry guards the process it matches, never the processes
 * under it, since those steps exist to slow the bulk work a session starts (its test runs, its builds).
 */
const gentle = (rule, list) => (GENTLE_ACTS.has(rule.act) && Array.isArray(list) ? list.map((e) => (e?.tree ? { ...e, tree: false } : e)) : list);

/** True when `rule` keeps the checks it was carried over with (a judge kind, or `ownChecks`) in place of the questions. */
const provenChecks = (rule) => typeof rule.judge === "string" || rule.ownChecks === true;

/**
 * The checks of a rule carried over from an older tool with checks proven there: its judge kind's checks (which read
 * the owner themselves), then its own (an `ownChecks` rule has no owner), then idle. A rebuildable thing it lets go is not waste: it
 * goes only under pressure, as the questions have it.
 */
function proven(kind, { rule, marks }) {
	const named = (name, fn) => Object.defineProperty(fn, "name", { value: `${kind} ${name}` });
	return [
		...(rule.judge ? KINDS[rule.judge] : []),
		...(rule.checks ?? []),
		named("idle", (it) => rule.idle(it, marks)),
		// Only the questions reach under a protected session (untouchable above): here it stays protected.
		(it) => (it.memo.reach ? `on the protected list: ${it.memo.reach}` : { remove: `rule ${kind}: ${rule.about}, its owner is gone or it is idle`, act: rule.act, rebuildable: rule.rebuildable, waste: !rule.rebuildable }),
	];
}

/** The questions for the registered rule `kind` (or a NO_RULE kind), or null when none has that name. */
function ruleChecks(kind) {
	const view = ruleView();
	const entry = view?.rules?.get(kind) ?? (Object.hasOwn(NO_RULE, kind) ? { rule: NO_RULE[kind], on: true, marks: {} } : null);
	if (!entry) return null;
	const { on, marks } = entry;
	const named = (name, fn) => Object.defineProperty(fn, "name", { value: `${kind} ${name}` });
	return [
		Object.assign(named("protected", untouchable(gentle(entry.rule, view?.protected ?? DEFAULT_PROTECTED), entry.rule)), { question: 5 }),
		named("switch", (it) => {
			it.marks = marks;
			return on ? null : "its rule is off";
		}),
		...(provenChecks(entry.rule) ? proven(kind, entry) : questions(kind, entry)),
	];
}

// ── which checks each kind needs ────────────────────────────────────────────

/** A service (an Apple launchd job) or a system process the guards would end, pause or restart: it must be named. */
function serviceKnown(it) {
	return typeof it.label === "string" && it.label ? null : "the service cannot be read";
}

/** A service on the protected list (src/protected.mjs) is never ended, paused or restarted; a list that cannot be read keeps. */
function serviceNotProtected(it) {
	const list = it.look?.protected;
	if (!Array.isArray(list)) return "the protected list cannot be read";
	const hit = protectedBy({ pid: it.pid, command: it.command ?? it.label }, [], list);
	return hit ? `it is protected (${hit})` : null;
}

/**
 * Asks the judge whether a service or a system process (`{ label, pid?, command? }`) may be ended, paused or
 * restarted by a guard. Gives `{ keep }` or `{ remove: true }`; the guard acts only on the second.
 */
export const judgeService = (item, look = {}) => judge("service", { ...item, look: { protected: ruleView()?.protected ?? DEFAULT_PROTECTED, ...look } });

const KINDS = {
	service: [serviceKnown, serviceNotProtected],
	chrome: [chromeListsKnown, plainDir, noOpenFile, noOlderChrome],
	vm: [notInUse],
	devCache: [spaceIsLow, plainDir, worthRemoving, notInUse, ({ path, look }) => unreadableInside(path, look.openPaths), usedLately],
	uvEntry: [spaceIsLow, plainDir, notInUse, ({ path, look }) => unreadableInside(path, look.openPaths), uvEntryFree],
	moduleCache: [moduleListsKnown, noRepoLinks, noLockfileNeeds, noInstallRuns],
	playwright: [openKnown, noPlaywrightNeeds, buildNotInUse],
	rebuildable: [rebuildable],
	testFolder: [testFolderDone],
	worktree: [sessionsReadable, isLinked, gitAllows, sessionOver, notDefaultBranch, copyNotInUse, nothingOnlyHere, cachedKeep, unownedIdle, cleanCopy, worktreeGoes],
	scratch: [plainDir, sessionsReadable, sessionOver, scratchWalk, notInUse, ({ path, look }) => unreadableInside(path, look.openPaths), checkoutsSaved, scratchGoes],
	temp: [notAnAppName, entryAge, looseAndFree, checkoutsSaved, stillLooseAfterGit],
	plainCopy: [plainDir, noGitLink, sessionsReadable, sessionOver, copyNotInUse, ({ path, look }) => unreadableInside(path, look.openPaths), plainIdle, noNestedOrLinkOut, matchesPushedCommit, plainCopyGoes],
};

/** The kinds the judge holds itself: a rule file may not take one of these names. */
export const JUDGE_KINDS = [...Object.keys(KINDS), ...Object.keys(NO_RULE)];
/** Each kind's checks, in order, for a rule that runs them with checks of its own around them. */
export const JUDGE_CHECKS = Object.freeze(Object.fromEntries(Object.entries(KINDS).map(([k, v]) => [k, Object.freeze([...v])])));
