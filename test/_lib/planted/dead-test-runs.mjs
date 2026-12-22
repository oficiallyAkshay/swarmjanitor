import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// A test run that never ends, by a relative name: a command line that named the test's temp folder would be never
// touched (it holds the engine's own name).
const WAIT = 'import { test } from "node:test";\ntest("waits", () => new Promise((r) => setTimeout(r, 600_000)));\n';

/** A `node --test` run with a session's marks, whose shell ends at once, so the system takes it over. */
function testRun(dir, sessionPid) {
	const env = { ...process.env, CLAUDE_PID: String(sessionPid), CLAUDE_CODE_SESSION_ID: randomUUID() };
	const out = execFileSync("/bin/sh", ["-c", '"$1" --test --experimental-test-isolation=none wait.test.mjs </dev/null >/dev/null 2>&1 & echo $!', "_", process.execPath], { cwd: dir, env, encoding: "utf8" });
	const pid = Number(out.trim());
	// The process list is read next: wait until the shell's child shows its own command line.
	for (let i = 0; i < 200 && !execFileSync("/bin/ps", ["-o", "command=", "-p", String(pid)], { encoding: "utf8" }).includes("--test"); i++) spawnSync("sleep", ["0.02"]);
	return { pid };
}

// The run of a session that has ended goes while memory is hot; the run of a live session (this test) stays.
export default {
	ctx: () => ({ memHot: true }),
	plant(root) {
		const dir = join(root, "run");
		mkdirSync(dir);
		writeFileSync(join(dir, "wait.test.mjs"), WAIT);
		return { finished: testRun(dir, spawnSync("true").pid), keep: testRun(dir, process.pid) };
	},
};
