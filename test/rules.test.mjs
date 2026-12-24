// Each rule is one file: the registry loads every file in the rules folder, refuses and names one that does not fit,
// and the finders and the judge run every rule loaded, each with its own switch and marks the user's file sets live.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { runDaemon } from "../src/daemon.mjs";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { RULES_DIR, createRegistry, folderFinders, loadRules, processPass, rulesFile } from "../src/rules.mjs";
import { headlessProfile } from "../src/rules/orphan-headless-browser.mjs";
import { slowPass } from "../src/slow.mjs";

const MIN = 60_000;

// A rule for everyone, as a pull request would add it: a folder that holds a build stamp, under a root the finder
// is handed, idle once unchanged for `idleMinutes`. (A git checkout would be kept: it may hold work saved nowhere else.)
const CHECKOUT_RULE = `
import { existsSync, lstatSync, readdirSync } from "node:fs";
import { join } from "node:path";
export default {
	name: "idle-checkout",
	about: "a folder that holds a build stamp",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: { idleMinutes: 60 },
	find({ root }) {
		return readdirSync(root).map((n) => ({ path: join(root, n) })).filter((c) => existsSync(join(c.path, "build.stamp")));
	},
	idle({ path, now }, { idleMinutes }) {
		return now - lstatSync(path).mtimeMs >= idleMinutes * 60000 ? null : "changed within the idle minutes";
	},
};
`;

function rulesDir(files) {
	const dir = mkdtempSync(join(tmpdir(), "rules-"));
	for (const [name, text] of Object.entries(files)) writeFileSync(join(dir, name), text);
	return dir;
}

test("rules-load: every file loads, and one that does not fit is refused and named while the rest load", async () => {
	const dir = rulesDir({
		"idle-checkout.mjs": CHECKOUT_RULE,
		"no-idle.mjs": CHECKOUT_RULE.replace('name: "idle-checkout"', 'name: "no-idle"').replace(/\tidle\([\s\S]*?\n\t},\n/, ""),
		"throws.mjs": "throw new Error('broken on purpose');",
		"by-names.mjs": CHECKOUT_RULE.replace('name: "idle-checkout"', 'name: "by-names", names: ["a", "b"]'),
		"chrome.mjs": CHECKOUT_RULE.replace('name: "idle-checkout"', 'name: "chrome"'),
		"wrong-name.mjs": CHECKOUT_RULE,
		"bad-act.mjs": CHECKOUT_RULE.replace('name: "idle-checkout"', 'name: "bad-act"').replace('act: "remove"', 'act: "burn"'),
	});
	const { rules, refused } = await loadRules(dir, JUDGE_KINDS);
	assert.deepEqual(
		rules.map((r) => r.name),
		["idle-checkout"],
	);
	const why = Object.fromEntries(refused.map((r) => [r.file, r.why]));
	assert.equal(why["no-idle.mjs"], "no idle");
	assert.match(why["throws.mjs"], /^does not load: broken on purpose/);
	assert.equal(why["by-names.mjs"], "a rule describes a kind by its shape, never by a list of names");
	assert.equal(why["chrome.mjs"], "a kind the judge already has");
	assert.equal(why["wrong-name.mjs"], "its name is not wrong-name");
	assert.match(why["bad-act.mjs"], /^act is not one of/);
});

test("rules-shipped: every rule in the repository loads with none refused", async () => {
	const { rules, refused } = await loadRules(RULES_DIR, JUDGE_KINDS);
	assert.deepEqual(refused, []);
	assert.ok(rules.length >= 1);
});

