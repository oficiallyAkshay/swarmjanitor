// What no rule ever touches: the folders no rule reaches (in code), and the protected list of processes (in the rules
// config: the shipped list, and the apps the user adds in rules.json, read again when it changes).

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, utimesSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { DEFAULT_PROTECTED, neverReached, protectedBy } from "../src/protected.mjs";
import { createRegistry, folderFinders, loadRules, processPass, rulesFile } from "../src/rules.mjs";
import { slowPass } from "../src/slow.mjs";

const MIN = 60_000;

// A rule that would take every folder it is handed, at once: only the never-reached list can keep one.
const GREEDY_FOLDER_RULE = `
export default {
	name: "take-all",
	about: "every folder it is handed",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find({ paths }) {
		return paths.map((path) => ({ path }));
	},
	idle() {
		return null;
	},
};
`;

// A rule that would end every process it sees, at once: only the protected list can keep one.
const GREEDY_PROCESS_RULE = `
export default {
	name: "end-all",
	about: "every process",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "end",
	on: true,
	marks: {},
	find({ processes }) {
		return processes;
	},
	idle() {
		return null;
	},
};
`;

function rulesDir(files) {
	const dir = mkdtempSync(join(tmpdir(), "rules-"));
	for (const [name, text] of Object.entries(files)) writeFileSync(join(dir, name), text);
	return dir;
}

