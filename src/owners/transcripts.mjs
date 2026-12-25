/**
 * src/owners/transcripts.mjs — what Claude's transcripts (`<historyDir>/<folder>/<id>.jsonl`,
 * subagents below them) say about a path. Two questions, both answered by reading
 * each file once and, after that, only what was added to it (the cache keeps the
 * offset, never anything a session said):
 *
 *   - Claude names a session's scratch folder after the working directory and the
 *     session id, or, in the short form `s/<number>`, after a number only its
 *     transcript records. `shortScratchesOf` finds the numbers a session's own
 *     lines name.
 *   - `namedIn` says whether a transcript changed since a time names a path under
 *     a given folder, so a session that used a path by its full name keeps it.
 */

import { listDirStrict } from "../walk.mjs";
import { closeSync, existsSync, fstatSync, openSync, readSync, statSync } from "node:fs";
import { join, sep } from "node:path";
import { under } from "../probes.mjs";

const CHUNK = 256 * 1024;
const SHORT_KEY = Buffer.from("scratchpadDirectory");
const SHORT_RE = /"scratchpadDirectory":"[^"]*?[/\\]s[/\\]+(\d+)[/\\]+scratchpad"/g;
// Where a name in a path ends inside JSON, a prompt or a command line.
const NAME_END = /[/"'\\\s`:;,()<>|*?{}[\]]/;

/**
 * A copy of `s` that holds no piece of the text it was cut from: a name cut out of a piece of a transcript otherwise
 * keeps that whole piece in memory for as long as the name is kept (the cache keeps it).
 */
const unshared = (s) => Buffer.from(s, "utf8").toString("utf8");

/** The folder name Claude derives from a working directory. */
export const claudeScratchName = (p) => String(p).replace(/[^a-zA-Z0-9]/g, "-");

// One buffer serves every read: a new one for each piece is memory outside the heap, which is given back late, and
// a walk that reads many transcripts would hold tens of MB of them at once.
let shared = null;

/**
 * Calls `onBytes(bytes)` with the whole lines of `file` from offset `from`, in
 * pieces, as bytes; returns the offset after the last whole line, or null when the
 * file could not be read. A line longer than a piece is handed over whole. The
 * bytes are searched as they are: only what is found is made a string. A walk can
 * read 100 MB of transcripts, and as strings that much garbage lifts the engine's
 * memory past its mark before it is collected.
 */
function readLines(file, from, onBytes) {
	let fd;
	let buf = (shared ??= Buffer.allocUnsafe(CHUNK));
	try {
		fd = openSync(file, "r");
		const size = fstatSync(fd).size;
		let at = from;
		// The bytes at the start of `buf` that belong to a line whose end is not read yet.
		let held = 0;
		while (at < size) {
			// A line longer than the buffer: a larger one for this file alone.
			if (held === buf.length) buf = Buffer.concat([buf], buf.length * 2);
			const n = readSync(fd, buf, held, Math.min(buf.length - held, size - at), at);
			if (n <= 0) break;
			at += n;
			const end = held + n;
			const cut = buf.subarray(0, end).lastIndexOf(10);
			if (cut < 0) {
				held = end;
				continue;
			}
			onBytes(buf.subarray(0, cut + 1));
			buf.copyWithin(0, cut + 1, end);
			held = end - cut - 1;
		}
		return at - held;
	} catch {
		return null;
	} finally {
		if (fd !== undefined) closeSync(fd);
	}
}

// The history folders as last read, by history folder: a tree of `{ ms, ino, subs, kids, files }`, each folder under
// its parent by name alone. A folder whose change print (`ms`, `ino`) still holds has the same entries, so it is not
// read again: a Mac with thousands of session folders lists only the few that changed since the last walk. The tree
// stays for as long as the engine runs, so it holds each name once and no whole path: held by path, with a print as
// text, 20,000 folders cost the engine 16 MB between walks, and so a third of this.
const trees = new Map();
const NONE = Object.freeze([]);
// How many levels of folders below a history folder are listed.
const DEPTH = 3;

/**
 * The folder `path` as it is now: `known` when its print still holds, else read again, keeping the folders below that
 * are still there. Null when it is no folder or cannot be read. `depth` is how many levels below it are listed.
 */
function readFolder(path, known, depth) {
	const st = statSync(path, { throwIfNoEntry: false });
	if (!st?.isDirectory()) return null;
	if (known?.ms === st.mtimeMs && known.ino === st.ino) return known;
	let ents;
	try {
		ents = listDirStrict(path);
	} catch {
		return null;
	}
	const subs = [];
	const files = [];
	for (const e of ents) {
		if (e.isDirectory()) depth > 0 && subs.push(e.name);
		else if (e.isFile() && e.name.endsWith(".jsonl")) files.push(e.name);
	}
	const was = new Map(known?.subs.map((name, k) => [name, known.kids[k]]));
	const kids = subs.map((name) => was.get(name) ?? null);
	// Each list is cut to its length: a list that grew by pushes holds room for 16 more names.
	return { ms: st.mtimeMs, ino: st.ino, subs: subs.length ? subs.slice() : NONE, kids: kids.length ? kids : NONE, files: files.length ? files.slice() : NONE };
}

// How often the folders are written to the list beside the cache, and the list's format.
const KEEP_EVERY_MS = 60 * 60_000;
const KEPT_FORMAT = 1;

// When the folders under a history folder were last written to (or read from) the list kept for them, by history folder.
const keptAt = new Map();

/**
 * The folders under `dir` from the list a past engine kept (`store`, the cache's `transcripts` list), once for each
 * history folder: a new engine so reads only the folders that changed since, not all of them. On a Mac with 20,000
 * session folders a first listing took 3 seconds of every engine's first walk. Each kept folder is still asked for its
 * change print before it is used, as one read in this process is.
 */
function loadKept(dir, store) {
	if (keptAt.has(dir)) return;
	keptAt.set(dir, null);
	const [head, ...rows] = store.read() ?? [];
	if (head?.format !== KEPT_FORMAT || head.dir !== dir || !Number.isFinite(head.at)) return;
	const nodes = new Map();
	for (const row of rows) {
		if (!Array.isArray(row) || typeof row[0] !== "string" || typeof row[1] !== "string" || !Array.isArray(row[2]) || !Array.isArray(row[3])) return;
		const cut = row[1].lastIndexOf(":");
		// A folder at the lowest level listed has no folders below it in the tree.
		const subs = row[0].split("/").length < DEPTH || !row[0] ? row[2] : NONE;
		nodes.set(row[0], { ms: Number(row[1].slice(0, cut)), ino: Number(row[1].slice(cut + 1)), subs: subs.length ? subs : NONE, kids: subs.length ? subs.map(() => null) : NONE, files: row[3].length ? row[3] : NONE });
	}
	for (const [rel, node] of nodes) for (let k = 0; k < node.subs.length; k++) node.kids[k] = nodes.get(rel ? `${rel}/${node.subs[k]}` : node.subs[k]) ?? null;
	if (nodes.has("") && !trees.has(dir)) trees.set(dir, nodes.get(""));
	keptAt.set(dir, head.at);
}

/** Writes the folders under `dir` to the list: the first listing of a history folder with no list, then at most once in KEEP_EVERY_MS, when one changed. */
function keep(dir, store, changed, now) {
	const at = keptAt.get(dir);
	if (at !== null && !(changed && now - at >= KEEP_EVERY_MS)) return;
	keptAt.set(dir, now);
	store.write((function* () {
		yield { format: KEPT_FORMAT, dir, at: now };
		const rows = function* (rel, node) {
			yield [rel, `${node.ms}:${node.ino}`, node.subs, node.files];
			for (let k = 0; k < node.subs.length; k++) if (node.kids[k]) yield* rows(rel ? `${rel}/${node.subs[k]}` : node.subs[k], node.kids[k]);
		};
		if (trees.has(dir)) yield* rows("", trees.get(dir));
	})());
}

/**
 * Every transcript under `dir`, held small: a Mac that ran swarms has tens of thousands of them. `names[i]` is the
 * file's name and `bases[dirOf[i]]` its folder; `stat(i)` gives its `{ mtimeMs, size }` (null when it is gone), read
 * once, at the first ask. `store` keeps the folders for the next engine (loadKept).
 */
function transcriptFiles(dir, store = null, now = Date.now()) {
	if (store) loadKept(dir, store);
	// Each folder that holds transcripts, as `under` spells it: a file's path is it and the file's name.
	const bases = [];
	const names = [];
	const dirOf = [];
	let changed = false;
	// `base` is `d` as `under` spells it. Only the history folder is spelled by `under`: a folder below it is its
	// parent's `base` and its own name, so 20,000 folders cost no path.join in a walk.
	const walk = (d, base, known, depth) => {
		const node = readFolder(d, known, depth);
		if (node !== known) changed = true;
		if (!node) return null;
		for (let k = 0; k < node.subs.length; k++) {
			const sub = base + node.subs[k];
			node.kids[k] = walk(sub, sub + sep, node.kids[k], depth - 1);
		}
		if (node.files.length) {
			const at = bases.push(base) - 1;
			for (const name of node.files) {
				names.push(name);
				dirOf.push(at);
			}
		}
		return node;
	};
	const tree = walk(dir, under(dir), trees.get(dir), DEPTH);
	// A history folder that is gone is let go.
	if (tree) trees.set(dir, tree);
	else trees.delete(dir);
	if (store) keep(dir, store, changed, now);
	const stats = new Map();
	const file = (i) => bases[dirOf[i]] + names[i];
	const stat = (i) => {
		let st = stats.get(i);
		if (st === undefined) {
			const { mtimeMs, size } = statSync(file(i), { throwIfNoEntry: false }) ?? {};
			stats.set(i, (st = mtimeMs === undefined ? null : { mtimeMs, size }));
		}
		return st;
	};
	return { names, file, stat };
}

/**
 * One listing of the history folder per look (`once`, the object loadOwners makes for each look), so the engine, which
 * holds one cache for as long as it runs, lists the transcripts again at each walk: a transcript made or changed since
 * the last walk is read, and the list is let go with the look. Without `once`, per cache.
 */
const listings = new WeakMap();
const listing = ({ historyDir, cache, once = cache }) => {
	let l = listings.get(once);
	if (!l) listings.set(once, (l = transcriptFiles(historyDir, cache.list?.("transcripts"))));
	return l;
};

/** The listing's file numbers by name, built once per listing: a walk asks it for each of about 1,500 sessions. */
const byNames = new WeakMap();
const byName = (l) => {
	let m = byNames.get(l);
	if (!m) {
		byNames.set(l, (m = new Map()));
		l.names.forEach((name, i) => {
			const at = m.get(name);
			if (at) at.push(i);
			else m.set(name, [i]);
		});
	}
	return m;
};

/** The transcripts of session `id`: in the folders of its working directories, or anywhere with its name. */
function transcriptsOf(ctx, id, cwds) {
	const { historyDir } = ctx;
	const direct = cwds.filter(Boolean).map((c) => join(historyDir, claudeScratchName(c), `${id}.jsonl`)).filter((f) => existsSync(f));
	if (direct.length) return [...new Set(direct)];
	const l = listing(ctx);
	return (byName(l).get(`${id}.jsonl`) ?? []).map(l.file);
}

/**
 * The short scratch numbers session `id` names, as `{ own, all }`: `own` is the
 * last number on a line that carries the session's own id (null when none), `all`
 * every number any line of its transcripts names, including the earlier sessions'
 * a continued transcript copies. Only what a file gained since the last look is read.
 */
export function shortScratchesOf(ctx, id, cwds) {
	const { cache } = ctx;
	const own = new Set();
	const all = new Set();
	let lastOwn = null;
	for (const file of transcriptsOf(ctx, id, [].concat(cwds))) {
		let size;
		try {
			size = statSync(file).size;
		} catch {
			continue;
		}
		let hit = cache.data.short[file];
		if (!hit || hit.at > size) hit = { at: 0, all: [], own: null };
		if (hit.at === size) cache.hit?.("transcripts");
		if (hit.at < size) {
			const found = new Set(hit.all);
			let last = hit.own;
			const marker = `"sessionId":"${id}"`;
			const at = readLines(file, hit.at, (bytes) => {
				let i = bytes.indexOf(SHORT_KEY);
				while (i >= 0) {
					const start = bytes.lastIndexOf(10, i) + 1;
					let end = bytes.indexOf(10, i);
					if (end < 0) end = bytes.length;
					const line = bytes.toString("utf8", start, end);
					for (const m of line.matchAll(SHORT_RE)) {
						const n = unshared(m[1]);
						found.add(n);
						if (line.includes(marker)) last = n;
					}
					i = bytes.indexOf(SHORT_KEY, end);
				}
			});
			// A file that could not be read says nothing, and is looked at again.
			hit = at === null ? { at: 0, all: [...found], own: last } : { at, all: [...found], own: last };
			if (at !== null) cache.data.short[file] = hit;
		}
		for (const n of hit.all) all.add(n);
		if (hit.own) lastOwn = hit.own;
	}
	return { own: lastOwn, all: [...all] };
}

/** `root` without the `/private` macOS puts before `/var` and `/tmp`; the shorter form is inside the longer. */
const shortRoot = (root) => root.replace(/^\/private(?=\/(?:var|tmp)\/)/, "").replace(/\/+$/, "");

// The bytes NAME_END matches but the slash: a name and the names below it end at the first of them.
const NAME_STOP = new Uint8Array(128).map((_, c) => (c !== 47 && NAME_END.test(String.fromCharCode(c)) ? 1 : 0));

/** The names (`depth` levels) that the bytes name directly under `root`. */
function namesIn(bytes, root, depth, into) {
	const prefix = Buffer.from(`${root}/`);
	for (let i = bytes.indexOf(prefix); i >= 0; i = bytes.indexOf(prefix, i + prefix.length)) {
		// Only the bytes up to the first that ends every name are made a string; the names are cut from it as before.
		let stop = i + prefix.length;
		while (stop < bytes.length && !(bytes[stop] < 128 && NAME_STOP[bytes[stop]])) stop++;
		const text = bytes.toString("utf8", i + prefix.length, stop);
		let at = 0;
		const parts = [];
		for (let d = 0; d < depth; d++) {
			let end = at;
			while (end < text.length && !NAME_END.test(text[end])) end++;
			if (end === at) break;
			parts.push(text.slice(at, end));
			if (text[end] !== "/") break;
			at = end + 1;
		}
		if (parts.length) into.add(unshared(parts.join("/")));
	}
}

/**
 * `namedIn(path, since)`: true when a transcript changed at or after `since`
 * (ms) names `path` by its full name, or a path inside it. `roots` are the
 * `{ dir, depth }` folders whose children are asked about, all listed up front
 * so each file is read once; `skip` says which files to leave out.
 */
export function mentionIndex(ctx, roots, skip = () => false) {
	const { cache } = ctx;
	const key = roots.map((r) => `${shortRoot(r.dir)}:${r.depth}`).join("|");
	const { file, stat, names: listed } = listing(ctx);
	const byFile = new Map();
	// The names transcript `i` holds, of size `size`: a Set, or null when it cannot be read.
	const names = (i, size) => {
		if (byFile.has(i)) return byFile.get(i);
		const f = file(i);
		let hit = cache.data.mentions[f];
		if (!hit || hit.key !== key || hit.at > size) hit = { key, at: 0, names: [] };
		if (hit.at === size) cache.hit?.("mentions");
		if (hit.at < size) {
			const found = new Set(hit.names);
			const at = readLines(f, hit.at, (bytes) => {
				for (const r of roots) namesIn(bytes, shortRoot(r.dir), r.depth, found);
			});
			// Unreadable: unknown, so every name counts as taken.
			hit = at === null ? null : { key, at, names: [...found] };
			if (hit) cache.data.mentions[f] = hit;
		}
		const set = hit && new Set(hit.names);
		byFile.set(i, set);
		return set;
	};
	return (path, since) => {
		for (const r of roots) {
			const root = shortRoot(r.dir);
			const p = shortRoot(path);
			if (!p.startsWith(`${root}/`)) continue;
			const parts = p.slice(root.length + 1).split("/").slice(0, r.depth);
			const want = parts.map((s) => s.split(NAME_END)[0]).join("/");
			for (let i = 0; i < listed.length; i++) {
				const st = stat(i);
				// Gone since the listing: it names nothing.
				if (st === null || st.mtimeMs < since || skip(file(i))) continue;
				const hit = names(i, st.size);
				if (hit === null || hit.has(want)) return true;
			}
			return false;
		}
		// Not under a listed folder: nothing was read for it, so it cannot be told.
		return true;
	};
}
