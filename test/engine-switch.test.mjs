// The `engine` setting (src/engine-switch.mjs): the Node engine acts only while it names "node", one act at a time
// under one lease, and the switch keeps every other setting.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { realAct } from "../src/act.mjs";
import { LEASE_FILE, LEASE_STALE_MS, readEngine, setEngine, withEngineLease } from "../src/engine-switch.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const scratch = () => mkdtempSync(join(tmpdir(), "engine-switch-"));
const write = (dir, obj) => writeFileSync(join(dir, "settings.json"), JSON.stringify(obj));

test("engine setting: no file, a bad value or bad JSON all mean node", () => {
	const dir = scratch();
	assert.equal(readEngine(dir), "node");
	write(dir, { engine: "Rust" });
	assert.equal(readEngine(dir), "node");
	writeFileSync(join(dir, "settings.json"), "{");
	assert.equal(readEngine(dir), "node");
	write(dir, { engine: "rust" });
	assert.equal(readEngine(dir), "rust");
});

/** The folder removal act of realAct on a folder the check lets go. */
async function removeWith(dir, path) {
	const records = [];
	const act = realAct({ report: { act: (r) => records.push(r) }, engineDir: dir, remove: async () => records.push("removed") && undefined });
	const result = await act({ path, judged: null, item: { path, check: () => null }, rule: "x" });
	return { result, records };
}

test("engine setting: the Node engine does no act while the setting is rust, for each kind of act", async () => {
	const dir = scratch();
	write(dir, { engine: "rust" });
	const sent = [];
	const act = realAct({ report: { act: (r) => sent.push(r) }, engineDir: dir, processes: async () => [{ pid: 9, startKey: "1", command: "x" }], kill: (p, s) => sent.push(`${s} ${p}`), priority: async (p, how) => sent.push(`${how} ${p}`), alive: () => true });
	for (const kind of ["end", "pause", "slow", "lower", "resume"]) {
		assert.deepEqual(await act({ act: kind, pid: 9, startKey: "1", command: "x", rule: "r", was: ["slow"] }), {}, kind);
	}
	const folder = mkdtempSync(join(dir, "f-"));
	const { result } = await removeWith(dir, folder);
	assert.deepEqual(result, {});
	assert.ok(existsSync(folder), "the folder stays");
	assert.deepEqual(sent, [], "no signal, no priority change, no act line");
});

test("engine setting: with node named the same acts run", async () => {
	const dir = scratch();
	write(dir, { engine: "node" });
	const sent = [];
	const act = realAct({ report: { act: (r) => sent.push(r.act) }, engineDir: dir, processes: async () => [{ pid: 9, startKey: "1", command: "x" }], kill: (p, s) => sent.push(`${s} ${p}`), priority: async (p, how) => sent.push(`${how} ${p}`), alive: () => true });
	assert.deepEqual(await act({ act: "pause", pid: 9, startKey: "1", command: "x", rule: "r" }), { paused: true });
	assert.deepEqual(sent, ["SIGSTOP 9", "pause"]);
	assert.ok(!existsSync(join(dir, LEASE_FILE)), "the lease is let go after the act");
});

test("engine setting: the setting is read at the moment of the act, not at start", async () => {
	const dir = scratch();
	write(dir, { engine: "node" });
	const sent = [];
	const act = realAct({ report: { act: () => {} }, engineDir: dir, processes: async () => [{ pid: 9, startKey: "1", command: "x" }], kill: (p, s) => sent.push(`${s} ${p}`), alive: () => true });
	assert.deepEqual(await act({ act: "pause", pid: 9, startKey: "1", command: "x", rule: "r" }), { paused: true });
	await setEngine(dir, "rust");
	assert.deepEqual(await act({ act: "resume", pid: 9, startKey: "1", command: "x", rule: "r" }), {});
	assert.deepEqual(sent, ["SIGSTOP 9"]);
});

