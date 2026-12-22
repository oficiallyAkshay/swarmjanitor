/**
 * src/owners/desktop.mjs — the reader for the Claude desktop app: its session
 * records and its worktree registry, from every app folder (`Claude` and each
 * `Claude-*`).
 *
 *   no        an unarchived record names the item (a session with no process is
 *             paused, not over), or only the app's registry names it
 *   yes       the item is exactly what an archived record names, and no
 *             unarchived one names it (an archived side chat names nothing:
 *             it is archived while it runs, in its parent's folder)
 *   not mine  nothing names it, or a record that named it has vanished
 *
 * A record that vanished is never taken for archived: the item is no one's. If
 * several vanish between two looks, the readers refuse to answer for that run.
 * The records hold whole conversations (hundreds of MB together), so each is
 * cut to its paths, ids and archived flag as it is read, kept in the cache and
 * read again only when its time or size changes. A record or registry that
 * cannot be read throws, which keeps every item.
 */

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathKeys, under } from "../probes.mjs";
import { shortScratchesOf } from "./transcripts.mjs";

const APP_DIR_RE = /^Claude(-.+)?$/;

/** `path`, and the same file in each sibling app folder when it sits in the one named `Claude`. */
export function appFolderCopies(path) {
	if (typeof path !== "string") return [];
	const parts = path.split("/");
	const at = parts.lastIndexOf("Claude");
	if (at < 1 || at >= parts.length - 1) return [path];
	const base = parts.slice(0, at).join("/");
	const rest = parts.slice(at + 1).join("/");
	try {
		const names = readdirSync(base).filter((n) => APP_DIR_RE.test(n));
		return [...new Set([path, ...names.map((n) => join(base, n, rest))])];
	} catch {
		return [path];
	}
}

/** The app's worktree registry entries from every app folder, or `{ ok:false }` with why the rule is off. */
export function readWorktreeRegistry(path) {
	// The platform names no registry when the app's data folder is not there.
	if (path === null) return { ok: false, reason: "app not installed" };
	const entries = [];
	let readable = 0;
	let missing = true;
	for (const file of appFolderCopies(path)) {
		let parsed;
		try {
			parsed = JSON.parse(readFileSync(file, "utf8"));
		} catch (e) {
			if (e.code === "ENOENT") continue;
			return { ok: false, reason: "no readable app worktree registry" };
		}
		missing = false;
		if (parsed?.schemaVersion !== 2 || !parsed.worktrees || typeof parsed.worktrees !== "object") {
			return { ok: false, reason: "unknown app worktree registry schema" };
		}
		readable += 1;
		entries.push(...Object.values(parsed.worktrees).filter((e) => e && typeof e === "object"));
	}
	if (!readable) return { ok: false, reason: "no readable app worktree registry", missing };
	return { ok: true, entries };
}

/** The path keys of every copy the registry names, or null when it cannot be read. */
export function registryListed(path) {
	const reg = readWorktreeRegistry(path);
	return reg.ok ? new Set(reg.entries.flatMap((e) => (typeof e.path === "string" ? pathKeys(e.path) : []))) : null;
}

// A fresh copy of each string, so the parsed file is not held by one.
const text = (v) => (typeof v === "string" && v ? Buffer.from(v).toString() : null);

function cutRecord(file) {
	const r = JSON.parse(readFileSync(file, "utf8"));
	return {
		paths: [r?.cwd, r?.worktreePath, r?.originCwd].map(text).filter(Boolean),
		ids: [r?.sessionId, r?.cliSessionId].map(text).filter(Boolean),
		cli: text(r?.cliSessionId),
		cwds: [r?.cwd, r?.originCwd].map(text).filter(Boolean),
		archived: r?.isArchived === true,
		// A side chat ("btw") is archived when it starts and shares its parent's folder: its flag proves nothing.
		side: r?.spawnedFrom?.sideSession === true || r?.spawnedFrom?.btw === true || r?.btwLoweredFrom !== undefined,
	};
}

/** Every record under each of `dirs`, through the cache. A record that vanished is dropped, and counted. */
function readRecords(dirs, cache) {
	const { records } = cache.data;
	const seen = new Set();
	const walk = (d, depth) => {
		const base = under(d);
		for (const ent of readdirSync(d, { withFileTypes: true })) {
			const p = base + ent.name;
			if (ent.isDirectory() && depth > 0) walk(p, depth - 1);
			else if (ent.isFile() && ent.name.endsWith(".json")) {
				const { mtimeMs, size } = statSync(p);
				const key = `${mtimeMs}:${size}`;
				if (records[p]?.key !== key) records[p] = { key, ...cutRecord(p) };
				else cache.hit?.("records");
				seen.add(p);
			}
		}
	};
	// No folder: the app holds no session here, and nothing is taken as vanished.
	for (const dir of dirs) if (existsSync(dir)) walk(dir, 4);
	let vanished = 0;
	for (const file of Object.keys(records)) {
		if (seen.has(file) || !dirs.some((d) => file.startsWith(d))) continue;
		// A whole account folder that went (a sign-out) is not a vanished record.
		if (seen.size && existsSync(dirname(file))) vanished += 1;
		delete records[file];
	}
	// Several at once look like the app's trouble, not the person's: nothing is answered for.
	if (vanished > 1) cache.vanished = true;
	if (cache.vanished) throw new Error("several session records vanished at once");
	return [...seen].map((p) => records[p]);
}

/** `path` and each folder above it. */
function* withParents(path) {
	for (let p = path; ; p = dirname(p)) {
		yield p;
		if (dirname(p) === p) return;
	}
}

export function desktopOwner({ sessionsDir, registryPath, historyDir, cache, once }) {
	const all = readRecords(appFolderCopies(sessionsDir), cache);
	const reg = readWorktreeRegistry(registryPath);
	if (!reg.ok && registryPath !== null && !reg.missing) throw new Error(reg.reason);
	const listed = registryListed(registryPath) ?? new Set();
	// true: an unarchived record names it; false: only archived ones do.
	const byId = new Map();
	const byPath = new Map();
	// Folders above a session's own: an unarchived session inside keeps them, an archived one proves nothing.
	const above = new Set();
	const note = (map, key, open) => map.set(key, open || map.get(key) === true);
	for (const r of all) {
		if (r.archived && r.side) continue;
		for (const id of r.ids) note(byId, id, !r.archived);
		for (const path of r.paths) {
			for (const key of pathKeys(path)) {
				note(byPath, key, !r.archived);
				if (!r.archived) for (const p of withParents(key)) above.add(p);
			}
		}
	}
	let short = null;
	const byShort = (n) => {
		if (!short) {
			short = new Map();
			for (const r of all) {
				if (!r.cli || (r.archived && r.side)) continue;
				const { own, all: every } = shortScratchesOf({ historyDir, cache, once }, r.cli, r.cwds);
				// Every number a session names keeps; only its own, last one can say it is over.
				if (!r.archived) for (const number of every) note(short, number, true);
				else if (own) note(short, own, false);
			}
		}
		return short.get(n);
	};
	return (item) => {
		const keys = pathKeys(item.path);
		const found = [byId.get(item.id), ...keys.map((k) => byPath.get(k)), item.shortScratch ? byShort(item.shortScratch) : undefined];
		if (found.includes(true) || keys.some((k) => above.has(k))) return ["no", "an unarchived app session names it"];
		if (found.includes(false)) return "yes";
		return keys.some((k) => listed.has(k)) ? ["no", "the app's registry names it"] : "not mine";
	};
}
