/** `node cache-load-child.mjs <settings folder>`: opens the cache there and prints the growth of the process's highest resident memory, in MB. */
import { openCache } from "../../src/cache.mjs";

const before = process.memoryUsage().rss;
const cache = openCache(process.argv[2]);
const peak = process.resourceUsage().maxRSS * 1024;
console.log(JSON.stringify({ growthMb: Math.round((peak - before) / 1048576), verdicts: Object.keys(cache.data.verdicts).length }));
