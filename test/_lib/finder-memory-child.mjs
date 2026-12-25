/**
 * `node finder-memory-child.mjs <count>`: one folder rule finds <count> planted paths, and the walk's finder is read item
 * by item as slowPass reads it. Prints the growth of the process's highest resident memory in MB, and the items read.
 */
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { JUDGE_KINDS, useRules } from "../../src/judge.mjs";
import { createRegistry, folderFinders } from "../../src/rules.mjs";

const count = Number(process.argv[2]);
const rulesDir = mkdtempSync(join(tmpdir(), "finder-rules-"));
const find = `async find() { return Array.from({ length: ${count} }, (_, i) => ({ path: "/made-up/many/desk-test-" + String(i).padStart(6, "0") })); }`;
writeFileSync(join(rulesDir, "planted.mjs"), `export default { name: "planted", about: "planted folders", subject: "folder", owner: "session", rebuildable: false, act: "remove", on: true, marks: {}, ${find}, idle: () => null };\n`);
mkdirSync(join(rulesDir, "none"), { recursive: true });
const registry = createRegistry({ dir: rulesDir, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());
const finders = folderFinders(registry.current(), { ctx: {}, look: () => ({}) });
globalThis.gc?.();
const before = process.memoryUsage().rss;
let read = 0;
for (const find of finders) for (const item of await find()) if (item.path) read++;
const peak = process.resourceUsage().maxRSS * 1024;
console.log(JSON.stringify({ growthMb: Math.round((peak - before) / 1048576), read }));
