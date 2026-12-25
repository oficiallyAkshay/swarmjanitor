/**
 * test/_lib/folder-cases.mjs — the recorded cases of the folder rules (test/cases/*.json with a `tree`). A case is plain
 * data a Rust engine can read too: a folder tree planted under a made-up root, the seams the rule reads (`ctx`, `marks`),
 * what the judge sees (`openFiles`, `cwds`, `processes`, `lowSpace`) and, for each item the rule finds, the verdict it must give.
 *
 *   { id, rule, tree: [{ path, type?: "dir"|"file"|"link"|"repo", to?, ageDays?, content?, bytes?, ignore?, tracked? }], ctx?, marks?, now?,
 *     alive?: [pid], openFiles?: [path], cwds?: [path], processes?: [{ pid, command }], lowSpace?: bool, boards?: [{ runs: { id: state } } | { tickets: { id: stage } }] (tickets: a board whose `work` folder is `work` under the root),
 *     expect: [{ path, verdict: "go", act } | { path, verdict: "keep", reason }], left: [path] }
 *
 * A git scene: a `repo` may have a `remote` (a bare clone at that path, which the repo then fetches, as after a push) and `worktrees`
 * ([{ path, branch?, detached?, push?, locked?, changed?: { name: text }, untracked?: { name: text } }], each a linked worktree
 * with one commit of its own). `registry` ({ baseRepo, listed?: [path] }) is the desktop app's worktree registry and `sessions`
 * ([{ cwd, archived }]) its session records; with either, the owners read them. `uv` ({ cacheDir, holders?: [pid] }) is a uv
 * whose cache is that folder and whose lock those processes hold; `uv` rules read it in place of the real uv.
 *
 * Every path is relative to the root; a `repo` is a git checkout with one commit (`ignore`: the names its .gitignore holds; `tracked`: files it commits, `{ name: text }`). `$ROOT` in a string of `ctx`, `marks`, `content` or `to` stands for the root. A key of
 * `ctx` that ends in `Re` is a pattern. `ageDays` is how old the entry's modified time is when the judge runs (default 60);
 * the judge runs `laterDays` (default 40) after the files were written, so that is also how old their change time is.
 * `bootedDaysAgo` (default 30) is when the Mac last started. `left` lists the tree entries the rule does not find.
 */

import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { openCache } from "../../src/cache.mjs";
import { judge } from "../../src/judge.mjs";
import { loadOwners } from "../../src/owners/index.mjs";
import { isAlive } from "../../src/proc.mjs";
import { boardOwner } from "../../src/owners/board.mjs";
import { platform } from "../../src/platform/index.mjs";
import { git } from "./git.mjs";
import { board, workBoard } from "./plant.mjs";

const DAY = 86_400_000;

const fill = (v, root) => {
	if (typeof v === "string") return v.replaceAll("$ROOT", root);
	if (Array.isArray(v)) return v.map((x) => fill(x, root));
	if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k.endsWith("Re") && typeof x === "string" ? new RegExp(x) : fill(x, root)]));
	return v;
};

function plantWorktrees(root, repo, worktrees) {
	const path = join(root, repo.path);
	for (const w of worktrees) {
		const at = join(root, w.path);
		mkdirSync(dirname(at), { recursive: true });
		const branch = w.branch ?? `claude/${basename(w.path)}`;
		if (w.detached) git(path, "worktree", "add", "-q", "--detach", at, "trunk");
		else git(path, "worktree", "add", "-q", "-b", branch, at, "trunk");
		writeFileSync(join(at, `${basename(w.path)}.wt.txt`), "w\n");
		git(at, "add", ".");
		git(at, "commit", "-q", "-m", "wt");
		// Pushed by a fetch into the bare remote, so no push hook of the machine runs.
		if (repo.remote && w.push !== false && !w.detached) {
			git(join(root, repo.remote), "fetch", "-q", path, `${branch}:${branch}`);
			git(path, "fetch", "-q", "origin");
		}
		if (w.locked) git(path, "worktree", "lock", at);
		for (const [name, text] of Object.entries(w.changed ?? {})) writeFileSync(join(at, name), text);
		for (const [name, text] of Object.entries(w.untracked ?? {})) writeFileSync(join(at, name), text);
	}
}

