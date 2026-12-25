// `node plain-copy-memory-make.mjs <folder> <commits>`: plants <folder>/repo, a repository with one remote branch of <commits> commits (each with a tree of its own), and <folder>/copy, a plain copy that matches none of them.
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const [root, n] = [process.argv[2], Number(process.argv[3])];
const repo = join(root, "repo"); mkdirSync(repo, { recursive: true });
execFileSync("git", ["init", "-q", repo]);
const lines = [];
for (let i = 1; i <= n; i++) lines.push(`commit refs/remotes/origin/main`, `committer A <a@example.invalid> ${1_700_000_000 + i} +0000`, "data 1", "c", `M 100644 inline f.txt`, "data 8", String(i).padStart(7, "0"), "");
const r = spawnSync("git", ["-C", repo, "fast-import", "--quiet"], { input: lines.join("\n"), maxBuffer: 1 << 28 });
if (r.status) throw new Error(String(r.stderr));
mkdirSync(join(root, "copy")); writeFileSync(join(root, "copy/f.txt"), "not any commit\n");
