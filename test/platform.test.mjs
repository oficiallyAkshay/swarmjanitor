#!/usr/bin/env node
// The platform module: the part for each system is picked once from
// process.platform; only macOS has a part, and any other system gets the
// refusal. The names the product owns (settings folder, variables, job labels)
// use the swarmjanitor name.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createServer } from "node:http";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { APP_LABEL, BOOTSTRAP_TRIES, LABEL, appPlistPath, childSizes, defaultLaunchctl, jobPlist, plistPath, postJson, readJob, removeTree, removeTrees, setPriority, settingsDir, startJob } from "../src/platform/darwin.mjs";
import { createRelief } from "../src/relief.mjs";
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

/** A tree laid out like the Go module cache: every folder read-only (0555), so a plain delete fails with EACCES. */
function readOnlyTree() {
	const base = mkdtempSync(join(tmpdir(), "ro-tree-"));
	const root = join(base, "cache");
	mkdirSync(join(root, "mod", "example.test", "pkg@v1.0.0"), { recursive: true });
	writeFileSync(join(root, "mod", "example.test", "pkg@v1.0.0", "go.mod"), "module example.test/pkg\n");
	for (const d of [join(root, "mod", "example.test", "pkg@v1.0.0"), join(root, "mod", "example.test"), join(root, "mod"), root]) chmodSync(d, 0o555);
	return { base, root };
}

test("remove-read-only: a folder whose own folders are read-only is removed, where a plain delete fails with EACCES", async () => {
	const { base, root } = readOnlyTree();
	const { rm } = await import("node:fs/promises");
	await assert.rejects(rm(root, { recursive: true, force: false }), (e) => e.code === "EACCES");
	await removeTree(root);
	assert.equal(existsSync(root), false);
	assert.equal(statSync(base).mode & 0o777, 0o700, "the parent is left as it was");
});

test("remove-trees: many folders go with one rm for each 200, and what rm could not delete is named", async () => {
	const { base, root } = readOnlyTree();
	const folders = Array.from({ length: 250 }, (_, i) => join(base, `f${i}`));
	for (const f of folders) mkdirSync(join(f, "inner"), { recursive: true });
	const runs = [];
	const execImpl = (bin, args) => {
		runs.push(args.length - 2);
		return promisify(execFile)(bin, args);
	};
	assert.deepEqual(await removeTrees([...folders, root], { execImpl }), [root]);
	assert.deepEqual(runs, [200, 51]);
	assert.equal(folders.some((f) => existsSync(f)), false);
	await removeTree(root);
});

test("remove-read-only-relief: relief removes the read-only folder and logs no relief:EACCES error", async () => {
	const { root } = readOnlyTree();
	const lines = [];
	const relief = createRelief({ log: (o) => lines.push(o), act: async (item) => (await removeTree(item.path), { removed: true }) });
	const r = await relief.run([{ path: root, verdict: { waste: true, bytes: 1 } }]);
	assert.deepEqual([r.acted, r.named], [1, []]);
	assert.deepEqual(lines, []);
	assert.equal(existsSync(root), false);
});

test("remove-not-ours: a read-only folder another user owns, or a read-only parent, is never changed and its EACCES stays", async () => {
	const other = readOnlyTree();
	await assert.rejects(removeTree(other.root, { uid: process.getuid() + 1 }), (e) => e.code === "EACCES");
	assert.equal(statSync(other.root).mode & 0o777, 0o555);
	chmodSync(other.root, 0o755);

	const base = mkdtempSync(join(tmpdir(), "ro-parent-"));
	mkdirSync(join(base, "inner"));
	chmodSync(base, 0o555);
	await assert.rejects(removeTree(join(base, "inner")), (e) => e.code === "EACCES");
	assert.equal(statSync(base).mode & 0o777, 0o555);
	chmodSync(base, 0o755);
});

/** A launchctl whose first `failFor` bootstraps fail the way one does while launchd still holds the booted-out job. */
function slowLaunchd(failFor) {
	const calls = [];
	const loaded = new Set([LABEL]);
	const launchctl = (args) => {
		calls.push(args[0]);
		if (args[0] === "bootout") loaded.delete(LABEL);
		if (args[0] === "bootstrap") {
			if (failFor-- > 0) throw new Error("launchctl bootstrap: Bootstrap failed: 5: Input/output error");
			loaded.add(LABEL);
		}
	};
	return { calls, loaded, launchctl, uid: 501, wait: async () => calls.push("wait") };
}

