// The restart test of the engine-memory group: its own file keeps its own time cap (see engine-memory.test.mjs).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { closeSync, mkdirSync, mkdtempSync, openSync, statSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { BUDGET_MB, CHILD } from "./_lib/engine-memory.mjs";

const KEPT = 100_000;
const PLANTED = 45_000;
const RULES = 15;

test("engine-memory-restart: an engine that starts on a 12 MB cache of 100,000 verdicts walks 45,000 planted candidates within its memory budget", { timeout: 150_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "kept-"));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	// A folder name long enough that the cache file holds 12 MB whatever the length of this machine's temporary folder.
	const tail = "-".padEnd(Math.max(1, 105 - (root.length + 17)), "x");
	// The cache an earlier engine left: a keep for a recent change for most folders, a whole verdict for one in 10, each
	// of them asked again by this walk (the time is up, the print differs). The folders past PLANTED are gone.
	const fd = openSync(join(dir, "cache.json"), "w");
	const keep = { keep: "no owner is known, and it changed since the last restart and within the idle days", question: 7 };
	writeSync(fd, `{"format":3,"records":{},"seen":{},"short":{},"mentions":{},"keeps":[${JSON.stringify({ look: "an-older-look", rule: "no-rule-folder", verdict: keep })}],"verdicts":{`);
	for (let i = 0; i < KEPT; i++) {
		const path = join(root, `desk-test-${String(i).padStart(6, "0")}${tail}`);
		if (i < PLANTED) mkdirSync(path);
		const verdict = i % 10 ? [0, 1_700_000_000_000 + i] : { print: `${i}:1:2`, keep: "a git checkout with no remote", question: 4, at: 1_700_000_000_000 };
		writeSync(fd, `${i ? "," : ""}${JSON.stringify(path)}:${JSON.stringify(verdict)}`);
	}
	writeSync(fd, "}}");
	closeSync(fd);
	const cacheMb = statSync(join(dir, "cache.json")).size / 2 ** 20;
	// Each planted rule finds its own 3,000 of the planted folders.
	const rulesDir = mkdtempSync(join(tmpdir(), "rules-"));
	const each = PLANTED / RULES;
	for (let r = 0; r < RULES; r++) {
		const find = `async find() { return Array.from({ length: ${each} }, (_, i) => ({ path: ${JSON.stringify(`${root}/desk-test-`)} + String(${r * each} + i).padStart(6, "0") + ${JSON.stringify(tail)} })); }`;
		writeFileSync(join(rulesDir, `planted-${String(r).padStart(2, "0")}.mjs`), `export default { name: "planted-${r}", about: "planted folders", subject: "folder", owner: "session", rebuildable: false, act: "remove", on: true, marks: {}, ${find}, idle: () => null };\n`);
	}
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, rulesDir], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	let peak = 0;
	const watch = setInterval(() => execFile("/bin/ps", ["-o", "rss=", "-p", String(child.pid)], (_, out) => (peak = Math.max(peak, Number.parseInt(out, 10) / 1024 || 0))), 200);
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	const lines = [];
	let walk;
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			if (o.stop || (walk = o.loop === "slow" ? o : undefined)) break;
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	await exited;
	const start = lines.find((o) => o.self)?.self.rssMb;
	t.diagnostic(`cache ${cacheMb.toFixed(1)} MB; resident memory ${start} MB at the start, peak ${Math.round(peak)} MB; the walk of ${walk?.candidates} candidates (${walk?.checked} asked) took ${walk?.ms} ms`);
	assert.equal(lines.find((o) => o.stop), undefined);
	assert.ok(cacheMb >= 11, `the cache is ${cacheMb} MB`);
	assert.ok(walk.candidates >= PLANTED && !walk.stopped && !walk.error, JSON.stringify(walk));
	assert.ok(peak > 0 && peak <= BUDGET_MB, `resident memory reached ${Math.round(peak)} MB, over the budget of ${BUDGET_MB} MB`);
});
