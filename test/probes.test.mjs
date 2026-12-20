/**
 * test/probes.test.mjs — the shared helpers in src/probes.mjs that the rule
 * tests do not reach on their own.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { duBytes } from "../src/probes.mjs";

test("duBytes reads du's kilobytes as bytes", async () => {
	const execImpl = async () => ({ stdout: "12\t/some/folder\n" });
	assert.equal(await duBytes("/some/folder", { execImpl }), 12 * 1024);
});

test("duBytes counts 0 when du fails or prints no number", async () => {
	const fails = async () => {
		throw new Error("du timed out");
	};
	assert.equal(await duBytes("/some/folder", { execImpl: fails }), 0);
	assert.equal(await duBytes("/some/folder", { execImpl: async () => ({ stdout: "" }) }), 0);
});
