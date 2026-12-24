// The hourly canary self-test: three canaries (a folder with unsaved work, a folder in use, a process with a live
// owner) go through a real slow pass; one canary line follows each run; a lost canary alerts and stops removals.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { openCache } from "../src/cache.mjs";
import { CANARY_EVERY_MS, createCanary, haltFile, isHalted, resume } from "../src/canary.mjs";
import { isAlive } from "../src/proc.mjs";
import { slowPass } from "../src/slow.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));

function setup(opts = {}) {
	const dir = mkdtempSync(join(tmpdir(), "canary-"));
	const lines = [];
	const alerts = [];
	let t = 0;
	const canary = createCanary({ dir, now: () => t, log: (o) => lines.push(o), notify: async (n) => (alerts.push(n), true), ...opts });
	return { dir, lines, alerts, canary, later: (ms) => (t += ms), cache: openCache(dir) };
}

const canaryLines = (lines) => lines.filter((l) => l.canary).map((l) => l.canary);

test("canary-survive: the three canaries go through a real slow pass, survive, one line is logged, and they are removed", async () => {
	const { dir, lines, alerts, canary, later, cache } = setup();
	assert.equal(canary.tick(), true, "the first tick plants");
	const planted = canary.planted();
	assert.equal(planted.length, 3);
	const pid = planted.find((c) => c.name === "process").pid;
	assert.equal(isAlive(pid), true);
	assert.equal(canary.tick(), false, "no second plant while one waits for its run");

	const { goes, candidates } = await slowPass({ finders: [canary.finder], cache });
	assert.equal(candidates, 2);
	assert.deepEqual(goes, []);
	await canary.afterRun(goes);

	assert.deepEqual(canaryLines(lines), [{ planted: 3, survived: 3, lost: [] }]);
	assert.deepEqual(alerts, []);
	assert.equal(isHalted(dir), false);
	assert.equal(existsSync(join(dir, "canary")), false, "its own canaries are removed");
	await new Promise((r) => setTimeout(r, 200));
	assert.equal(isAlive(pid), false, "the canary process is ended");
	assert.deepEqual(cache.data.verdicts, {}, "no canary verdict stays in the cache");

	// The next plant comes one hour after the last.
	later(CANARY_EVERY_MS - 1);
	assert.equal(canary.tick(), false);
	later(1);
	assert.equal(canary.tick(), true);
	canary.stop();
});

test("canary-open-file-guard: a pass that cannot see open files would remove the in-use canary, which counts as lost", async () => {
	const { dir, lines, alerts, canary, cache } = setup();
	canary.tick();
	// The planted-bad run: the open-file guard sees nothing open, so the in-use folder goes.
	const { goes } = await slowPass({ finders: [canary.finder], cache, openFiles: async () => [] });
	assert.deepEqual(goes.map((i) => i.path.split("/").pop()), ["in-use"]);
	await canary.afterRun(goes);
	assert.deepEqual(canaryLines(lines), [{ planted: 3, survived: 2, lost: ["in-use"] }]);
	assert.equal(alerts.length, 1);
	assert.match(alerts[0].body, /in-use/);
	assert.equal(isHalted(dir), true);
	assert.equal(canary.halted(), true);
});

test("canary-lost: a canary gone after the run is lost; removals stop until a person runs resume", async () => {
	const { dir, lines, alerts, canary, cache } = setup();
	canary.tick();
	const [unsaved, , proc] = canary.planted();
	const { goes } = await slowPass({ finders: [canary.finder], cache });
	// Something removed the unsaved work and ended the owned process.
	rmSync(unsaved.path, { recursive: true });
	process.kill(proc.pid, "SIGKILL");
	await new Promise((r) => setTimeout(r, 200));
	await canary.afterRun(goes);
	assert.deepEqual(canaryLines(lines), [{ planted: 3, survived: 1, lost: ["unsaved", "process"] }]);
	assert.equal(alerts.length, 1);
	assert.ok(existsSync(haltFile(dir)));
	assert.equal(canary.halted(), true);

	// The halt stays across a restart of the engine; resume lifts it.
	assert.equal(createCanary({ dir, notify: async () => true }).halted(), true);
	const home = mkdtempSync(join(tmpdir(), "home-"));
	const settings = join(home, ".swarmjanitor");
	resume(dir);
	assert.equal(canary.halted(), false);
	mkdirSync(settings);
	writeFileSync(haltFile(settings), "");
	const r = spawnSync(process.execPath, [BIN, "resume"], { encoding: "utf8", env: { ...process.env, HOME: home } });
	assert.equal(r.status, 0, r.stderr);
	assert.equal(existsSync(haltFile(settings)), false);
});

