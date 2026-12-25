/**
 * src/owners/headless.mjs — the reader for Claude's per-process session files,
 * `~/.claude/sessions/<pid>.json`.
 *
 *   no        a running process's session names the item
 *   yes       the item is the session's own scratch folder (named by its id) or
 *             exactly its working directory, the session is headless (started by
 *             a program), its process is gone, and no other transcript names the
 *             item (a helper that ran inside a folder does not end its parent's)
 *   not mine  anything else: a session a person started can be resumed, and the
 *             desktop app's own records say when its sessions are over
 *
 * A file that cannot be read throws, which keeps every item.
 */

import { existsSync, lstatSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { pathKeys } from "../probes.mjs";
import { within } from "../platform/index.mjs";
import { listDirStrict } from "../walk.mjs";
import { mentionIndex, shortScratchesOf } from "./transcripts.mjs";

const isHeadless = (entrypoint) => typeof entrypoint === "string" && entrypoint.startsWith("sdk");

export function headlessOwner({ headlessDir, historyDir, cache, once, alive }) {
	const running = [];
	const over = new Map();
	const files = existsSync(headlessDir) ? listDirStrict(headlessDir).map((e) => e.name).filter((n) => n.endsWith(".json")) : [];
	const present = new Set();
	for (const name of files) {
		let r;
		try {
			r = JSON.parse(readFileSync(join(headlessDir, name), "utf8"));
		} catch (e) {
			// removed since the listing: its session ended
			if (e.code === "ENOENT") continue;
			throw e;
		}
		if (!Number.isInteger(r?.pid) || typeof r.sessionId !== "string") continue;
		const s = { id: r.sessionId, cwd: typeof r.cwd === "string" ? r.cwd : null };
		present.add(s.id);
		if (isHeadless(r.entrypoint)) cache.data.seen[s.id] = { cwd: s.cwd };
		if (alive(r.pid)) running.push(s);
		else if (isHeadless(r.entrypoint)) over.set(s.id, s);
	}
	for (const [id, { cwd }] of Object.entries(cache.data.seen)) if (!present.has(id)) over.set(id, { id, cwd });

	// Running sessions keep what their id, their folder (or one inside it) or any scratch number they name belongs to.
	const paths = running.flatMap((s) => (s.cwd ? pathKeys(s.cwd) : []));
	const ids = new Set(running.map((s) => s.id));
	let short = null;
	const runningNames = (item, keys) => {
		if (ids.has(item.id) || paths.some((p) => keys.some((k) => within(p, k)))) return true;
		if (!item.shortScratch) return false;
		short ??= new Set(running.flatMap((s) => (s.cwd ? shortScratchesOf({ historyDir, cache, once }, s.id, s.cwd).all : [])));
		return short.has(item.shortScratch);
	};

	// What an over session proves: its own folder, or exactly its working directory.
	const overIds = new Set(over.keys());
	const overCwds = new Set([...over.values()].flatMap((s) => (s.cwd ? pathKeys(s.cwd) : [])));
	// The folders to read are named as the disk spells them: a path key may be lower-cased.
	const overRaw = [...over.values()].flatMap((s) => (s.cwd ? [s.cwd] : []));
	let named = null;
	// Any transcript but the over sessions' own that changed after the item was made names it.
	// Whether a transcript is an over session's own, worked out once for each file: thousands of items ask about the same files.
	const own = new Map();
	const isOwn = (file) => {
		let v = own.get(file);
		if (v === undefined) own.set(file, (v = overIds.has(basename(file, ".jsonl")) || [...overIds].some((id) => file.includes(`/${id}/`))));
		return v;
	};
	const namedByOther = (item) => {
		named ??= mentionIndex({ historyDir, cache, once }, [...new Set(overRaw.filter((p) => existsSync(p)).map(dirname))].map((dir) => ({ dir, depth: 1 })), isOwn);
		try {
			return named(item.path, lstatSync(item.path).birthtimeMs);
		} catch {
			return true;
		}
	};
	return (item) => {
		const keys = pathKeys(item.path);
		if (runningNames(item, keys)) return ["no", "its session's process is running"];
		if (overIds.has(item.id)) return "yes";
		return keys.some((k) => overCwds.has(k)) && !namedByOther(item) ? "yes" : "not mine";
	};
}
