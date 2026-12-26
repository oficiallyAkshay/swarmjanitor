// Every file in src/rules has a test of its own beside the shared planted case (every-kind.test.mjs). The map below names
// that test for each rule; a new rule file with no entry fails here, and so does an entry whose file is gone or no longer
// names its rule.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename } from "node:path";
import { test } from "node:test";

const RULES = new URL("../src/rules/", import.meta.url);
const HERE = new URL("./", import.meta.url);

const OWN_TEST = {
	"chrome-copies": "rules-caches.test.mjs",
	"claude-vm-images": "rules-caches.test.mjs",
	"closed-ticket-folders": "rules-closed-ticket-folders.test.mjs",
	"dead-test-runs": "rules-dead-test-runs.test.mjs",
	"dev-caches": "rules-caches.test.mjs",
	"gone-job-app": "process-rules.test.mjs",
	"gone-session-leftover": "process-rules.test.mjs",
	"idle-dev-server": "process-rules.test.mjs",
	"idle-node-modules": "rules-idle-node-modules.test.mjs",
	"idle-simulator": "process-rules.test.mjs",
	"idle-tool-servers": "rules-idle-tool-servers.test.mjs",
	"runaway-agent-command": "rules-runaway-agent-command.test.mjs",
	"listed-run-folders": "rules-listed-run-folders.test.mjs",
	"lower-bulk-work": "rules-bulk-work.test.mjs",
	"module-caches": "rules-module-caches.test.mjs",
	"orphan-headless-browser": "process-rules.test.mjs",
	"orphan-test-run": "process-rules.test.mjs",
	"pause-bulk-work": "rules-bulk-work.test.mjs",
	"finished-board-runs": "rules-finished-board-runs.test.mjs",
	"plain-copies": "rules-worktrees.test.mjs",
	"playwright-browsers": "rules-playwright-browsers.test.mjs",
	"private-tmp-folders": "rules-temp.test.mjs",
	"quiet-headless-job": "process-rules.test.mjs",
	"rebuildable-folders": "rules-rebuildable-folders.test.mjs",
	"resume-bulk-work": "rules-bulk-work.test.mjs",
	"session-scratch": "rules-worktrees.test.mjs",
	"temp-entries": "rules-temp.test.mjs",
	"test-folders": "rules-test-folders.test.mjs",
	"unconnected-tool-server": "process-rules.test.mjs",
	"uv-cache-entries": "rules-caches-uv.test.mjs",
	worktrees: "rules-worktrees.test.mjs",
};

const ruleNames = () => readdirSync(RULES).filter((f) => f.endsWith(".mjs")).map((f) => basename(f, ".mjs")).sort();

test("rules-have-tests: every file in src/rules has a test of its own named here", () => {
	assert.deepEqual(ruleNames().filter((n) => !Object.hasOwn(OWN_TEST, n)), [], "a rule file with no test of its own: add a test file and name it in OWN_TEST");
	assert.deepEqual(Object.keys(OWN_TEST).filter((n) => !ruleNames().includes(n)), [], "an entry for a rule file that is gone");
});

test("rules-have-tests: each named test exists and names its rule", () => {
	for (const [rule, file] of Object.entries(OWN_TEST)) {
		assert.ok(existsSync(new URL(file, HERE)), `${file} (the test of ${rule}) is missing`);
		assert.match(file, /\.test\.mjs$/);
		assert.ok(readFileSync(new URL(file, HERE), "utf8").includes(rule), `${file} does not name ${rule}`);
	}
});

test("rules-have-tests: the shared planted case is never a rule's own test", () => {
	for (const file of Object.values(OWN_TEST)) assert.ok(!/^(every-kind|engine-memory)/.test(file), file);
});
