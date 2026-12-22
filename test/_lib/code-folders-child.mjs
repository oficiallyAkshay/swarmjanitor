/**
 * test/_lib/code-folders-child.mjs — one search for the code folders (src/spotlight.mjs codeFolders) in a process of
 * its own, so a test reads that search's memory alone: `node code-folders-child.mjs <home>`. Prints one JSON line:
 * the folders found, and the process's resident memory in MB before the search and at its highest.
 */

import { codeFolders } from "../../src/spotlight.mjs";

const before = process.memoryUsage.rss() / 2 ** 20;
const found = await codeFolders(process.argv[2]);
process.stdout.write(`${JSON.stringify({ found, beforeMb: before, peakMb: process.resourceUsage().maxRSS / 1024 })}\n`);
