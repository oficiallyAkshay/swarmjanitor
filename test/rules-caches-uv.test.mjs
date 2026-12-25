// The uv-cache-entries rule: an archive entry of uv's cache, judged only while a uv holds the cache lock. The ticket's
// proof is here: an entry a running uv holds is a kept verdict, never an alert (the false alerts of 2026-12-20, when a
// held lock counted as a failed check, uv failed in a removed folder and an entry gone since its listing failed a
// check, do not come back).

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { judge } from "../src/judge.mjs";
import { platform } from "../src/platform/index.mjs";
import { folderFinders } from "../src/rules.mjs";
import uvEntries from "../src/rules/uv-cache-entries.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";

const registry = await useRegistry();

const FAKE_UV = "/fake/bin/uv";
const base = () => realpathSync(mkdtempSync(join(tmpdir(), "rules-caches-uv-")));
const HOLDERS = [{ pid: "11", command: "uv" }];

/** A uv that answers `cache dir` and records where each call ran. */
function uvExec(cacheDir, { failing = null } = {}) {
	const calls = [];
	const exec = async (cmd, args, opts) => {
		calls.push({ cmd, args, cwd: opts?.cwd });
		if (cmd !== FAKE_UV) throw new Error(`unexpected ${cmd}`);
		if (failing === args[1]) throw new Error("uv failed");
		return { stdout: `${cacheDir}\n` };
	};
	exec.calls = calls;
	return exec;
}

/** The old fixture: four entries (unused, open, linked, fresh), an environment link to one, a dangling link. */
function cacheFixture() {
	const cacheDir = base();
	const archive = join(cacheDir, "archive-v0");
	const at = (n) => join(archive, n);
	const old = new Date(Date.now() - 2 * 24 * 3600 * 1000);
	for (const n of ["unused", "open", "linked", "fresh"]) {
		mkdirSync(join(at(n), "lib"), { recursive: true });
		writeFileSync(join(at(n), "lib", "f"), "x");
		if (n !== "fresh") utimesSync(at(n), old, old);
	}
	mkdirSync(join(cacheDir, "environments-v2"));
	const envLink = join(cacheDir, "environments-v2", "h");
	symlinkSync(at("linked"), envLink);
	symlinkSync(at("gone"), join(cacheDir, "environments-v2", "dangling"));
	const ctx = (over = {}) => ({ uvBin: FAKE_UV, execImpl: uvExec(cacheDir), fileHolders: async () => HOLDERS, ...over });
	const look = (over = {}) => quietLook({ openPaths: [join(at("open"), "lib", "f")], procs: [{ started: 0, command: `${envLink}/bin/python server` }], ...over });
	return { cacheDir, at, envLink, ctx, look };
}

test("uv-entries-while-locked: a held lock under the low mark removes an unused entry and keeps one in use", async () => {
	const fx = cacheFixture();
	const v = await sweep(uvEntries, fx.ctx(), fx.look());
	assert.deepEqual(reasons(v), {
		[fx.at("unused")]: "remove",
		[fx.at("open")]: "a process has a file open inside",
		[fx.at("linked")]: "a live process names an environment linked to it",
		[fx.at("fresh")]: "changed in the last day",
	});
	assert.equal(v.get(fx.at("unused")).act, "remove");
	assert.equal(v.get(fx.at("unused")).rebuildable, true);
	assert.ok(["open", "linked", "fresh"].every((n) => existsSync(join(fx.at(n), "lib", "f"))));
	// An entry carries the environments linked to it, and a dangling link names no entry.
	const found = await uvEntries.find(fx.ctx());
	assert.deepEqual(found.find((c) => c.path === fx.at("linked")).links, [fx.envLink]);
	assert.deepEqual(found.find((c) => c.path === fx.at("unused")).links, []);
});

test("uv-entries-while-locked: space not low keeps every entry", async () => {
	const fx = cacheFixture();
	const v = await sweep(uvEntries, fx.ctx(), fx.look({ openPaths: [], procs: [], lowSpace: false }));
	assert.ok([...v.values()].every((x) => x.keep === "space is not low"));
});

test("uv-entries-while-locked: with no holder of the lock the rule finds nothing (uv cache prune is the way then)", async () => {
	const fx = cacheFixture();
	assert.deepEqual(await uvEntries.find(fx.ctx({ fileHolders: async () => [] })), []);
	assert.deepEqual(await uvEntries.find(fx.ctx({ fileHolders: async () => null })), []);
});

test("uv-holders-by-process: with the walk's process list only the uv processes are asked for the lock, and with none running nothing is asked", async () => {
	const fx = cacheFixture();
	const asked = [];
	const fileHolders = async (file, opts) => (asked.push(opts.pids), HOLDERS);
	const processes = [
		{ pid: 11, command: "/opt/tools/bin/uv run --with demo server.py" },
		{ pid: 12, command: "uvx demo-server" },
		{ pid: 13, command: "/usr/bin/python3 /w/uvloop/bench.py" },
		{ pid: 14, command: "node /w/uv.mjs" },
	];
	assert.equal((await uvEntries.find(fx.ctx({ fileHolders, processes }))).length > 0, true);
	assert.deepEqual(asked, [[11, 12]], "the two uv processes, in one ask");
	// No uv runs: no holder is possible, so neither uv nor lsof starts.
	const exec = uvExec(fx.cacheDir);
	assert.deepEqual(await uvEntries.find(fx.ctx({ execImpl: exec, fileHolders, processes: processes.slice(2) })), []);
	assert.deepEqual([asked.length, exec.calls.length], [1, 0]);
	// The platform's ask names those processes to lsof.
	const calls = [];
	await platform.fileHolders("/c/.lock", { execImpl: async (bin, args) => (calls.push(args), { stdout: "p11\ncuv\n" }), pids: [11, 12] });
	assert.deepEqual(calls, [["-n", "-P", "-w", "-F", "pc", "-a", "-p", "11,12", "/c/.lock"]]);
});