test("engine setting: two engines never act at once, also while the setting changes", async () => {
	const dir = scratch();
	write(dir, { engine: "node" });
	let inside = 0;
	let worst = 0;
	const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
	const body = (name) => async () => {
		inside++;
		worst = Math.max(worst, inside);
		await sleep(30);
		inside--;
		return name;
	};
	// The rust side of the protocol is the same lease, taken by another holder: here the same process stands in for it.
	const first = withEngineLease(dir, "node", body("node-1"));
	const second = withEngineLease(dir, "node", body("node-2"));
	const switching = setEngine(dir, "rust");
	const third = withEngineLease(dir, "rust", body("rust-1"));
	const results = await Promise.all([first, second, switching, third]);
	assert.equal(worst, 1, "never two acts inside at once");
	assert.equal(readEngine(dir), "rust");
	// Whichever act took the lease after the switch read the new setting: node acts that came later are refused.
	assert.equal(results[3], "rust-1");
	assert.ok(results.slice(0, 2).every((r) => r === "node-1" || r === "node-2" || r.refused));
});

test("engine setting: a lease held by a process that is gone is dropped; one held by a live process makes the act wait, then refuse", async () => {
	const dir = scratch();
	write(dir, { engine: "node" });
	writeFileSync(join(dir, LEASE_FILE), "999999999\n");
	assert.equal(await withEngineLease(dir, "node", () => "ran"), "ran");
	writeFileSync(join(dir, LEASE_FILE), `${process.ppid}\n`);
	const r = await withEngineLease(dir, "node", () => "ran", { waitMs: 60 });
	assert.deepEqual(r, { refused: true, why: "another act holds the lease" });
});

test("engine switch keeps the settings, the logs, the day in progress and the alert hour", async () => {
	const dir = scratch();
	const settings = { boards: [{ db: "/b/x.db", worktrees: "/b/wt" }], autoUpdate: true, ownerCommands: [["/bin/ask"]] };
	write(dir, settings);
	const kept = { "engine.log": "line\n", "ended-day.json": '[["a",1]]', "alert-hour": "9\n", "cache.json": "{}", "rules.json": '{"x":1}' };
	for (const [name, text] of Object.entries(kept)) writeFileSync(join(dir, name), text);
	mkdirSync(join(dir, "logs"));
	writeFileSync(join(dir, "logs", "a.log"), "x");
	for (const to of ["rust", "node", "rust"]) await setEngine(dir, to);
	assert.deepEqual(JSON.parse(readFileSync(join(dir, "settings.json"), "utf8")), { ...settings, engine: "rust" });
	for (const [name, text] of Object.entries(kept)) assert.equal(readFileSync(join(dir, name), "utf8"), text, name);
	assert.equal(readFileSync(join(dir, "logs", "a.log"), "utf8"), "x");
	assert.deepEqual(readdirSync(dir).sort(), [...Object.keys(kept), "logs", "settings.json"].sort(), "no stray file is left, the lease and the temporary file go");
});

test("engine switch: a settings file that is not JSON is never overwritten", async () => {
	const dir = scratch();
	writeFileSync(join(dir, "settings.json"), "{ not json");
	await assert.rejects(setEngine(dir, "rust"), /not JSON/);
	assert.equal(readFileSync(join(dir, "settings.json"), "utf8"), "{ not json");
	await assert.rejects(setEngine(dir, "both"), /node or rust/);
});

test("the engine command shows and sets the setting", () => {
	const home = scratch();
	const run = (...args) => spawnSync(process.execPath, [BIN, "engine", ...args], { encoding: "utf8", env: { ...process.env, HOME: home } });
	assert.equal(run().stdout, "node\n");
	assert.equal(run("rust").stdout, "rust\n");
	assert.equal(run().stdout, "rust\n");
	assert.equal(run("node").stdout, "node\n");
	const bad = run("both");
	assert.equal(bad.status, 64);
	assert.match(bad.stderr, /node, rust or nothing/);
});

test("the Node and the Rust engine follow one protocol: the same lease file, the same stale age and the same setting", () => {
	const rust = readFileSync(fileURLToPath(new URL("../rust/src/engineswitch.rs", import.meta.url)), "utf8");
	assert.ok(rust.includes(`pub const LEASE_FILE: &str = "${LEASE_FILE}";`), "the lease file name");
	assert.ok(rust.includes(`Duration::from_secs(${LEASE_STALE_MS / 1000})`) || rust.includes(`Duration::from_secs(${LEASE_STALE_MS / 60_000} * 60)`), "the stale age");
	assert.ok(rust.includes('Some("rust") => Engine::Rust'), "rust only when the setting says rust exactly");
});
