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

test("walkDirs limits depth, skips names, and never throws", () => {
	const d = mkdtempSync(join(tmpdir(), "walk-"));
	mkdirSync(join(d, "a", "b", "c"), { recursive: true });
	mkdirSync(join(d, "node_modules", "x"), { recursive: true });
	const seen = [];
	walkDirs(d, { maxDepth: 2, skip: (n) => n === "node_modules", visit: (p) => void seen.push(p.slice(d.length)) });
	assert.deepEqual(seen.sort(), ["/a", "/a/b"]);
	assert.throws(() => listDirStrict(join(d, "none")));
	assert.doesNotThrow(() => walkDirs(join(d, "none")));
});

// No rule and no finder reads a folder itself: walk.mjs is the one place that does.
const DIRECT_READ = /\b(?:readdir|readdirSync|opendir|opendirSync)\b/;
export const readsFolderDirectly = (src) => DIRECT_READ.test(src.replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, ""));

test("the walk guard spots every direct folder read", () => {
	for (const src of [
		"const stack = [r]; while (stack.length) { for (const n of listDir(stack.pop())) stack.push(n); }".replace("listDir", "readdirSync"),
		"const d = opendirSync(p);",
		"readdirSync(p, { recursive: true })",
		"await readdir(p)",
		"this.opendir(p)",
	]) assert.ok(readsFolderDirectly(src), src);
	assert.ok(!readsFolderDirectly("// readdirSync is banned\nconst x = listDir(d);"));
});

test("a rule, a finder or an owner reads folders only through walk.mjs", () => {
	const root = new URL("../src/", import.meta.url).pathname;
	const mjs = (dir) => readdirSync(join(root, dir), { recursive: true }).filter((f) => f.endsWith(".mjs")).map((f) => join(root, dir, f));
	// owners/desktop.mjs is out of this guard's scope: it reads app folders, and is no rule or finder.
	const files = [join(root, "rebuildables.mjs"), join(root, "worktrees-find.mjs"), ...mjs("rules"), ...mjs("owners").filter((f) => !f.endsWith("/desktop.mjs"))];
	for (const f of files) assert.ok(!readsFolderDirectly(readFileSync(f, "utf8")), `${f} reads a folder directly`);
});

test("one findCodeRepos definition in src", () => {
	const root = new URL("../src/", import.meta.url).pathname;
	const all = readdirSync(root, { recursive: true }).filter((f) => f.endsWith(".mjs"));
	const defs = all.filter((f) => /(function|const|let)\s+findCodeRepos\b/.test(readFileSync(join(root, f), "utf8")));
	assert.equal(defs.length, 1);
});
