/**
 * `node plain-copy-memory-child.mjs <repository> <copy>`: the plain-copy check of the walk (does the copy match a pushed commit) on a
 * repository with a long history and a copy that matches none of its commits, so the match reads the whole history.
 * Prints the growth of the process's highest resident memory in MB and the keep.
 */
import { workSaved } from "../../src/judge.mjs";

const [realRepo, path] = process.argv.slice(2);
globalThis.gc?.();
const before = process.memoryUsage().rss;
const keep = await workSaved({ path, repo: { realRepo } });
const peak = process.resourceUsage().maxRSS * 1024;
console.log(JSON.stringify({ growthMb: Math.round((peak - before) / 1048576), keep }));
