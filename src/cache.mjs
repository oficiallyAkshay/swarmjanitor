/**
 * src/cache.mjs — what one run may reuse from the last: `cache.json` in the
 * settings folder (~/.swarmjanitor). It holds only paths, ids, flags and keep reasons, never
 * anything a session said, only offsets into transcripts and names found there. A missing or broken file is an empty cache, and a
 * failed write costs only the time to look again. The engine also keeps here when the last walk (`walkedAt`) and the
 * last canary plant (`canaryAt`) and the last Spotlight check (`spotlightAt`) began, so a restart does not run them again early, and the backstop roots a walk
 * reads (`roots`), so a restart does not wait to find them again, and the code the canary last tested (`testedOn`). A verdict is a kept verdict, or the number of a look
 * keep in `keeps` (src/slow.mjs), so tens of thousands of them stay small. A list too large to write at every save
 * (the transcript folders, src/owners/transcripts.mjs) is a file of its own beside it (`listFile`).
 * The verdicts are held by parent folder (verdictTree): the tens of thousands in one temp folder share its path once, in
 * memory and in the file. The file is one line of everything else, then one line per CHUNK verdicts, each read alone: a
 * cache of 90,000 verdicts is never one string in memory, written or read.
 */

import { closeSync, existsSync, mkdirSync, openSync, readFileSync, readSync, renameSync, writeSync } from "node:fs";
import { dirname, join } from "node:path";
import { StringDecoder } from "node:string_decoder";

const FORMAT = 4;
// The format before the verdicts were held by folder: read once, then written as FORMAT.
const FLAT = 3;
const TREE = Symbol("verdict tree");

// A path as its parent folder and name; a path with no "/" has the parent NO_DIR.
const NO_DIR = "\0";
// The last path split is held: a walk reads, moves and deletes the verdict of one path, then goes to the next.
let lastPath;
let lastSplit;
const split = (p) => {
	if (p === lastPath) return lastSplit;
	const i = p.lastIndexOf("/");
	lastPath = p;
	return (lastSplit = i < 0 ? [NO_DIR, p] : [p.slice(0, i), p.slice(i + 1)]);
};
const joined = (dir, name) => (dir === NO_DIR ? name : `${dir}/${name}`);
// Folders hold any name, "__proto__" too: every level is an object with no prototype.
const bare = (o = {}) => Object.assign(Object.create(null), o);

/**
 * The verdicts of `tree` (`{ [parent folder]: { [name]: verdict } }`) as an object keyed by whole path: reading, writing,
 * deleting and listing a path work as on a plain object, while each folder's path is held once. `treeOf` gives the tree.
 */
export function verdictTree(tree = bare()) {
	const get = (k) => {
		if (typeof k !== "string") return undefined;
		const [dir, name] = split(k);
		const names = tree[dir];
		return names && Object.hasOwn(names, name) ? names[name] : undefined;
	};
	// The target is a plain empty object, so the tree reads as one (assert, inspect); every key goes to the tree.
	return new Proxy({}, {
		get: (_, k) => (k === TREE ? tree : get(k)),
		has: (_, k) => get(k) !== undefined,
		set(_, k, v) {
			const [dir, name] = split(k);
			(tree[dir] ??= bare())[name] = v;
			return true;
		},
		deleteProperty(_, k) {
			const [dir, name] = split(k);
			// A folder left with no name stays until the next whole walk, which builds the tree again.
			if (tree[dir]) delete tree[dir][name];
			return true;
		},
		ownKeys() {
			const out = [];
			for (const dir in tree) for (const name in tree[dir]) out.push(joined(dir, name));
			return out;
		},
		getOwnPropertyDescriptor(_, k) {
			const value = get(k);
			return value === undefined ? undefined : { value, writable: true, enumerable: true, configurable: true };
		},
	});
}

/** The tree of a verdictTree, or null for a plain object of verdicts. */
const treeOf = (verdicts) => verdicts?.[TREE] ?? null;

/**
 * Every verdict of `verdicts` (a verdictTree or a plain object) as `[names, name]`, one at a time, so no whole path is
 * made: `names[name]` is the verdict, and setting it changes the verdict.
 */
export function* eachVerdict(verdicts) {
	const tree = treeOf(verdicts);
	if (!tree) {
		for (const p in verdicts) yield [verdicts, p];
		return;
	}
	for (const dir in tree) {
		const names = tree[dir];
		for (const name in names) yield [names, name, dir];
	}
}
/** Every verdict of `from` set in `into` (each a verdictTree or a plain object). */
export function putVerdicts(into, from) {
	for (const [names, name, dir] of eachVerdict(from)) into[dir === undefined ? name : joined(dir, name)] = names[name];
}

// Sessions that are gone are remembered up to this many, newest last.
const REMEMBERED = 5000;