async function registryWith(files, settings = rulesFile(mkdtempSync(join(tmpdir(), "settings-")))) {
	const registry = createRegistry({ dir: rulesDir(files), settings, taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	return { registry, settings };
}

test("never-reached: an item planted in Downloads, the Trash, a browser profile, app data and Claude session history stays", async () => {
	const home = homedir();
	const planted = {
		Downloads: join(home, "Downloads/report-draft"),
		"the Trash": join(home, ".Trash/old-notes"),
		"a browser profile": join(home, "Library/Application Support/Google/Chrome/Profile 1"),
		"app data": join(home, "Library/Application Support/SomeEditor/state"),
		"app data (containers)": join(home, "Library/Containers/com.example.notes/Data"),
		"Claude session history": join(home, ".claude/projects/-work-demo"),
	};
	for (const p of Object.values(planted)) mkdirSync(p, { recursive: true });
	writeFileSync(join(home, ".claude/history.jsonl"), "{}\n");
	const old = new Date(Date.now() - 30 * 24 * 60 * MIN);
	const free = join(home, "scratch/leftover");
	mkdirSync(free, { recursive: true });
	const paths = [...Object.values(planted), join(home, ".claude/history.jsonl"), free, join(home, "Library"), home];
	for (const p of paths) utimesSync(p, old, old);
	const { registry } = await registryWith({ "take-all.mjs": GREEDY_FOLDER_RULE });
	try {
		const settings = mkdtempSync(join(tmpdir(), "settings-"));
		const view = registry.current();
		const look = () => ({ cwds: [], openPaths: [], procs: [] });
		const r = await slowPass({ finders: folderFinders(view, { ctx: { paths }, look }), cache: openCache(settings), openFiles: async () => [] });
		assert.equal(r.candidates, paths.length);
		// Only the free folder goes; every planted item, and a folder that holds one, stays.
		assert.deepEqual(
			r.goes.map((g) => g.path),
			[free],
		);
		for (const [name, p] of Object.entries(planted)) {
			const v = await judge("take-all", { path: p, now: Date.now() });
			assert.match(v.keep ?? "", /^no rule reaches /, name);
		}
		assert.equal((await judge("take-all", { path: home, now: Date.now() })).keep.startsWith("no rule reaches"), true);
	} finally {
		useRules(null);
	}
});

test("never-reached: by shape, a path inside, a path that holds one, another volume's Trash, and a path that only looks alike", () => {
	const home = "/Users/someone";
	assert.equal(neverReached(`${home}/Downloads`, { home }), "Downloads");
	assert.equal(neverReached(`${home}/downloads/x`, { home }), "Downloads");
	assert.equal(neverReached(`${home}/Library/Application Support/Firefox/Profiles/a.default`, { home }), "a browser profile");
	assert.equal(neverReached(`${home}/Library/Safari`, { home }), "a browser profile");
	assert.equal(neverReached(`${home}/Library/Group Containers/group.example`, { home }), "app data");
	assert.equal(neverReached("/Volumes/Backup/.Trashes/501/x", { home }), "the Trash");
	assert.equal(neverReached(`${home}/.claude/projects`, { home }), "Claude session history");
	assert.equal(neverReached(`${home}/elsewhere/.claude/projects`, { home, env: { CLAUDE_CONFIG_DIR: `${home}/elsewhere/.claude` } }), "Claude session history");
	assert.notEqual(neverReached(`${home}/Library`, { home }), null, "a folder that holds app data");
	assert.notEqual(neverReached("/", { home }), null);
	assert.equal(neverReached(`${home}/Downloads-old`, { home }), null);
	assert.equal(neverReached(`${home}/Library/Caches/ms-playwright/chromium-1`, { home }), null);
	assert.equal(neverReached(`${home}/.claude/plugins/cache`, { home }), null);
	assert.equal(neverReached("/private/tmp/pw-profile", { home }), null);
});

test("protected-list: the shipped list holds the owner's apps, open sessions and the Outcome Factory engine", () => {
	assert.deepEqual(
		DEFAULT_PROTECTED.map((e) => e.name),
		["apps", "open sessions", "Outcome Factory engine"],
	);
	const procs = [
		{ pid: 10, ppid: 1, command: "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus" },
		{ pid: 11, ppid: 1, command: "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal" },
		{ pid: 12, ppid: 1, command: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/p" },
		{ pid: 20, ppid: 11, command: "/opt/tools/bin/claude --resume" },
		{ pid: 21, ppid: 20, command: "/usr/bin/node /work/run-tests.mjs" },
		{ pid: 22, ppid: 1, command: "node /usr/local/lib/node_modules/@anthropic-ai/claude-code/bin/claude -p" },
		{ pid: 30, ppid: 1, command: "/usr/local/bin/node --disable-warning=ExperimentalWarning /Users/someone/Library/Application Support/Outcome Factory/engine/1.0.0/src/job-process.mjs" },
		{ pid: 31, ppid: 30, command: "/bin/zsh -c npm test" },
		{ pid: 40, ppid: 11, command: "/bin/zsh -l" },
		{ pid: 41, ppid: 1, command: "/opt/Chromium.app/Contents/MacOS/Chromium --headless --user-data-dir=/tmp/x" },
	];
	const by = (pid) => protectedBy(procs.find((p) => p.pid === pid), procs, DEFAULT_PROTECTED, { home: "/Users/someone" });
	assert.equal(by(10), "apps");
	assert.equal(by(11), "apps");
	assert.equal(by(12), null, "a browser a tool started headless is not an app the owner opened");
	assert.equal(by(20), "open sessions");
	assert.equal(by(21), "open sessions", "a process under an open session");
	assert.equal(by(22), "open sessions");
	assert.equal(by(30), "Outcome Factory engine");
	assert.equal(by(31), "Outcome Factory engine");
	assert.equal(by(40), null, "a shell an app started is not the app");
	assert.equal(by(41), null);
});

test("protected-list: no process rule ends or pauses a protected process, and the user adds an app in rules.json, read again live", async () => {
	const { registry, settings } = await registryWith({ "end-all.mjs": GREEDY_PROCESS_RULE });
	const now = Date.now();
	// Each is this user's: the judge never touches a process of another user.
	const uid = process.getuid();
	const processes = [
		{ pid: 10, ppid: 1, uid, started: now - 60 * MIN, command: "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus" },
		{ pid: 20, ppid: 1, uid, started: now - 60 * MIN, command: "claude" },
		{ pid: 21, ppid: 20, uid, started: now - 60 * MIN, command: "/usr/bin/node /work/run-tests.mjs" },
		{ pid: 30, ppid: 1, uid, started: now - 60 * MIN, command: "/opt/models/bin/modelserver serve" },
		{ pid: 31, ppid: 1, uid, started: now - 60 * MIN, command: "/opt/Paint Box.app/Contents/MacOS/Paint Box" },
		{ pid: 40, ppid: 1, uid, started: now - 60 * MIN, command: "/usr/bin/node /tmp/stray.mjs" },
	];
	const goes = async () => (await processPass(registry.current(), { processes, look: { launchdJobs: async () => new Set() } }))["end-all"].goes.map((g) => g.pid);
	try {
		assert.deepEqual(await goes(), [30, 31, 40]);
		const v = await judge("end-all", { ...processes[0], look: { procs: processes }, now });
		assert.equal(v.keep, "on the protected list: apps");
		writeFileSync(settings, JSON.stringify({ protected: ["modelserver", "Paint Box"] }));
		utimesSync(settings, new Date(now - 50_000), new Date(now - 50_000));
		assert.deepEqual(await goes(), [40]);
		assert.deepEqual(
			registry.current().protected.map((e) => e.name),
			["apps", "open sessions", "Outcome Factory engine", "modelserver", "Paint Box"],
		);
		// The user's file only adds: a bad entry is refused and named, and the shipped list still holds.
		writeFileSync(settings, JSON.stringify({ protected: ["", 3, "modelserver"] }));
		utimesSync(settings, new Date(now - 40_000), new Date(now - 40_000));
		assert.deepEqual(await goes(), [31, 40]);
		assert.deepEqual(
			registry.current().refused.map((r) => r.why),
			["protected entry 1 is not an app name", "protected entry 2 is not an app name"],
		);
		writeFileSync(settings, JSON.stringify({ protected: "modelserver" }));
		utimesSync(settings, new Date(now - 30_000), new Date(now - 30_000));
		assert.deepEqual(await goes(), [30, 31, 40]);
		assert.deepEqual(
			registry.current().refused.map((r) => r.why),
			["protected is not a list of app names"],
		);
	} finally {
		useRules(null);
	}
});

test("protected-list: quitting the owner's own apps is never an act, whatever the user's file says", async () => {
	const { registry, settings } = await registryWith({ "end-all.mjs": GREEDY_PROCESS_RULE });
	writeFileSync(settings, JSON.stringify({ protected: [] }));
	const processes = [{ pid: 10, ppid: 1, started: 0, command: "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus" }];
	try {
		assert.deepEqual((await processPass(registry.current(), { processes, look: { launchdJobs: async () => new Set() } }))["end-all"].goes, []);
	} finally {
		useRules(null);
	}
});

test("protected-list: a rule file may not take the name the rules config keeps for the list", async () => {
	const { rules, refused } = await loadRules(rulesDir({ "protected.mjs": GREEDY_PROCESS_RULE.replace('name: "end-all"', 'name: "protected"') }), JUDGE_KINDS);
	assert.deepEqual(rules, []);
	assert.deepEqual(refused, [{ file: "protected.mjs", why: "the rules config keeps this name for the protected list" }]);
});
