/**
 * test/_lib/engine-child.mjs — the whole engine (runDaemon) in a process of its own, so a test reads that process's
 * memory alone: `node engine-child.mjs <settings folder> <root>`. Its backstop root is `<root>` alone, it has no rule
 * file and no probe, and every act is a stand-in that does nothing. Each log line goes to stdout; the exit code is the
 * engine's. The parent sets HOME and TMPDIR (test/_lib/hermetic-env.mjs).
 */

import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runDaemon } from "../../src/daemon.mjs";

const [dir, root] = process.argv.slice(2);
const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
process.exitCode = await runDaemon({
	dir,
	rulesDir: mkdtempSync(join(tmpdir(), "no-rules-")),
	roots: async () => [root],
	guards,
	act: async () => ({}),
});