test("uv-failures-are-kept: no uv, a failing cache dir or a cache that cannot be read finds nothing and fails nothing", async () => {
	const fx = cacheFixture();
	assert.deepEqual(await uvEntries.find(fx.ctx({ uvBin: null })), []);
	assert.deepEqual(await uvEntries.find(fx.ctx({ execImpl: uvExec(fx.cacheDir, { failing: "dir" }) })), []);
	assert.deepEqual(await uvEntries.find(fx.ctx({ execImpl: uvExec(base()) })), [], "a cache with no archive could not be read");
	assert.deepEqual(await uvEntries.find(fx.ctx({ fileHolders: async () => Promise.reject(new Error("lsof failed")) })), []);
});

test("uv-runs-from-home: uv runs from the home folder, so a removed session folder cannot fail it", async () => {
	const fx = cacheFixture();
	const exec = uvExec(fx.cacheDir);
	await uvEntries.find({ uvBin: FAKE_UV, execImpl: exec, fileHolders: async () => HOLDERS });
	assert.ok(exec.calls.length >= 1 && exec.calls.every((c) => c.cwd === homedir()), "the home folder by default");
	assert.deepEqual(exec.calls[0].args, ["cache", "dir"]);
	assert.ok(exec.calls.every((c) => !c.args.includes("prune") && !c.args.includes("--force")), "never a prune or a force");
	const named = uvExec(fx.cacheDir);
	await uvEntries.find({ uvBin: FAKE_UV, execImpl: named, fileHolders: async () => HOLDERS, cwd: fx.cacheDir });
	assert.ok(named.calls.every((c) => c.cwd === fx.cacheDir), "every uv call names the folder to run in");
});

test("uv-held-entry-is-a-keep: an entry a running uv holds is a plain keep, never an alert", async () => {
	const fx = cacheFixture();
	const held = { path: fx.at("linked"), links: [fx.envLink], look: fx.look(), now: Date.now() };
	const v = await judge("uv-cache-entries", held);
	assert.equal(v.keep, "a live process names an environment linked to it");
	assert.equal("error" in v, false, "a keep with a reason, not an error");
	assert.equal("remove" in v, false);
	// The open-file and young cases are the same: plain keeps.
	for (const [name, why] of [["open", "a process has a file open inside"], ["fresh", "changed in the last day"]]) {
		const k = await judge("uv-cache-entries", { path: fx.at(name), links: [], look: fx.look(), now: Date.now() });
		assert.deepEqual(Object.keys(k), ["keep"], name);
		assert.equal(k.keep, why);
	}
});

test("uv-held-entry-is-a-keep: the find reports no error while uv holds the lock, through the finders the slow loop runs", async () => {
	const fx = cacheFixture();
	const logged = [];
	const finders = folderFinders(registry.current(), { ctx: fx.ctx(), look: () => fx.look(), log: (o) => logged.push(o) });
	// A finder gives its items one at a time (an iterable), as the walk reads them.
	const items = (await Promise.all(finders.map(async (f) => Array.from(await f())))).flat().filter((i) => i.rule === "uv-cache-entries");
	assert.equal(items.length, 4);
	const checks = new Map();
	for (const i of items) checks.set(i.path, await i.check());
	assert.equal(checks.get(fx.at("linked")).keep, "a live process names an environment linked to it");
	assert.equal(checks.get(fx.at("unused")).keep, undefined);
	assert.deepEqual(
		logged.filter((l) => l.error),
		[],
		"the finder logged no error",
	);
});

test("uv-held-entry-is-a-keep: an entry gone since it was listed is a keep, not a failed check", async () => {
	const fx = cacheFixture();
	const [first] = await uvEntries.find(fx.ctx());
	rmSync(first.path, { recursive: true });
	const v = await judge("uv-cache-entries", { ...first, look: fx.look(), now: Date.now() });
	assert.equal(v.keep, "gone since it was listed");
	assert.equal("error" in v, false);
});

test("uv-held-entry-is-a-keep: unreadable open files or processes keep the entry as a plain keep", async () => {
	const fx = cacheFixture();
	for (const over of [{ openPaths: null }, { procs: null }]) {
		const v = await judge("uv-cache-entries", { path: fx.at("unused"), links: [], look: fx.look(over), now: Date.now() });
		assert.equal(typeof v.keep, "string");
		assert.equal("error" in v, false, JSON.stringify(Object.keys(v)));
	}
});

test("uv-entries-unreadable-bucket: an environments bucket that cannot be read gives no candidates", async (t) => {
	const fx = cacheFixture();
	const bucket = join(fx.cacheDir, "environments-v2");
	chmodSync(bucket, 0o000);
	t.after(() => chmodSync(bucket, 0o755));
	if (process.getuid?.() === 0) return t.skip("root reads a mode-000 folder");
	assert.deepEqual(await uvEntries.find(fx.ctx()), []);
});

test("uv-entries-unlistable-cache: a cache folder that can be entered but not listed gives no candidates", async (t) => {
	const fx = cacheFixture();
	chmodSync(fx.cacheDir, 0o311);
	t.after(() => chmodSync(fx.cacheDir, 0o755));
	if (process.getuid?.() === 0) return t.skip("root lists a mode-311 folder");
	assert.deepEqual(await uvEntries.find(fx.ctx()), []);
});
