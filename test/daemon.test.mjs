// The one background process: one instance (a second start exits), a lock of a dead engine is taken, and a
// session's end becomes a slow-loop reason once its process has exited.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, utimesSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { endedSessions, holdsLock, noteSessionEnd, takeLock } from "../src/daemon.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));

test("lock: one holder; a live holder refuses a second, a dead one's lock is taken", () => {
	const dir = mkdtempSync(join(tmpdir(), "lock-"));
	const alive = new Set([100]);
	const isAlive = (pid) => alive.has(pid);
	assert.equal(takeLock(dir, 100, isAlive), true);
	assert.equal(takeLock(dir, 200, isAlive), false);
	assert.equal(holdsLock(dir, 100), true);
	alive.delete(100);
	assert.equal(takeLock(dir, 200, isAlive), true);
	assert.equal(holdsLock(dir, 100), false);
	assert.equal(holdsLock(dir, 200), true);
});

test("session-end: a notice becomes an ended session only once its process has exited", () => {
	const dir = mkdtempSync(join(tmpdir(), "ended-"));
	const alive = new Set([11, 12]);
	noteSessionEnd(dir, 11);
	noteSessionEnd(dir, 12);
	const opts = { alive: (p) => alive.has(p) };
	assert.deepEqual(endedSessions(dir, opts), []);
	alive.delete(11);
	assert.deepEqual(endedSessions(dir, opts), [11]);
	assert.deepEqual(endedSessions(dir, opts), []);
	// A notice of a process still alive a day later is dropped (its id may be reused).
	const old = new Date(Date.now() - 25 * 60 * 60 * 1000);
	utimesSync(join(dir, "ended", "12"), old, old);
	assert.deepEqual(endedSessions(dir, opts), []);
	assert.deepEqual(readdirSync(join(dir, "ended")), []);
});

test("cli-session-end: the command leaves the notice for the given process", () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	const r = spawnSync(process.execPath, [BIN, "session-end", "--pid", "777"], { encoding: "utf8", env: { ...process.env, HOME: home } });
	assert.equal(r.status, 0, r.stderr);
	assert.ok(existsSync(join(home, ".swarmjanitor", "ended", "777")));
	assert.equal(spawnSync(process.execPath, [BIN, "session-end", "--pid", "x"], { env: { ...process.env, HOME: home } }).status, 64);
});

const waitFor = async (ok, ms = 20_000) => {
	const end = Date.now() + ms;
	while (!ok()) {
		if (Date.now() > end) throw new Error("timed out");
		await new Promise((r) => setTimeout(r, 50));
	}
};

test("one-instance: a second start exits while the first runs; the first stops on SIGTERM and frees the lock", async () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	// No probe: the engine still runs on CPU and disk.
	const env = { ...process.env, HOME: home, SWARMJANITOR_PROBE: join(home, "none") };
	const lock = join(home, ".swarmjanitor", "engine.pid");
	const first = spawn(process.execPath, [BIN, "run"], { env, stdio: ["ignore", "pipe", "pipe"] });
	let out = "";
	first.stdout.on("data", (d) => (out += d));
	const exited = new Promise((r) => first.on("exit", (code) => r(code)));
	await waitFor(() => existsSync(lock) && readFileSync(lock, "utf8") === String(first.pid));

	const second = spawnSync(process.execPath, [BIN, "run"], { env, encoding: "utf8", timeout: 30_000 });
	assert.equal(second.status, 0, second.stderr);
	assert.match(second.stdout, /"exit":"already running"/);
	assert.equal(readFileSync(lock, "utf8"), String(first.pid));

	await waitFor(() => /"loop":"fast"/.test(out));
	first.kill("SIGTERM");
	assert.equal(await exited, 0);
	assert.equal(existsSync(lock), false);
});