test("canary-restart: canaries left by an engine that died are removed at the next plant", async () => {
	const { dir, canary } = setup();
	canary.tick();
	const first = canary.planted()[0].path;
	// The engine died: its canaries stay on disk (its process is ended here by hand).
	process.kill(canary.planted()[2].pid, "SIGKILL");
	const again = createCanary({ dir, notify: async () => true });
	again.tick();
	assert.equal(existsSync(first), false);
	assert.equal(readdirSync(join(dir, "canary")).length, 1);
	again.stop();
	assert.equal(existsSync(join(dir, "canary")), false);
});

test("canary-remembered: a start within the hour after the last plant plants nothing until the hour is over", () => {
	const s = setup({ lastAt: -10 * 60_000 });
	assert.equal(s.canary.tick(), false);
	s.later(CANARY_EVERY_MS - 10 * 60_000 - 1);
	assert.equal(s.canary.tick(), false);
	s.later(1);
	assert.equal(s.canary.tick(), true);
	s.canary.stop();
});

test("canary-retest-clears: on new code the self-test plants at once, even while halted, and a clean run lifts the halt", async () => {
	const s = setup({ retest: true, lastAt: -10 * 60_000 });
	writeFileSync(haltFile(s.dir), "earlier Canary lost: in-use.\n");
	assert.equal(s.canary.tick(), true, "the retest plants at once, inside the hour and while halted");
	const { goes } = await slowPass({ finders: [s.canary.finder], cache: s.cache });
	await s.canary.afterRun(goes);
	assert.deepEqual(canaryLines(s.lines), [{ planted: 3, survived: 3, lost: [], cleared: "earlier Canary lost: in-use." }]);
	assert.equal(isHalted(s.dir), false, "the halt is lifted with no hand step");
	assert.deepEqual(s.alerts, []);
	// The retest is one run: the next plant waits for its hour again.
	assert.equal(s.canary.tick(), false);
});

test("canary-retest-lost: a canary lost in the self-test on new code keeps the halt, and the halt names that code", async () => {
	const s = setup({ retest: true, commit: "bbb2" });
	writeFileSync(haltFile(s.dir), "earlier\n");
	assert.equal(s.canary.tick(), true);
	const { goes } = await slowPass({ finders: [s.canary.finder], cache: s.cache, openFiles: async () => [] });
	await s.canary.afterRun(goes);
	assert.deepEqual(canaryLines(s.lines), [{ planted: 3, survived: 2, lost: ["in-use"] }]);
	assert.equal(isHalted(s.dir), true);
	assert.match(readFileSync(haltFile(s.dir), "utf8"), / on bbb2 Canary lost: in-use\./);
	assert.equal(s.alerts.length, 1);
	// Still halted, and no retest left: no plant until a person runs resume.
	s.later(CANARY_EVERY_MS);
	assert.equal(s.canary.tick(), false);
});

test("canary-judge-keeps-unsaved: the unsaved canary is a real checkout kept only by the judge's saved-work check, and the process canary has a test shape", async () => {
	const { canary, cache } = setup();
	canary.tick();
	const [unsaved, inUse, proc] = canary.planted();
	// Nothing is seen open, so only the saved-work check stands between the unsaved folder and removal.
	const none = async () => [];
	const { goes, candidates } = await slowPass({ finders: [canary.finder], cache, openFiles: none });
	assert.equal(candidates, 2);
	assert.deepEqual(goes.map((i) => i.path), [inUse.path], "the judge's check keeps the unsaved folder");
	const items = await canary.finder();
	assert.equal(items.length, 2);
	assert.match(String(await items.find((i) => i.path === unsaved.path).check()), /local changes|untracked/);
	// Once its work is saved the check lets it go: nothing else of the canary's keeps it.
	const git = (...a) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-C", unsaved.path, ...a], { encoding: "utf8" });
	assert.equal(git("add", "-A").status, 0);
	assert.equal(git("commit", "-q", "-m", "more").status, 0);
	assert.equal(git("update-ref", "refs/remotes/origin/main", "HEAD").status, 0);
	const saved = await slowPass({ finders: [canary.finder], cache: setup().cache, openFiles: none });
	assert.deepEqual(saved.goes.map((i) => i.path).sort(), [inUse.path, unsaved.path].sort());
	const { testShaped } = await import("../src/rules/orphan-test-run.mjs");
	const command = spawnSync("ps", ["-o", "command=", "-p", String(proc.pid)], { encoding: "utf8" }).stdout.trim();
	assert.equal(testShaped(command), true, command);
	canary.stop();
});
