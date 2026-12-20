// Virama's process names (src/names.mjs): short, safe names, never the full command line.

import assert from "node:assert/strict";
import { test } from "node:test";
import { commandName, runName } from "../src/names.mjs";

const noExe = () => false;

test("a command is named by its program and its safe words only", () => {
	const name = (c) => commandName(c, noExe);
	assert.equal(name("npm test"), "npm test");
	assert.equal(name("npm run build --token=abc"), "npm run build");
	assert.equal(name("node --test worker"), "node --test worker");
	assert.equal(name("/usr/local/bin/node --max-old-space-size=4096 /x/y/run.mjs --key s3cret"), "node run.mjs");
	assert.equal(name("node /p/node_modules/.bin/vitest run"), "vitest run");
	assert.equal(name("python3 -m pytest tests/"), "python3 -m pytest");
	assert.equal(name("claude plugin test plugins/a"), "claude plugin test");
	assert.equal(name("node --token s3cret app.js"), "node", "an unknown flag may take a value: nothing after it is shown");
	assert.equal(name("curl https://user:pw@host/x"), "curl");
});

test("a run reads as folder · command, from the first process that is not a shell", () => {
	const run = {
		rootPid: 10,
		command: "/bin/zsh -c source /x/snap.sh && eval 'npm test'",
		procs: [
			{ pid: 10, command: "/bin/zsh -c source /x/snap.sh && eval 'npm test'" },
			{ pid: 11, command: "npm test" },
		],
	};
	const cwd = new Map([[11, "/home/me/code/atlas"]]);
	assert.equal(runName(run, { cwdOf: () => cwd, home: "/home/me" }), "atlas · npm test");
	assert.equal(runName(run, { cwdOf: () => new Map([[11, "/home/me"]]), home: "/home/me" }), "npm test", "the home folder names nothing");
	assert.equal(runName(run, { home: "/home/me" }), "npm test", "no folder reader: the command alone");
	assert.equal(runName({ command: "/bin/zsh /x/build.sh" }, {}), "zsh build.sh");
});
