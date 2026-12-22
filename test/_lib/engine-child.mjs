/**
 * test/_lib/engine-child.mjs — the whole engine (runDaemon) in a process of its own, so a test reads that process's
 * memory alone: `node engine-child.mjs <settings folder> <root> [<rules folder>]`. Its backstop root is `<root>` alone, it
 * has no rule file but those of `<rules folder>` and no probe, and every act is a stand-in that does nothing. Each log line goes to stdout; the exit code is the
 * engine's. The parent sets HOME and TMPDIR (test/_lib/hermetic-env.mjs). A session's end walks at once (no 10-minute gap
 * after the last walk), so the test's second walk comes whether or not the disk is low.
 */

import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runDaemon } from "../../src/daemon.mjs";
import { MARKS } from "../../src/engine.mjs";

const [dir, root, rulesDir = mkdtempSync(join(tmpdir(), "no-rules-"))] = process.argv.slice(2);
const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
process.exitCode = await runDaemon({
	dir,
	rulesDir,
	roots: async () => [root],
	guards,
	marks: { ...MARKS, sessionWalkGapMs: 0 },
	act: async () => ({}),
});
