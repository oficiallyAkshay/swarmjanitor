import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { readdirSync } from "node:fs";
import { listDir, listDirStrict, walkDirs } from "../src/walk.mjs";

test("listDir lists names, entries, and gives [] for a missing folder", () => {
	const d = mkdtempSync(join(tmpdir(), "walk-"));
	mkdirSync(join(d, "sub"));
	writeFileSync(join(d, "f.txt"), "x");
	assert.deepEqual(listDir(d).sort(), ["f.txt", "sub"]);
	assert.deepEqual(listDir(d, { types: true }).filter((e) => e.isDirectory()).map((e) => e.name), ["sub"]);
	assert.deepEqual(listDir(join(d, "none")), []);
	assert.deepEqual(listDir(join(d, "f.txt"), { types: true }), []);
});

test("walkDirs limits depth, skips names, and fails closed on request", () => {
	const d = mkdtempSync(join(tmpdir(), "walk-"));
	mkdirSync(join(d, "a", "b", "c"), { recursive: true });
	mkdirSync(join(d, "node_modules", "x"), { recursive: true });
	const seen = [];
	walkDirs(d, { maxDepth: 2, skip: (n) => n === "node_modules", visit: (p) => void seen.push(p.slice(d.length)) });
	assert.deepEqual(seen.sort(), ["/a", "/a/b"]);
	assert.throws(() => listDirStrict(join(d, "none")));
	assert.throws(() => walkDirs(join(d, "none"), { failClosed: true }));
	assert.doesNotThrow(() => walkDirs(join(d, "none")));
});

// No rule and no finder writes its own recursive folder walk: a function that reads a folder and calls itself.
export function definesOwnWalk(src) {
	const fns = [...src.matchAll(/(?:function\s+(\w+)|const\s+(\w+)\s*=\s*(?:async\s*)?\([^)]*\)\s*=>)/g)];
	return fns.some((m) => {
		const name = m[1] ?? m[2];
		const start = src.indexOf("{", m.index + m[0].length - 1);
		let depth = 0;
		let end = start;
		for (; end < src.length; end++) {
			if (src[end] === "{") depth++;
			else if (src[end] === "}" && --depth === 0) break;
		}
		const body = src.slice(start, end);
		return /readdirSync|listDir|readdir\(/.test(body) && new RegExp(`\\b${name}\\(`).test(body);
	});
}

test("the walk guard spots a hand-written recursive walk", () => {
	assert.ok(definesOwnWalk("const walk = (d) => { for (const e of listDir(d)) walk(e); };"));
	assert.ok(definesOwnWalk("function w(d) { readdirSync(d).forEach(w2 => w(d)); }"));
	assert.ok(!definesOwnWalk("function f(d) { return listDir(d); }"));
});

test("no rule or rebuildables.mjs defines its own recursive walk or reads folders directly", () => {
	const root = new URL("../src/", import.meta.url).pathname;
	const files = [join(root, "rebuildables.mjs"), ...readdirSync(join(root, "rules")).filter((f) => f.endsWith(".mjs")).map((f) => join(root, "rules", f))];
	for (const f of files) {
		const src = readFileSync(f, "utf8");
		assert.ok(!definesOwnWalk(src), `${f} defines its own recursive walk`);
		assert.doesNotMatch(src, /readdirSync/, `${f} reads a folder directly`);
	}
});

test("one findCodeRepos definition in src", () => {
	const root = new URL("../src/", import.meta.url).pathname;
	const all = readdirSync(root, { recursive: true }).filter((f) => f.endsWith(".mjs"));
	const defs = all.filter((f) => /function findCodeRepos/.test(readFileSync(join(root, f), "utf8")));
	assert.equal(defs.length, 1);
});
