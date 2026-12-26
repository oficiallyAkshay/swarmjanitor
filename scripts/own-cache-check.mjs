// Node reads the cache.json the Rust loop wrote (`swarmjanitor-rs --own-cache yes`) and judges the same folders itself.
// Usage: node scripts/own-cache-check.mjs <settings folder of the Rust loop> <walked tree of folders named r*, each a repository>
// Prints one JSON line: how many verdicts Node read, and how many equal what Node's own judge says for that folder.
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { eachVerdict, readCache } from "../src/cache.mjs";
import { BACKSTOP_KEEP, judge } from "../src/judge.mjs";
const [state, tree] = process.argv.slice(2);
const c = readCache(join(state, "cache.json"));
const real = (await import("node:fs")).realpathSync(tree);
const got = new Map();
for (const [names, name, dir] of eachVerdict(c.verdicts)) got.set(join(dir, name), names[name]);
const dirs = readdirSync(real).filter((n) => n.startsWith("r"));
let same = 0, other = [];
const now = Date.now();
for (const n of dirs) {
	const path = join(real, n);
	const held = got.get(path);
	const keep = Array.isArray(held) ? c.keeps[held[0]] : null;
	const node = await judge("no-rule-folder", { path, id: n, uid: process.getuid(), now, bootMs: 0, idleDays: 7, look: { owners: [], procs: [], openPaths: [], cwds: [], protected: [] } });
	const ok = keep && keep.verdict.keep === node.keep && (keep.verdict.question ?? 0) === (node.question ?? 0);
	if (ok) same++; else other.push({ n, rust: keep?.verdict, node: { keep: node.keep, question: node.question } });
}
console.log(JSON.stringify({ format: c.format, folders: dirs.length, verdictsRead: got.size, keeps: c.keeps.length, backstop: c.keeps[0]?.verdict.keep === BACKSTOP_KEEP, same, differ: other.slice(0, 3) }));
