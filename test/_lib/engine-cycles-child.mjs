/**
 * test/_lib/engine-cycles-child.mjs — the whole engine (runDaemon) in a process of its own, with its clocks set so
 * that the work of an hour comes every 2 seconds: `node engine-cycles-child.mjs <settings folder> <root> <endpoint>`.
 * Each 2 seconds it logs the hour lines, plants the canaries and walks for them, sends its counts to `<endpoint>`
 * with the sender metrics use by default, and runs the Spotlight guard on the test's home folder (the real code-folder
 * search and the real `mdfind`; nothing is handed to the app). A session's end walks at once, the walk's backstop
 * root is `<root>` alone, every folder's owner is over, so each one goes, and the acts are the engine's own: the
 * folders are removed for real. No rule of src/rules/ runs. It logs a self line every half second.
 * The parent sets HOME and TMPDIR (test/_lib/hermetic-env.mjs).
 */

import { mkdtempSync, readFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createCanary } from "../../src/canary.mjs";
import { engineLook, runDaemon } from "../../src/daemon.mjs";
import { MARKS } from "../../src/engine.mjs";
import { GUARD_MARKS, createGuards } from "../../src/guards.mjs";
import { METRIC_MARKS, createMetrics } from "../../src/metrics.mjs";

const [dir, root, endpoint] = process.argv.slice(2);
const HOUR_MS = 2000;
const { version } = JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8"));
const log = (o) => process.stdout.write(`${JSON.stringify({ at: new Date().toISOString(), ...o })}\n`);
const notify = async () => {};

process.exitCode = await runDaemon({
	dir,
	rulesDir: mkdtempSync(join(tmpdir(), "rules-")),
	roots: async () => [root],
	log,
	notify,
	marks: { ...MARKS, sessionWalkGapMs: 0, passMs: Number.POSITIVE_INFINITY, passEndMs: Number.POSITIVE_INFINITY, slowEveryMs: 4000, selfHourMs: HOUR_MS, selfEveryMs: 500 },
	metrics: createMetrics({ dir, on: true, version, endpoint, marks: { ...METRIC_MARKS, usageEveryMs: HOUR_MS, sendEveryMs: 500 } }),
	guards: createGuards({ dir, home: homedir(), sys: { run: () => false }, top: async () => null, log, marks: { ...GUARD_MARKS, spotlightEveryMs: HOUR_MS, spotlightFirstMs: 0 } }),
	canary: createCanary({ dir, log, notify, everyMs: HOUR_MS }),
	ticketsWatch: { check: async () => {} },
	updateJob: async () => ({}),
	look: async (o) => ({ ...(await engineLook(o)), owners: [() => "yes"] }),
});