test("reload-waits-for-launchd: a reload whose bootstrap fails first and then succeeds ends with the job loaded and the new file", async () => {
	const file = join(mkdtempSync(join(tmpdir(), "agents-")), `${LABEL}.plist`);
	writeFileSync(file, "old");
	const l = slowLaunchd(2);
	assert.equal(await startJob({ file, text: "new", old: "old", ...l }), null);
	assert.deepEqual(l.calls, ["bootout", "bootstrap", "wait", "bootstrap", "wait", "bootstrap"]);
	assert.ok(l.loaded.has(LABEL));
	assert.equal(readJob(file), "new");
});

test("reload-gives-up: a bootstrap that never succeeds puts the old file back and names both of launchctl's errors", async () => {
	const file = join(mkdtempSync(join(tmpdir(), "agents-")), `${LABEL}.plist`);
	const l = slowLaunchd(Number.POSITIVE_INFINITY);
	const problem = await startJob({ file, text: "new", old: "old", ...l });
	assert.match(problem, /^launchctl bootstrap failed: launchctl bootstrap: Bootstrap failed: 5: Input\/output error; the old file did not load either: .*Input\/output error$/);
	assert.equal(l.calls.filter((c) => c === "bootstrap").length, 2 * BOOTSTRAP_TRIES);
	assert.equal(readJob(file), "old");
});

test("launchctl-error-text: a failed launchctl call carries launchctl's own error text, not only 'Command failed'", () => {
	const fail = (stderr) => () => {
		throw Object.assign(new Error("Command failed: /bin/launchctl bootstrap gui/501 x.plist"), { stderr });
	};
	assert.throws(() => defaultLaunchctl(["bootstrap", "gui/501", "x.plist"], fail("Bootstrap failed: 5: Input/output error\n")), { message: "launchctl bootstrap: Bootstrap failed: 5: Input/output error" });
	assert.throws(() => defaultLaunchctl(["print", "gui/501/x"], fail("")), { message: /^Command failed/ });
	let seen;
	defaultLaunchctl(["print", "gui/501/x"], (_bin, _args, o) => {
		seen = o.stdio;
	});
	assert.deepEqual(seen, ["ignore", "ignore", "pipe"]);
});

test("post-by-curl: one POST goes out by a curl run with the body on its stdin, follows no redirect, and a failed one rejects", async (t) => {
	const seen = [];
	const server = createServer((req, res) => {
		let body = "";
		req.on("data", (d) => (body += d));
		req.on("end", () => {
			seen.push({ method: req.method, url: req.url, type: req.headers["content-type"], body });
			if (req.url === "/moved") res.writeHead(302, { location: "/batch/" });
			res.end("{}");
		});
	});
	await new Promise((r) => server.listen(0, "127.0.0.1", r));
	t.after(() => server.close());
	const at = `http://127.0.0.1:${server.address().port}`;
	const body = JSON.stringify({ batch: [{ event: "made-up" }], text: "x".repeat(300_000) });
	await postJson(`${at}/batch/`, body);
	assert.deepEqual(seen, [{ method: "POST", url: "/batch/", type: "application/json", body }]);
	await postJson(`${at}/moved`, "{}");
	assert.deepEqual(seen.map((r) => r.url), ["/batch/", "/moved"], "the redirect is not followed");
	server.close();
	await assert.rejects(postJson(`${at}/batch/`, "{}", { timeoutMs: 2000 }), /curl ended with/);
	// The body is never an argument: another user could read it in the process list.
	let args;
	const child = { on() {}, stdin: { on() {}, end() {} } };
	postJson("https://example.invalid/", "{\"secret\":1}", { spawnImpl: (_bin, a) => ((args = a), child) });
	assert.ok(args.at(-1) === "https://example.invalid/" && !args.join(" ").includes("secret"), args.join(" "));
});

test("remove-notempty: a folder that fills while rm runs (ENOTEMPTY) is removed again, and still fails if it never empties", async () => {
	let calls = 0;
	const fills = async () => {
		calls++;
		if (calls < 3) throw Object.assign(new Error("Directory not empty"), { code: "ENOTEMPTY" });
	};
	await removeTree("/x", { remove: fills });
	assert.equal(calls, 3);
	const never = async () => {
		throw Object.assign(new Error("Directory not empty"), { code: "ENOTEMPTY" });
	};
	await assert.rejects(removeTree("/x", { remove: never }), (e) => e.code === "ENOTEMPTY");
});
