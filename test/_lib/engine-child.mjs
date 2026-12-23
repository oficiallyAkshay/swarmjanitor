/**
 * test/_lib/engine-child.mjs — the whole engine (runDaemon) in a process of its own, so a test reads that process's
 * memory alone: `node engine-child.mjs <settings folder> <root> [<rules folder> | rule,...] [gone]`. Its backstop root is
 * `<root>` alone, its rules are those of `<rules folder>` or the named rules of src/rules/ (none when none are named), it
 * has no probe, and every act is a stand-in that does nothing. Each log line goes to stdout; the exit code is the engine's.
 * The parent sets HOME and TMPDIR (test/_lib/hermetic-env.mjs). A session's end walks at once (no 10-minute gap after the
 * last walk), so the test's second walk comes whether or not the disk is low. `ENGINE_CHILD_MARKS` (JSON) sets more marks.
 * With `gone`, every folder's owner is over, so each one goes, and the acts are the engine's own: a folder cannot be
 * given an old change time, which is what lets a folder with no owner go.
 */

import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { engineLook, runDaemon } from "../../src/daemon.mjs";
import { MARKS } from "../../src/engine.mjs";

const [dir, root, rules = "", gone] = process.argv.slice(2);
const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
const named = !rules.includes("/");
const rulesDir = named ? mkdtempSync(join(tmpdir(), "rules-")) : rules;
for (const name of named ? rules.split(",").filter(Boolean) : []) {
	writeFileSync(join(rulesDir, `${name}.mjs`), `export { default } from ${JSON.stringify(new URL(`../../src/rules/${name}.mjs`, import.meta.url).href)};\n`);
}
process.exitCode = await runDaemon({
	dir,
	rulesDir,
	roots: async () => [root],
	guards,
	// The memory tests measure a whole walk with no time limit: the clearing's walk (src/daemon.mjs).
	marks: { ...MARKS, sessionWalkGapMs: 0, passMs: Number.POSITIVE_INFINITY, passEndMs: Number.POSITIVE_INFINITY, ...JSON.parse(process.env.ENGINE_CHILD_MARKS ?? "{}") },
	...(gone ? { look: async (o) => ({ ...(await engineLook(o)), owners: [() => "yes"] }) } : { act: async () => ({}) }),
});
