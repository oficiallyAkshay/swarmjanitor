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

import { closeSync, existsSync, fstatSync, openSync, readSync, readdirSync, statSync } from "node:fs";
import { basename, join } from "node:path";

const CHUNK = 2 * 1024 * 1024;
const SHORT_RE = /"scratchpadDirectory":"[^"]*?[/\\]s[/\\]+(\d+)[/\\]+scratchpad"/g;
// Where a name in a path ends inside JSON, a prompt or a command line.
const NAME_END = /[/"'\\\s`:;,()<>|*?{}[\]]/;

/** The folder name Claude derives from a working directory. */
export const claudeScratchName = (p) => String(p).replace(/[^a-zA-Z0-9]/g, "-");

/**
 * Calls `onText(text)` with the whole lines of `file` from offset `from`, in
 * pieces; returns the offset after the last whole line, or null when the file
 * could not be read. A line longer than a piece is handed over whole.
 */
function readLines(file, from, onText) {
	let fd;
	try {
		fd = openSync(file, "r");
		const size = fstatSync(fd).size;
		let at = from;
		let carry = Buffer.alloc(0);
		while (at < size) {
			const buf = Buffer.alloc(Math.min(CHUNK, size - at));
			const n = readSync(fd, buf, 0, buf.length, at);
			if (n <= 0) break;
			at += n;
			const all = carry.length ? Buffer.concat([carry, buf.subarray(0, n)]) : buf.subarray(0, n);
			const cut = all.lastIndexOf(10);
			if (cut < 0) {
				carry = all;
				continue;
			}
			onText(all.toString("utf8", 0, cut + 1));
			carry = Buffer.from(all.subarray(cut + 1));
		}
		return at - carry.length;
	} catch {
		return null;
	} finally {
		if (fd !== undefined) closeSync(fd);
	}
}

/** Every transcript under `dir`, as `{ file, mtimeMs, size }`. */
function transcriptFiles(dir, depth = 3) {
	const out = [];
	let ents;
	try {
		ents = readdirSync(dir, { withFileTypes: true });
	} catch {
		return out;
	}
	for (const e of ents) {
		const p = join(dir, e.name);
		if (e.isDirectory() && depth > 0) out.push(...transcriptFiles(p, depth - 1));
		else if (e.isFile() && e.name.endsWith(".jsonl")) {
			// gone since the listing: nothing to list
			const st = statSync(p, { throwIfNoEntry: false });
			if (st) out.push({ file: p, mtimeMs: st.mtimeMs, size: st.size });
		}
	}
	return out;
}

/** One listing of the history folder per cache, per run. */
const listings = new WeakMap();
const listing = (historyDir, cache) => {
	let l = listings.get(cache);
	if (!l) listings.set(cache, (l = transcriptFiles(historyDir)));
	return l;
};

/** The transcripts of session `id`: in the folders of its working directories, or anywhere with its name. */
function transcriptsOf({ historyDir, cache }, id, cwds) {
	const direct = cwds.filter(Boolean).map((c) => join(historyDir, claudeScratchName(c), `${id}.jsonl`)).filter((f) => existsSync(f));
	if (direct.length) return [...new Set(direct)];
	return listing(historyDir, cache)
		.filter((t) => basename(t.file) === `${id}.jsonl`)
		.map((t) => t.file);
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
			const at = readLines(file, hit.at, (text) => {
				let i = text.indexOf("scratchpadDirectory");
				while (i >= 0) {
					const start = text.lastIndexOf("\n", i) + 1;
					const end = text.indexOf("\n", i);
					const line = text.slice(start, end < 0 ? text.length : end);
					for (const m of line.matchAll(SHORT_RE)) {
						found.add(m[1]);
						if (line.includes(marker)) last = m[1];
					}
					i = text.indexOf("scratchpadDirectory", end < 0 ? text.length : end);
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

/** The names (`depth` levels) that the text names directly under `root`. */
function namesIn(text, root, depth, into) {
	const prefix = `${root}/`;
	for (let i = text.indexOf(prefix); i >= 0; i = text.indexOf(prefix, i + prefix.length)) {
		let at = i + prefix.length;
		const parts = [];
		for (let d = 0; d < depth; d++) {
			let end = at;
			while (end < text.length && !NAME_END.test(text[end])) end++;
			if (end === at) break;
			parts.push(text.slice(at, end));
			if (text[end] !== "/") break;
			at = end + 1;
		}
		if (parts.length) into.add(parts.join("/"));
	}
}

/**
 * `namedIn(path, since)`: true when a transcript changed at or after `since`
 * (ms) names `path` by its full name, or a path inside it. `roots` are the
 * `{ dir, depth }` folders whose children are asked about, all listed up front
 * so each file is read once; `skip` says which files to leave out.
 */
export function mentionIndex({ historyDir, cache }, roots, skip = () => false) {
	const key = roots.map((r) => `${shortRoot(r.dir)}:${r.depth}`).join("|");
	const byFile = new Map();
	const names = (t) => {
		if (byFile.has(t.file)) return byFile.get(t.file);
		let hit = cache.data.mentions[t.file];
		if (!hit || hit.key !== key || hit.at > t.size) hit = { key, at: 0, names: [] };
		if (hit.at === t.size) cache.hit?.("mentions");
		if (hit.at < t.size) {
			const found = new Set(hit.names);
			const at = readLines(t.file, hit.at, (text) => {
				for (const r of roots) namesIn(text, shortRoot(r.dir), r.depth, found);
			});
			// Unreadable: unknown, so every name counts as taken.
			hit = at === null ? null : { key, at, names: [...found] };
			if (hit) cache.data.mentions[t.file] = hit;
		}
		const set = hit && new Set(hit.names);
		byFile.set(t.file, set);
		return set;
	};
	return (path, since) => {
		for (const r of roots) {
			const root = shortRoot(r.dir);
			const p = shortRoot(path);
			if (!p.startsWith(`${root}/`)) continue;
			const parts = p.slice(root.length + 1).split("/").slice(0, r.depth);
			const want = parts.map((s) => s.split(NAME_END)[0]).join("/");
			for (const t of listing(historyDir, cache)) {
				if (t.mtimeMs < since || skip(t.file)) continue;
				const hit = names(t);
				if (hit === null || hit.has(want)) return true;
			}
			return false;
		}
		// Not under a listed folder: nothing was read for it, so it cannot be told.
		return true;
	};
}