// Verdicts written in one piece of the file: a cache of 90,000 verdicts is never one string in memory.
const CHUNK = 1000;

// The file is read this many bytes at a time, and its verdicts parsed about this many characters at a time.
const PIECE = 64 * 1024;
const VERDICTS = '"verdicts":{';

const empty = () => ({ format: FORMAT, records: {}, seen: {}, short: {}, mentions: {}, verdicts: verdictTree() });
const newest = (o) => Object.fromEntries(Object.entries(o).slice(-REMEMBERED));

/**
 * The cache file as `JSON.parse` gives it, read a piece at a time: the verdicts, nearly all of the file and written
 * last, are parsed a few hundred at a time, so the file is never one string in memory. Read in one piece, a 12 MB
 * cache left the engine about 60 MB of resident memory it never gave back. A file with no verdicts part is parsed whole.
 * With `into(piece)`, each parsed piece of verdicts goes to it and the result's `verdicts` is empty: the caller then
 * never holds the whole flat object beside what it builds from it (readCache's migration of the older format).
 */
export function readCacheFile(file, piece = PIECE, into = null) {
	const fd = openSync(file, "r");
	try {
		const buf = Buffer.allocUnsafe(piece);
		const decoder = new StringDecoder("utf8");
		// The text before the verdicts until they begin; then the whole entries not parsed yet; then what follows them.
		let head = "";
		let part = "";
		let tail = "";
		let data = null;
		let ended = false;
		let depth = 0;
		let inString = false;
		let escaped = false;
		const verdicts = {};
		const parsePart = () => {
			if (part) (into ?? ((o) => Object.assign(verdicts, o)))(JSON.parse(`{${part}}`));
			part = "";
		};
		for (let n; (n = readSync(fd, buf, 0, piece, null)) > 0; ) {
			const text = decoder.write(buf.subarray(0, n));
			let from = 0;
			for (let i = 0; i < text.length; i++) {
				const c = text.charCodeAt(i);
				if (inString) {
					if (escaped) escaped = false;
					else if (c === 92) escaped = true;
					else if (c === 34) inString = false;
				} else if (c === 34) inString = true;
				else if (c === 123 || c === 91) {
					depth++;
					// The verdicts begin: a key of the file's own object, never the same text inside a record.
					if (data === null && depth === 2 && c === 123) {
						const sofar = head + text.slice(from, i + 1);
						if (!sofar.endsWith(VERDICTS) || !/[{,]\s*$/.test(sofar.slice(0, -VERDICTS.length))) continue;
						data = JSON.parse(`${sofar}}}`);
						head = "";
						from = i + 1;
					}
				} else if (c === 125 || c === 93) {
					depth--;
					if (data !== null && !ended && depth === 1) {
						part += text.slice(from, i);
						parsePart();
						ended = true;
						from = i + 1;
					}
				} else if (c === 44 && depth === 2 && data !== null && !ended && part.length + i - from >= piece) {
					part += text.slice(from, i);
					parsePart();
					from = i + 1;
				}
			}
			if (data === null) head += text.slice(from);
			else if (!ended) part += text.slice(from);
			else tail += text.slice(from);
		}
		if (data === null) return JSON.parse(head);
		if (!ended) throw new SyntaxError("the cache file ends inside its verdicts");
		// What follows the verdicts is parsed too: a key written after them is kept, and a cut file is refused.
		return { ...data, ...JSON.parse(`{"verdicts":0${tail}`), verdicts };
	} finally {
		closeSync(fd);
	}
}

// How every file of this format begins: save() writes `format` first.
const OPENING = `{"format":${FORMAT},`;

/**
 * The cache in `file`, read a piece at a time so the file is never one string or one buffer in memory: its first line,
 * then each verdict line merged into one tree. A FLAT file (one JSON object) is read by readCacheFile and held by folder.
 * Throws on a broken or cut file.
 */
export function readCache(file, piece = PIECE) {
	const fd = openSync(file, "r");
	let head;
	const tree = bare();
	try {
		const buf = Buffer.allocUnsafe(piece);
		const decoder = new StringDecoder("utf8");
		let line = "";
		const take = (text) => {
			if (head === undefined) {
				head = JSON.parse(text);
				return head?.format === FORMAT;
			}
			const part = JSON.parse(text);
			for (const dir in part) Object.assign((tree[dir] ??= bare()), part[dir]);
			return true;
		};
		let going = true;
		for (let n; going && (n = readSync(fd, buf, 0, piece, null)) > 0; ) {
			const text = decoder.write(buf.subarray(0, n));
			let from = 0;
			for (let at = text.indexOf("\n"); going && at >= 0; at = text.indexOf("\n", from)) {
				going = take(line + text.slice(from, at));
				line = "";
				from = at + 1;
			}
			if (going) line += text.slice(from);
			// A file of another format is one JSON object: it is not read as one line.
			if (head === undefined && line.length >= OPENING.length && !line.startsWith(OPENING)) break;
		}
		if (going && head === undefined && !line.startsWith(OPENING)) head = { format: FLAT };
		else if (going && (line || head === undefined)) take(line);
	} finally {
		closeSync(fd);
	}
	if (head?.format === FLAT) {
		// Each piece is moved into the tree as it is parsed: 90,000 verdicts are never held flat and by folder at once.
		const verdicts = verdictTree();
		const flat = readCacheFile(file, piece, (o) => {
			for (const p in o) verdicts[p] = o[p];
		});
		if (flat?.format !== FLAT) return null;
		// A file with no verdicts part of its own shape was parsed whole.
		for (const p in flat.verdicts ?? {}) verdicts[p] = flat.verdicts[p];
		return { ...flat, format: FORMAT, verdicts };
	}
	if (head?.format !== FORMAT) return null;
	return { ...head, verdicts: verdictTree(tree) };
}

// Lines written to a list file in one piece.
const LIST_PIECE = 500;

/**
 * A list kept in a file of its own beside the cache, for what is too large to write at every save: one JSON value a
 * line. `read()` gives the values, or null when the file is missing or broken; `write(values)` replaces the file, a few
 * hundred lines at a time, so a list of 20,000 values is never one string in memory. A failed write costs only the
 * time to make the list again.
 */
function listFile(file) {
	return {
		read() {
			try {
				const bytes = readFileSync(file);
				const out = [];
				for (let from = 0; from < bytes.length; ) {
					let end = bytes.indexOf(10, from);
					if (end < 0) end = bytes.length;
					if (end > from) out.push(JSON.parse(bytes.toString("utf8", from, end)));
					from = end + 1;
				}
				return out;
			} catch {
				return null;
			}
		},
		write(values) {
			const tmp = `${file}.tmp-${process.pid}`;
			try {
				mkdirSync(dirname(file), { recursive: true });
				const fd = openSync(tmp, "w", 0o600);
				try {
					let piece = [];
					for (const v of values) {
						piece.push(JSON.stringify(v));
						if (piece.length === LIST_PIECE) {
							writeSync(fd, `${piece.join("\n")}\n`);
							piece = [];
						}
					}
					if (piece.length) writeSync(fd, `${piece.join("\n")}\n`);
				} finally {
					closeSync(fd);
				}
				renameSync(tmp, file);
			} catch {
				// the list is made again
			}
		},
	};
}

export function openCache(dir) {
	const file = join(dir, "cache.json");
	let data = empty();
	try {
		const read = readCache(file);
		if (read) data = { ...data, ...read };
	} catch {
		// no cache yet, or not one of ours
	}
	const hits = {};
	return {
		data,
		// Reuses counted by part (verdicts, records, transcripts, mentions), for the run's history line.
		hits,
		hit(part) {
			hits[part] = (hits[part] ?? 0) + 1;
		},
		// A list beside the cache, in a file of its own (`<name>.list`).
		list: (name) => listFile(join(dir, `${name}.list`)),
		save() {
			data.seen = newest(data.seen);
			// Offsets of files that are gone are not kept.
			for (const k of ["short", "mentions"]) data[k] = Object.fromEntries(Object.entries(data[k]).filter(([f]) => existsSync(f)));
			// A kept verdict holds until its item changes (its print, checked on use). One of an item that is gone goes at the
			// next whole walk, which keeps only the verdicts of the candidates it saw: no path is looked up here.
			const tmp = `${file}.tmp-${process.pid}`;
			try {
				mkdirSync(dir, { recursive: true });
				const fd = openSync(tmp, "w", 0o600);
				try {
					// A walk that runs holds the verdicts it has seen apart (`walking`, src/slow.mjs): both are written.
					const { verdicts, walking = {}, ...rest } = data;
					writeSync(fd, JSON.stringify(rest));
					// One line per CHUNK verdicts: `{ [parent folder]: { [name]: verdict } }`.
					let part = bare();
					let n = 0;
					const flush = () => {
						if (n) writeSync(fd, `\n${JSON.stringify(part)}`);
						part = bare();
						n = 0;
					};
					for (const all of [verdicts, walking])
						for (const [names, key, parent] of eachVerdict(all)) {
							const [dir, name] = parent === undefined ? split(key) : [parent, key];
							(part[dir] ??= bare())[name] = names[key];
							if (++n === CHUNK) flush();
						}
					flush();
				} finally {
					closeSync(fd);
				}
				renameSync(tmp, file);
			} catch {
				// the next run looks again
			}
		},
	};
}
