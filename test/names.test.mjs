// Virama's process names (src/names.mjs): short, safe names, never the full command line.

import assert from "node:assert/strict";
import { test } from "node:test";
import { commandName } from "../src/names.mjs";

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
