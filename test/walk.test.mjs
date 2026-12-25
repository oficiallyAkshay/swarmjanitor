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
const strip = (src) => src.replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
const bodyAt = (s, open) => {
	let depth = 0;
	for (let i = open; i < s.length; i++) {
		if (s[i] === "{") depth++;
		else if (s[i] === "}" && --depth === 0) return s.slice(open, i + 1);
	}
	return s.slice(open);
};
// A walk rebuilt from listDir: a function that lists and calls itself, or a while loop that
// pops a folder, lists it and pushes the results back.
export const handWalk = (raw) => {
	const s = strip(raw);
	const fns = [...s.matchAll(/function\s*\*?\s*([A-Za-z_$][\w$]*)\s*\([^)]*\)\s*\{|(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s*)?(?:function\s*\*?\s*[\w$]*\s*)?\([^)]*\)\s*(?:=>\s*)?\{|(?:^|[\s,{;])(?:static\s+|async\s+)?([A-Za-z_$][\w$]*)\s*\([^)]*\)\s*\{/gm)];
	for (const m of fns) {
		const name = m[1] || m[2] || m[3];
		if (/^(?:if|for|while|switch|catch|function)$/.test(name)) continue;
		const body = bodyAt(s, m.index + m[0].length - 1);
		if (/\blistDir(?:Strict)?\s*\(/.test(body) && new RegExp(`(?:\\b|\\.)${name.replace(/\$/g, "\\$")}\\s*\\(`).test(body.slice(1))) return true;
	}
	for (const m of s.matchAll(/\bwhile\s*\([^)]*\)\s*\{/g)) {
		const body = bodyAt(s, m.index + m[0].length - 1);
		if (/\blistDir(?:Strict)?\s*\(/.test(body) && /\.(?:pop|shift)\s*\(/.test(body) && /\.(?:push|unshift)\s*\(/.test(body)) return true;
	}
	return false;
};
export const readsFolderDirectly = (src) => DIRECT_READ.test(strip(src)) || handWalk(src);
const FIND_DEF = /\b(?:function\s*\*?|const|let|var|class)\s+findCodeRepos\b|(?:^|[{};,])\s*(?:static\s+|async\s+)?findCodeRepos\s*\([^)]*\)\s*\{|\bfindCodeRepos\s*[:=]/m;
export const definesFindCodeRepos = (src) => FIND_DEF.test(strip(src));

test("the walk guard spots every direct folder read and every hand-written listDir walk", () => {
	for (const src of [
		"const stack = [r]; while (stack.length) { for (const n of readdirSync(stack.pop())) stack.push(n); }",
		"const d = opendirSync(p);",
		"readdirSync(p, { recursive: true })",
		"await readdir(p)",
		"this.opendir(p)",
		// a literal listDir stack walk
		"export function deep(r){const stack=[r];while(stack.length){const d=stack.pop();for(const e of listDir(d,{types:true}))if(e.isDirectory())stack.push(d+'/'+e.name);}}",
		// a literal listDir self-calling walk
		"function walk(d){ for (const e of listDir(d, { types: true })) if (e.isDirectory()) walk(d + '/' + e.name); }",
		"const walk = (d) => { for (const n of listDir(d)) walk(n); };",
	]) assert.ok(readsFolderDirectly(src), src);
	assert.ok(!readsFolderDirectly("// readdirSync is banned\nconst x = listDir(d);"));
	assert.ok(!readsFolderDirectly("function f(d){ const out = []; for (const n of listDir(d)) out.push(n); return out; }"));
});

test("the findCodeRepos guard spots every declaration form", () => {
	for (const src of ["var findCodeRepos = () => [];", "let findCodeRepos = 1", "const findCodeRepos = 1", "function findCodeRepos() {}", "class A { findCodeRepos() { return []; } }", "export const o = { findCodeRepos: () => [] };"])
		assert.ok(definesFindCodeRepos(src), src);
	assert.ok(!definesFindCodeRepos("import { findCodeRepos } from './x.mjs'; findCodeRepos(a);"));
});

const SRC = new URL("../src/", import.meta.url).pathname;
const srcFiles = () => readdirSync(SRC, { recursive: true }).filter((f) => f.endsWith(".mjs")).sort();

// Every src file is guarded unless listed here with its reason. walk.mjs is the one reader.
const EXEMPT = {
	"walk.mjs": "the one place that reads folders",
	"judge.mjs": "judges a found item; no rule or finder",
	"relief.mjs": "frees memory after a decision; no rule or finder",
	"spotlight.mjs": "queries the Spotlight index; no rule or finder",
	"rules.mjs": "the rule loader, not a rule",
	"daemon.mjs": "the long-running process loop, not a rule or finder",
	"platform/darwin.mjs": "reads macOS system folders for the platform layer",
	"owners/desktop.mjs": "reads app folders; no rule or finder",
};

test("every exempt file exists and has a reason", () => {
	const all = srcFiles();
	for (const [f, why] of Object.entries(EXEMPT)) {
		assert.ok(all.includes(f), `${f} is exempt but does not exist`);
		assert.ok(why.length > 10, `${f} needs a reason`);
	}
});

test("every src file reads folders only through walk.mjs, except the named exempt files", () => {
	const guarded = srcFiles().filter((f) => !(f in EXEMPT));
	assert.ok(guarded.length > 20);
	const bad = guarded.filter((f) => readsFolderDirectly(readFileSync(join(SRC, f), "utf8")));
	assert.deepEqual(bad, [], "these files read a folder directly or hand-write a walk");
});

test("one findCodeRepos definition in src", () => {
	const defs = srcFiles().filter((f) => definesFindCodeRepos(readFileSync(join(SRC, f), "utf8")));
	assert.equal(defs.length, 1, defs.join(","));
});

test("holdsSharedFiles finds a hard link in a nested folder and gives up past its budget", async () => {
	const { holdsSharedFiles } = await import("../src/act.mjs");
	const { linkSync } = await import("node:fs");
	const d = mkdtempSync(join(tmpdir(), "walk-"));
	mkdirSync(join(d, "a", "b"), { recursive: true });
	writeFileSync(join(d, "a", "b", "f"), "x");
	assert.equal(holdsSharedFiles(join(d, "a")), false);
	linkSync(join(d, "a", "b", "f"), join(d, "a", "g"));
	assert.equal(holdsSharedFiles(join(d, "a")), true);
	assert.equal(holdsSharedFiles(join(d, "a"), { left: 1 }), false);
});
