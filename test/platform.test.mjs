#!/usr/bin/env node
// The platform module: the part for each system is picked once from
// process.platform; only macOS has a part, and any other system gets the
// refusal. The names the product owns (settings folder, variables, job labels)
// use the swarmjanitor name.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { APP_LABEL, LABEL, appPlistPath, childSizes, jobPlist, plistPath, setPriority, settingsDir } from "../src/platform/darwin.mjs";
import { PLATFORM_ENV, choosePlatform, platform, refusal, systemKey } from "../src/platform/index.mjs";

test("platform-choice: macOS gets its part, chosen from process.platform; any other system has none", () => {
	assert.equal(choosePlatform("darwin").supported, true);
	assert.equal(choosePlatform("darwin").systemName, "macOS");
	for (const other of ["linux", "win32", "freebsd"]) assert.deepEqual(choosePlatform(other), { supported: false, systemName: other });
	assert.equal(platform, choosePlatform(systemKey()));
});

test("platform-override: SWARMJANITOR_PLATFORM picks the part, process.platform when it is unset or empty", () => {
	assert.equal(PLATFORM_ENV, "SWARMJANITOR_PLATFORM");
	assert.equal(systemKey({ [PLATFORM_ENV]: "darwin" }), "darwin");
	assert.equal(systemKey({ [PLATFORM_ENV]: "" }), process.platform);
	assert.equal(systemKey({}), process.platform);
});

test("platform-refusal: the line and exit code 78 on a system not supported, none on macOS", () => {
	assert.equal(refusal(choosePlatform("darwin")), null);
	assert.deepEqual(refusal(choosePlatform("linux")), { line: "swarmjanitor: not supported on linux yet", code: 78 });
	assert.deepEqual(refusal(choosePlatform("freebsd")), { line: "swarmjanitor: not supported on freebsd yet", code: 78 });
});

test("darwin-names: the settings folder is ~/.swarmjanitor and the background jobs are io.github.swarmjanitor.*", () => {
	assert.equal(settingsDir("/Users/me"), "/Users/me/.swarmjanitor");
	assert.equal(settingsDir(), join(process.env.HOME, ".swarmjanitor"));
	assert.equal(LABEL, "io.github.swarmjanitor.engine");
	assert.equal(APP_LABEL, "io.github.swarmjanitor.app");
	assert.equal(plistPath("/Users/me"), "/Users/me/Library/LaunchAgents/io.github.swarmjanitor.engine.plist");
	assert.equal(appPlistPath("/Users/me"), "/Users/me/Library/LaunchAgents/io.github.swarmjanitor.app.plist");
});

test("darwin-child-sizes: a du that fails keeps the lines it printed", async () => {
	const execImpl = async () => {
		throw Object.assign(new Error("timed out"), { stdout: "8\t/x/a\n16\t/x\n" });
	};
	assert.deepEqual(await childSizes("/x", { execImpl }), [
		{ path: "/x/a", bytes: 8192 },
		{ path: "/x", bytes: 16384 },
	]);
	assert.deepEqual(await childSizes("/x", { execImpl: async () => { throw new Error("no du"); } }), []);
});

test("launchd-keepalive: the job runs the one engine process at login and launchd starts it again when it dies", () => {
	const text = jobPlist({ nodePath: "/opt/node", scriptPath: "/opt/sj/bin/swarmjanitor.mjs", dir: "/Users/me/.swarmjanitor" });
	assert.match(text, /<key>RunAtLoad<\/key>\s*<true\/>/);
	// Ended by a crash, a kill or an error exit: started again; a stop that exits 0 stays stopped.
	assert.match(text, /<key>KeepAlive<\/key>\s*<dict>\s*<key>SuccessfulExit<\/key>\s*<false\/>/);
	assert.match(text, /<key>ThrottleInterval<\/key>\s*<integer>10<\/integer>/);
	assert.doesNotMatch(text, /StartInterval/);
	assert.match(text, /exec "\$0" "\$1" run/);
	assert.match(text, /<string>\/opt\/node<\/string>\s*<string>\/opt\/sj\/bin\/swarmjanitor.mjs<\/string>/);
	assert.match(text, /engine\.log/);
});

test("darwin-priority-gone: a priority call on a process that is gone throws with code ESRCH; other failures keep theirs", async () => {
	const gone = Object.assign(new Error("Command failed: taskpolicy -b -p 4242"), { code: 1, stderr: "taskpolicy: setpriority(): No such process\n" });
	await assert.rejects(setPriority(4242, "background", { execImpl: async () => Promise.reject(gone) }), (e) => e.code === "ESRCH");
	const goneRenice = Object.assign(new Error("Command failed"), { code: 1, stderr: "renice: 4242: getpriority: No such process\n" });
	await assert.rejects(setPriority(4242, "lowest", { execImpl: async () => Promise.reject(goneRenice) }), (e) => e.code === "ESRCH");
	const other = Object.assign(new Error("Command failed"), { code: 1, stderr: "taskpolicy: Operation not permitted\n" });
	await assert.rejects(setPriority(4242, "background", { execImpl: async () => Promise.reject(other) }), (e) => e.code === 1);
});