function plant(root, tree, now) {
	for (const e of tree) {
		if (e.type === "worktree") continue;
		const path = join(root, e.path);
		mkdirSync(dirname(path), { recursive: true });
		if (e.type === "link") symlinkSync(e.to.replaceAll("$ROOT", root), path);
		else if (e.type === "repo") {
			// A git checkout with one commit; what its entries ignore is `ignore`, so a folder of them is no local change.
			mkdirSync(path, { recursive: true });
			writeFileSync(join(path, ".gitignore"), `${(e.ignore ?? []).join("\n")}\n`);
			git(path, "init", "-q", "-b", "trunk");
			for (const [name, text] of Object.entries(e.tracked ?? {})) writeFileSync(join(path, name), text);
			git(path, "add", ".");
			git(path, "commit", "-q", "-m", "init");
			if (e.remote) {
				const remote = join(root, e.remote);
				mkdirSync(dirname(remote), { recursive: true });
				// A bare clone and a fetch stand in for a push, so no push hook of the machine runs.
				execFileSync("git", ["clone", "-q", "--bare", path, remote]);
				git(path, "remote", "add", "origin", remote);
				git(path, "fetch", "-q", "origin");
			}
			if (e.worktrees) plantWorktrees(root, e, e.worktrees);
		} else if (e.type === "file") writeFileSync(path, e.bytes ? "x".repeat(e.bytes) : (e.content ?? "x").replaceAll("$ROOT", root));
		else mkdirSync(path, { recursive: true });
	}
	// Ages last, so a folder keeps the time set for it after its children are written.
	for (const e of tree) {
		if (e.type === "link") continue;
		const at = new Date(now - (e.ageDays ?? 60) * DAY);
		utimesSync(join(root, e.path), at, at);
	}
}

/** What the Node engine says of folder case `c`: `{ expect, left }`, the paths relative to the root. */
export async function judgeFolderCase(c, registry) {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "case-")));
	// The judge runs `laterDays` after the files were written: a file's own change time (which no program can set) is that old.
	const now = Date.now() + (c.laterDays ?? 40) * DAY;
	try {
		plant(root, c.tree, now);
		const boards = (c.boards ?? []).map((b) => (b.tickets ? workBoard(root, b.tickets) : board(root, b.runs)));
		const { rule, marks } = registry.current().rules.get(c.rule);
		const sessionsDir = join(root, "sessions");
		let registryPath;
		if (c.registry || c.sessions) {
			mkdirSync(join(sessionsDir, "account", "org"), { recursive: true });
			(c.sessions ?? []).forEach((s, i) => writeFileSync(join(sessionsDir, "account", "org", `local_${i}.json`), JSON.stringify({ cwd: join(root, s.cwd), isArchived: s.archived === true })));
			const base = c.registry ? join(root, c.registry.baseRepo) : root;
			const worktrees = { pool: { name: "pool", path: join(base, ".claude", "worktrees", "pool-gone"), leasedBy: null, baseRepo: base } };
			for (const p of c.registry?.listed ?? []) worktrees[basename(p)] = { name: basename(p), path: join(root, p), leasedBy: "local_1", baseRepo: base };
			registryPath = join(root, "git-worktrees.json");
			writeFileSync(registryPath, JSON.stringify({ schemaVersion: 2, worktrees }));
		}
		const ctx = { uid: platform.userId(), bootMs: now - (c.bootedDaysAgo ?? 30) * DAY, alive: (pid) => (c.alive ?? []).includes(pid), skip: [], boards, ...(registryPath ? { registryPath, home: root } : {}), ...fill(c.ctx ?? {}, root) };
		if (c.uv) {
			const cacheDir = join(root, c.uv.cacheDir);
			Object.assign(ctx, { uvBin: "/fake/bin/uv", execImpl: async () => ({ stdout: `${cacheDir}\n` }), fileHolders: async () => (c.uv.holders ?? []).map((pid) => ({ pid: String(pid), command: "uv" })), cwd: root, processes: (c.processes ?? []).map((p) => ({ pid: p.pid, command: fill(p.command, root) })) });
		}
		const found = await rule.find(ctx, { ...marks, ...fill(c.marks ?? {}, root) });
		const owner = boardOwner({ boards });
		const look = { cwds: c.cwds ?? [], procs: (c.processes ?? []).map((p) => ({ ...p, command: fill(p.command, root), started: now - DAY })), ...(c.lowSpace === undefined ? {} : { lowSpace: c.lowSpace }), openPaths: (c.openFiles ?? []).map((p) => join(root, p)), owners: boards.length ? [async (i) => owner(i)] : c.sessions || c.registry ? loadOwners({ sessionsDir, headlessDir: join(root, "headless"), historyDir: join(root, "history"), registryPath, alive: isAlive, cache: openCache(join(root, "cache")) }) : [] };
		const seen = [];
		for (const f of found) {
			const v = await judge(c.rule, { ...f, now, look: { ...look, cwds: look.cwds.map((p) => join(root, p)) } });
			const path = f.path.slice(root.length + 1);
			seen.push({ path, ...(v.keep === undefined ? { verdict: "go", act: rule.act } : { verdict: "keep", reason: v.keep }) });
		}
		return { expect: seen.sort((a, b) => a.path.localeCompare(b.path)), left: [...(c.left ?? [])] };
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
}