test("rules-one-file: a new rule file is found and judged by the slow loop with no engine change", async () => {
	const root = mkdtempSync(join(tmpdir(), "code-"));
	const old = join(root, "old");
	const fresh = join(root, "fresh");
	for (const p of [old, fresh]) {
		mkdirSync(p);
		writeFileSync(join(p, "build.stamp"), "");
	}
	mkdirSync(join(root, "no-stamp"));
	const t = new Date(Date.now() - 120 * MIN);
	utimesSync(old, t, t);
	const look = { cwds: [], openPaths: [], procs: [] };
	const settings = mkdtempSync(join(tmpdir(), "settings-"));
	const registry = createRegistry({ dir: rulesDir({ "idle-checkout.mjs": CHECKOUT_RULE }), settings: rulesFile(settings), taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	try {
		const finders = folderFinders(registry.current(), { ctx: { root }, look: () => look });
		const r = await slowPass({ finders, cache: openCache(settings), openFiles: async () => [] });
		assert.equal(r.candidates, 2);
		assert.deepEqual(
			r.goes.map((g) => [g.path, g.rule]),
			[[old, "idle-checkout"]],
		);
		const v = await judge("idle-checkout", { path: old, look, now: Date.now() });
		assert.equal(v.act, "remove");
		assert.equal((await judge("idle-checkout", { path: fresh, look, now: Date.now() })).keep, "changed within the idle minutes");
	} finally {
		useRules(null);
	}
});

test("rules-switch-and-marks: the user's file turns a rule off and sets its marks, read again when it changes", async () => {
	const root = mkdtempSync(join(tmpdir(), "code-"));
	const item = join(root, "c");
	mkdirSync(item);
	writeFileSync(join(item, "build.stamp"), "");
	const t = new Date(Date.now() - 120 * MIN);
	utimesSync(item, t, t);
	const settings = rulesFile(mkdtempSync(join(tmpdir(), "settings-")));
	const lines = [];
	const registry = createRegistry({ dir: rulesDir({ "idle-checkout.mjs": CHECKOUT_RULE }), settings, taken: JUDGE_KINDS, log: (o) => lines.push(o) });
	await registry.load();
	useRules(() => registry.current());
	const ask = () => judge("idle-checkout", { path: item, look: { cwds: [], openPaths: [], procs: [] }, now: Date.now() });
	const write = (o, ago) => {
		writeFileSync(settings, typeof o === "string" ? o : JSON.stringify(o));
		// A stamp the file has not had yet, so each write counts as a change.
		const at = new Date(Date.now() - ago * 1000);
		utimesSync(settings, at, at);
	};
	try {
		assert.equal((await ask()).act, "remove");
		write({ "idle-checkout": { on: false } }, 50);
		assert.equal((await ask()).keep, "its rule is off");
		write({ "idle-checkout": { marks: { idleMinutes: 180 } } }, 40);
		assert.equal((await ask()).keep, "changed within the idle minutes");
		assert.equal(registry.current().rules.get("idle-checkout").marks.idleMinutes, 180);
		// A broken file is named, and the last good settings hold.
		write("{ not json", 30);
		assert.equal((await ask()).keep, "changed within the idle minutes");
		assert.ok(registry.current().refused.some((r) => r.file === "rules.json" && /^not read, the last good settings hold/.test(r.why)));
		// Parts that fit no rule, mark or type are named; the parts that fit still count.
		write({ "idle-checkout": { on: "no", marks: { idleMinutes: "1", color: 3 } }, ghost: { on: false } }, 20);
		const why = registry.current().refused.map((r) => r.why);
		assert.deepEqual(why.sort(), ["idle-checkout has no mark color", "idle-checkout.marks.idleMinutes is not a number", "idle-checkout.on is not true or false", "no rule named ghost"]);
		assert.equal((await ask()).act, "remove");
		assert.ok(lines.some((l) => l.rules?.refused?.length));
	} finally {
		useRules(null);
	}
});

test("orphan-headless-browser: the main process of a headless browser with a temporary profile, by shape", () => {
	const roots = ["/private/var/folders", "/tmp"];
	const chrome = "/Applications/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing";
	assert.equal(headlessProfile(`${chrome} --headless=new --user-data-dir=/tmp/pw-1 about:blank`, roots), "/tmp/pw-1");
	assert.equal(headlessProfile(`/x/chrome-headless-shell --headless --user-data-dir="/private/var/folders/ab/T/p 1"`, roots), "/private/var/folders/ab/T/p 1");
	// Not headless, a helper, a profile outside the temp folders, another program: not this shape.
	assert.equal(headlessProfile(`${chrome} --user-data-dir=/tmp/pw-1`, roots), null);
	assert.equal(headlessProfile(`${chrome} --type=renderer --headless --user-data-dir=/tmp/pw-1`, roots), null);
	assert.equal(headlessProfile(`${chrome} --headless --user-data-dir=/Users/bob/profile`, roots), null);
	assert.equal(headlessProfile("/usr/bin/node --headless --user-data-dir=/tmp/x", roots), null);
});

test("orphan-headless-browser: the fast loop ends one whose parent is gone, and keeps a young one or one with a parent", async () => {
	const registry = createRegistry({ taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	try {
		const now = Date.now();
		const cmd = (p) => `/opt/Chromium.app/Contents/MacOS/Chromium --headless --user-data-dir=/tmp/${p}`;
		const uid = process.getuid();
		const processes = [
			{ pid: 500, ppid: 1, uid, started: now - 60 * MIN, command: cmd("orphan") },
			{ pid: 501, ppid: 1, uid, started: now - MIN, command: cmd("young") },
			{ pid: 502, ppid: 400, uid, started: now - 60 * MIN, command: cmd("owned") },
			{ pid: 400, ppid: 1, uid, started: now - 60 * MIN, command: "/usr/bin/node runner.js" },
			{ pid: 503, ppid: 999, uid, started: now - 60 * MIN, command: cmd("parent-gone") },
		];
		const r = (await processPass(registry.current(), { processes, look: { launchdJobs: async () => new Set() }, ctx: { tempRoots: ["/tmp"] } }))["orphan-headless-browser"];
		assert.equal(r.candidates, 4);
		assert.deepEqual(
			r.goes.map((g) => [g.pid, g.act]),
			[
				[500, "end"],
				[503, "end"],
			],
		);
	} finally {
		useRules(null);
	}
});

test("rules-engine-keeps-running: a rule that does not load is named in the log, and the engine runs the rest", async () => {
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	const lines = [];
	const saved = process.env.SWARMJANITOR_PROBE;
	process.env.SWARMJANITOR_PROBE = join(dir, "none");
	const guards = { tick() {}, deletesPaused: () => false, fseventsd: () => ({ mb: null }), settled: async () => {} };
	const rules = rulesDir({ "idle-checkout.mjs": CHECKOUT_RULE, "broken.mjs": "export default {" });
	const running = runDaemon({ dir, rulesDir: rules, log: (o) => lines.push(o), guards });
	try {
		const end = Date.now() + 20_000;
		while (!lines.some((l) => l.loop === "fast" && l.rules) && !lines.some((l) => l.stop) && Date.now() < end) await new Promise((r) => setTimeout(r, 50));
	} finally {
		process.emit("SIGTERM");
		if (saved === undefined) delete process.env.SWARMJANITOR_PROBE;
		else process.env.SWARMJANITOR_PROBE = saved;
	}
	assert.equal(await running, 0, JSON.stringify(lines));
	const loaded = lines.find((l) => l.rules?.on);
	assert.deepEqual(loaded.rules.on, ["idle-checkout"]);
	assert.equal(loaded.rules.refused[0].file, "broken.mjs");
	assert.match(loaded.rules.refused[0].why, /^does not load/);
	assert.ok(lines.some((l) => l.loop === "fast" && l.rules), JSON.stringify(lines));
});
