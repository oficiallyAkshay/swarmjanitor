// `swarmjanitor setup`, `retire` and `update` against a made-up home folder: every file and job they write or remove,
// and a second run that changes nothing. launchctl, npm (retire only), git and the app quitter are fakes; nothing reaches the Mac.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { jobPlist, rustJobPlist } from "../src/platform/darwin.mjs";
import { claudeSettingsPath, hookCommand, keptPath, refreshEngineJob, refreshUpdateJob, retire, rustBuildCommand, setup, update, WALK_HOLD_MS } from "../src/setup.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const dry = () => null;
const NODE = "/opt/made-up/bin/node";
const SCRIPT = "/opt/made-up/swarmjanitor/bin/swarmjanitor.mjs";
const OLD_HOOK = "[ -x '/opt/old/node' ] && [ -f '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' ] && '/opt/old/node' '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' session-start; exit 0";
const OLD_END_HOOK = "[ -x '/opt/old/node' ] && [ -f '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' ] && '/opt/old/node' '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' session-end; exit 0";
const OTHER_HOOK = { type: "command", command: "/opt/made-up/other-tool --hook" };

const newHome = () => mkdtempSync(join(tmpdir(), "home-"));
const write = (file, text) => {
	mkdirSync(join(file, ".."), { recursive: true });
	writeFileSync(file, typeof text === "string" ? text : `${JSON.stringify(text, null, 2)}\n`);
};
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const agents = (home, label) => join(home, "Library", "LaunchAgents", `${label}.plist`);

/** Every file, folder and link under `root`, with its bytes. */
function snapshot(root) {
	const out = {};
	const walk = (dir) => {
		for (const name of readdirSync(dir)) {
			const p = join(dir, name);
			const st = lstatSync(p);
			if (st.isSymbolicLink()) out[p] = `link ${readlinkSync(p)}`;
			else if (st.isDirectory()) {
				out[p] = "folder";
				walk(p);
			} else out[p] = readFileSync(p, "utf8");
		}
	};
	walk(root);
	return out;
}

/** A launchctl that keeps the loaded labels in a set and records each call. */
function fakeLaunchctl(loaded = new Set()) {
	const calls = [];
	const launchctl = (args) => {
		calls.push(args.join(" "));
		const [verb, target] = args;
		const label = verb === "bootstrap" ? basename(args[2], ".plist") : target.split("/").pop();
		if (verb === "print" || verb === "bootout") {
			if (!loaded.has(label)) throw new Error("not loaded");
			if (verb === "bootout") loaded.delete(label);
		} else if (verb === "bootstrap") loaded.add(label);
	};
	return { launchctl, loaded, calls, uid: 501 };
}

/** A home with the old tools' settings and an earlier settings.json of this tool, and a folder of apps. */
function oldWorld() {
	const home = newHome();
	write(join(home, ".virama", "config.json"), { highMark: 85, onHot: ["/opt/made-up/hot.sh"], onCold: ["/opt/made-up/cold.sh", "x"], scriptTimeoutSec: 30, metrics: true });
	write(join(home, ".trash-panda", "settings.json"), { preview: true, lowMarkPct: 15 });
	write(join(home, ".swarmjanitor", "settings.json"), { boards: [{ db: "/opt/b/db.json", worktrees: "/opt/b/wt" }] });
	write(claudeSettingsPath(home), { model: "made-up", hooks: { SessionStart: [{ matcher: "startup", hooks: [{ type: "command", command: OLD_HOOK }] }], Stop: [{ hooks: [OTHER_HOOK] }] } });
	const apps = join(home, "Applications");
	write(join(apps, "Swarm Janitor.app", "Contents", "MacOS", "Swarm Janitor"), "app");
	return { home, apps };
}

test("setup-moves-and-installs: old settings copied, scripts and metrics carried, jobs loaded, hook and auto-update on", async () => {
	const { home, apps } = oldWorld();
	const before = snapshot(home);
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(r.problems, []);
	const dir = join(home, ".swarmjanitor");

	// The old settings, byte for byte, and the old files left where they were.
	assert.equal(readFileSync(keptPath(home, "virama", "config.json"), "utf8"), before[join(home, ".virama", "config.json")]);
	assert.equal(readFileSync(keptPath(home, "trash-panda", "settings.json"), "utf8"), before[join(home, ".trash-panda", "settings.json")]);
	assert.ok(existsSync(join(home, ".virama", "config.json")));
	assert.deepEqual(json(join(dir, "hooks.json")), { onHot: ["/opt/made-up/hot.sh"], onCold: ["/opt/made-up/cold.sh", "x"], scriptTimeoutSec: 30 });
	assert.equal(readFileSync(join(dir, "metrics"), "utf8").trim(), "on");
	assert.deepEqual(json(join(dir, "settings.json")), { boards: [{ db: "/opt/b/db.json", worktrees: "/opt/b/wt" }], autoUpdate: true });

	// The three jobs: written, and loaded.
	assert.equal(readFileSync(agents(home, "io.github.swarmjanitor.engine"), "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir }));
	assert.equal(readFileSync(agents(home, "io.github.swarmjanitor.update"), "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }));
	assert.match(readFileSync(agents(home, "io.github.swarmjanitor.app"), "utf8"), /Swarm Janitor\.app/);
	assert.deepEqual([...ctl.loaded].sort(), ["io.github.swarmjanitor.app", "io.github.swarmjanitor.engine", "io.github.swarmjanitor.update"]);

	// The session-end hook beside the hooks already there; nothing else in Claude's settings changes.
	const claude = json(claudeSettingsPath(home));
	assert.deepEqual(claude.hooks.SessionEnd, [{ hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }]);
	assert.equal(claude.model, "made-up");
	assert.deepEqual(claude.hooks.Stop, [{ hooks: [OTHER_HOOK] }]);
	assert.equal(claude.hooks.SessionStart[0].hooks[0].command, OLD_HOOK);

	// Every file it wrote, and no other.
	const after = snapshot(home);
	const files = Object.keys(after).filter((p) => !(p in before) && after[p] !== "folder").map((p) => p.slice(home.length + 1)).sort();
	assert.deepEqual(files, [
		".swarmjanitor/hooks.json",
		".swarmjanitor/metrics",
		".swarmjanitor/old/trash-panda/settings.json",
		".swarmjanitor/old/virama/config.json",
		"Library/LaunchAgents/io.github.swarmjanitor.app.plist",
		"Library/LaunchAgents/io.github.swarmjanitor.engine.plist",
		"Library/LaunchAgents/io.github.swarmjanitor.update.plist",
	]);

	// A second run changes nothing and loads nothing again.
	ctl.calls.length = 0;
	const again = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(snapshot(home), after);
	assert.equal(ctl.calls.filter((c) => !c.startsWith("print")).length, 0);
});

test("setup-new-node: a moved node replaces this tool's hook and reloads the jobs; a hooks.json of its own stays", async () => {
	const { home, apps } = oldWorld();
	write(join(home, ".swarmjanitor", "hooks.json"), { onHot: ["/opt/mine.sh"] });
	const ctl = fakeLaunchctl();
	await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	const r = await setup({ home, nodePath: "/opt/new/node", scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(r.changes, ["loaded the job io.github.swarmjanitor.engine", "loaded the job io.github.swarmjanitor.update", "installed the session-end hook in ~/.claude/settings.json"]);
	assert.deepEqual(json(claudeSettingsPath(home)).hooks.SessionEnd, [{ hooks: [{ type: "command", command: hookCommand("/opt/new/node", SCRIPT) }] }]);
	assert.deepEqual(json(join(home, ".swarmjanitor", "hooks.json")), { onHot: ["/opt/mine.sh"] });
});

test("setup-refuses-broken-files: Claude's settings or settings.json that is not JSON is named and left as it is", async () => {
	const home = newHome();
	write(claudeSettingsPath(home), "{ not json");
	write(join(home, ".swarmjanitor", "settings.json"), "[1]");
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [], ...ctl });
	assert.equal(r.problems.length, 2);
	assert.match(r.problems[0], /auto-update not turned on: .*settings\.json is not a JSON object/);
	assert.match(r.problems[1], /session hook not installed: .*not JSON/);
	assert.equal(readFileSync(claudeSettingsPath(home), "utf8"), "{ not json");
	// The jobs still load; no app, no app job.
	assert.deepEqual([...ctl.loaded].sort(), ["io.github.swarmjanitor.engine", "io.github.swarmjanitor.update"]);
});

/** A home where both old tools are installed and running, with a week of logs. */
function installedWorld() {
	const home = newHome();
	const virama = [{ at: "2026-12-15T10:00:00.000Z", action: "verdict", verdict: "hot", cause: "memory" }, { at: "2026-12-15T10:04:10.000Z", action: "verdict", verdict: "cool", cause: null }];
	write(join(home, ".virama", "log.jsonl"), `${virama.map((l) => JSON.stringify(l)).join("\n")}\n`);
	write(join(home, ".virama", "config.json"), { highMark: 85 });
	write(join(home, ".trash-panda", "removals.jsonl"), `${JSON.stringify({ at: "2026-12-16T00:00:00.000Z", kind: "worktree", bytes: 2 * 1024 ** 3 })}\n`);
	write(join(home, ".trash-panda", "history.jsonl"), `${JSON.stringify({ finishedAt: "2026-12-16T00:00:00.000Z", freeBefore: 50 * 1024 ** 3, freeAfter: 52 * 1024 ** 3 })}\n`);
	write(join(home, ".trash-panda", "history.jsonl.1"), `${JSON.stringify({ finishedAt: "2026-12-14T00:00:00.000Z", freeBefore: 40 * 1024 ** 3, freeAfter: 41 * 1024 ** 3 })}\n`);
	const jobs = ["dev.virama", "io.github.trash-panda.tick", "io.github.trash-panda.app"];
	for (const label of jobs) write(agents(home, label), `<plist>${label}</plist>`);
	write(agents(home, "io.github.swarmjanitor.engine"), "<plist>ours</plist>");
	write(claudeSettingsPath(home), {
		hooks: { SessionStart: [{ matcher: "startup", hooks: [{ type: "command", command: OLD_HOOK }] }, { hooks: [OTHER_HOOK] }], SessionEnd: [{ hooks: [{ type: "command", command: OLD_END_HOOK }] }, { hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }] },
	});
	const apps = join(home, "Applications");
	for (const app of ["Virama.app", "Trash Panda.app", "Swarm Janitor.app"]) write(join(apps, app, "Contents", "Info.plist"), app);
	mkdirSync(join(home, ".local", "bin"), { recursive: true });
	symlinkSync(join(home, ".virama", "app", "bin", "virama.mjs"), join(home, ".local", "bin", "virama"));
	const packages = new Set(["virama", "@oficiallyakshay/trash-panda", "made-up-other"]);
	const npmCalls = [];
	const npm = (args) => {
		npmCalls.push(args.join(" "));
		if (args[0] === "ls") return JSON.stringify({ dependencies: Object.fromEntries([...packages].map((p) => [p, { version: "1.0.0" }])) });
		if (args[0] === "uninstall") packages.delete(args[2]);
		return "";
	};
	const quit = [];
	const ctl = fakeLaunchctl(new Set([...jobs, "io.github.swarmjanitor.engine"]));
	return { home, apps, packages, npm, npmCalls, quit, quitApp: (id) => quit.push(id), ctl };
}

test("retire-removes-old: logs kept first, then the old jobs, hook, apps, packages and link go; a second run changes nothing", async () => {
	const w = installedWorld();
	const before = snapshot(w.home);
	const r = await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(r.problems, []);
	assert.equal(r.changes[0], "kept .virama/log.jsonl in old/virama/");

	// The logs, byte for byte, kept in ~/.swarmjanitor/old/<tool>/; the old folders stay.
	for (const [tool, name] of [["virama", "log.jsonl"], ["trash-panda", "removals.jsonl"], ["trash-panda", "history.jsonl"], ["trash-panda", "history.jsonl.1"]]) {
		assert.equal(readFileSync(keptPath(w.home, tool, name), "utf8"), before[join(w.home, `.${tool}`, name)], name);
	}
	assert.ok(existsSync(join(w.home, ".virama", "config.json")));

	// The old jobs unloaded and their files gone; this tool's job untouched.
	assert.deepEqual([...w.ctl.loaded], ["io.github.swarmjanitor.engine"]);
	for (const label of ["dev.virama", "io.github.trash-panda.tick", "io.github.trash-panda.app"]) assert.ok(!existsSync(agents(w.home, label)), label);
	assert.ok(existsSync(agents(w.home, "io.github.swarmjanitor.engine")));

	// Trash Panda's session-start and session-end hooks gone, with their groups; every other hook stays.
	assert.deepEqual(json(claudeSettingsPath(w.home)).hooks, { SessionStart: [{ hooks: [OTHER_HOOK] }], SessionEnd: [{ hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }] });

	// The old apps quit and deleted; this tool's app stays.
	assert.deepEqual(w.quit, ["io.github.virama.app", "io.github.trash-panda.app"]);
	assert.deepEqual(readdirSync(w.apps), ["Swarm Janitor.app"]);

	// The two old packages uninstalled; another package stays. Virama's link gone.
	assert.deepEqual([...w.packages], ["made-up-other"]);
	assert.ok(!existsSync(join(w.home, ".local", "bin", "virama")) && !lstatSyncSafe(join(w.home, ".local", "bin", "virama")));

	// Every file it removed, and no other.
	const now = snapshot(w.home);
	const removed = Object.keys(before).filter((p) => !(p in now)).map((p) => p.slice(w.home.length + 1)).sort();
	assert.deepEqual(removed, [
		".local/bin/virama",
		"Applications/Trash Panda.app",
		"Applications/Trash Panda.app/Contents",
		"Applications/Trash Panda.app/Contents/Info.plist",
		"Applications/Virama.app",
		"Applications/Virama.app/Contents",
		"Applications/Virama.app/Contents/Info.plist",
		"Library/LaunchAgents/dev.virama.plist",
		"Library/LaunchAgents/io.github.trash-panda.app.plist",
		"Library/LaunchAgents/io.github.trash-panda.tick.plist",
	]);

	// A second run: no change, no uninstall, no quit.
	w.npmCalls.length = 0;
	w.quit.length = 0;
	const again = await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(snapshot(w.home), now);
	assert.deepEqual(w.npmCalls, ["ls -g --depth=0 --json"]);
	assert.deepEqual(w.quit, []);
});

test("retire-local-prefix: old packages installed under ~/.local are uninstalled there, once each", async () => {
	const w = installedWorld();
	// Both old packages live under ~/.local (installed with --prefix ~/.local); npm's own global folder has neither.
	mkdirSync(join(w.home, ".local", "lib", "node_modules"), { recursive: true });
	const local = new Set(["virama", "@oficiallyakshay/trash-panda"]);
	w.packages.delete("virama");
	w.packages.delete("@oficiallyakshay/trash-panda");
	const calls = [];
	const npm = (args) => {
		calls.push(args.join(" "));
		const at = args.indexOf("--prefix");
		const set = at >= 0 && args[at + 1] === join(w.home, ".local") ? local : w.packages;
		if (args[0] === "ls") return JSON.stringify({ dependencies: Object.fromEntries([...set].map((p) => [p, { version: "1.0.0" }])) });
		if (args[0] === "uninstall") set.delete(args[2]);
		return "";
	};
	const r = await retire({ home: w.home, apps: [w.apps], npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(r.problems, []);
	assert.deepEqual([...local], []);
	assert.deepEqual([...w.packages], ["made-up-other"]);
	assert.ok(r.changes.includes("uninstalled the package virama from ~/.local"));
	assert.ok(r.changes.includes("uninstalled the package @oficiallyakshay/trash-panda from ~/.local"));
	calls.length = 0;
	const again = await retire({ home: w.home, apps: [w.apps], npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(calls, ["ls -g --depth=0 --json", `ls -g --depth=0 --json --prefix ${join(w.home, ".local")}`]);
});

function lstatSyncSafe(p) {
	try {
		return lstatSync(p);
	} catch {
		return null;
	}
}

test("retire-keeps-before-numbers: after retire, with the old folders gone, report --before reads the kept logs", async () => {
	const w = installedWorld();
	await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	rmSync(join(w.home, ".virama"), { recursive: true });
	rmSync(join(w.home, ".trash-panda"), { recursive: true });
	const out = spawnSync(process.execPath, [BIN, "report", "--before", "--to", "2026-12-21T00:00:00Z"], { encoding: "utf8", env: { ...process.env, HOME: w.home } });
	assert.equal(out.status, 0, out.stderr);
	assert.match(out.stdout, /Memory-hot spells: 1, longest 4 min 10 s/);
	assert.match(out.stdout, /Lowest free disk: 40\.0 GB/);
	assert.match(out.stdout, /Space freed: 2\.0 GB/);
	assert.match(out.stdout, /Items removed: 1 \(worktree 1\)/);
});

/** A git whose copy is at `state.head` and whose remote main is at `state.main`; records each call. */
function fakeGit(state, calls = []) {
	return (args) => {
		const cmd = args.slice(2);
		calls.push(`git ${cmd.join(" ")}`);
		if (cmd[0] === "rev-parse") return `${cmd[1] === "HEAD" ? state.head : state.main}\n`;
		if (cmd[0] === "checkout") state.head = cmd.at(-1);
		return "";
	};
}

test("update-auto: does nothing while auto-update is off; pulls a checkout and restarts the engine when it is on", () => {
	const dir = newHome();
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const calls = [];
	const git = fakeGit({ head: "c1", main: "c2" }, calls);
	const launchctl = (args) => calls.push(`launchctl ${args.join(" ")}`);
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.deepEqual(calls, []);
	write(join(dir, "settings.json"), { autoUpdate: true });
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.deepEqual(calls, ["git rev-parse HEAD", "git fetch -q origin main", "git rev-parse FETCH_HEAD", "git checkout -q -B main c2", "launchctl kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// Already up to date: no checkout, no restart.
	calls.length = 0;
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.deepEqual(calls, ["git rev-parse HEAD", "git fetch -q origin main", "git rev-parse FETCH_HEAD"]);
	// Not a checkout (the package is private, so nothing is installed from npm): no copy to read is named.
	const r = update({ dir, root: newHome(), launchctl, uid: 501, dry });
	assert.deepEqual(r.changes, []);
	assert.match(r.problems[0], /^update failed: /);
});

/** An installed copy with the Swift package; the fake swift writes the probe unless told to fail. */
function copyWithPackage() {
	const root = newHome();
	write(join(root, "mac", "Package.swift"), "// made-up package");
	const calls = [];
	const swift = (args) => {
		calls.push(args.join(" "));
		if (swift.fail) throw new Error("swift: made-up failure");
		write(join(root, "mac", ".build", "release", "swarmjanitor-probe"), "probe");
	};
	return { root, swift, calls, script: join(root, "bin", "swarmjanitor.mjs") };
}

test("setup-builds-probe: a copy with no probe builds it before the engine job loads; a built probe is not built again", async () => {
	const { home } = oldWorld();
	const c = copyWithPackage();
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(r.problems, []);
	assert.ok(r.changes.indexOf("built the probe (mac/.build/release/swarmjanitor-probe)") < r.changes.indexOf("loaded the job io.github.swarmjanitor.engine"));
	assert.deepEqual(c.calls, [`build -c release --product swarmjanitor-probe --package-path ${join(c.root, "mac")}`]);
	const again = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.equal(c.calls.length, 1);
});

test("setup-probe-fails: a failed build is named and the jobs still load", async () => {
	const { home } = oldWorld();
	const c = copyWithPackage();
	c.swift.fail = true;
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(r.problems, ["probe not built: swift: made-up failure"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
});

test("update-rebuilds-probe: a pulled checkout builds the probe again before the engine restarts", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithPackage();
	mkdirSync(join(c.root, ".git"));
	const order = [];
	const git = fakeGit({ head: "c1", main: "c2" });
	const swift = (args) => {
		order.push("swift");
		c.swift(args);
	};
	const launchctl = () => order.push("restart");
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift, launchctl, uid: 501, dry }), { changes: ["updated the installed copy and restarted the engine"], problems: [] });
	assert.deepEqual(order, ["swift", "restart"]);
});

test("update-builds-missing-probe: an up-to-date copy with no probe builds it once, then does nothing", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithPackage();
	mkdirSync(join(c.root, ".git"));
	const git = fakeGit({ head: "c1", main: "c1" });
	const launchctl = () => assert.fail("no restart");
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift: c.swift, launchctl, uid: 501, dry }), { changes: ["built the probe"], problems: [] });
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift: c.swift, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(c.calls.length, 1);
});

test("update-follows-main: a copy on a commit main does not hold (a squash-merged branch) moves to main", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const state = { head: "branch-commit", main: "squashed" };
	const r = update({ dir, root, auto: true, git: fakeGit(state), launchctl: () => {}, uid: 501, dry });
	assert.deepEqual(r.changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "squashed");
});

/** The engine as a running engine leaves it: its lock (this live test process) and the code it started from. */
function runningOn(dir, code) {
	write(join(dir, "engine.pid"), String(process.pid));
	write(join(dir, "engine.json"), { pid: process.pid, code });
}

test("update-restarts-stale-engine: a copy another program pulled restarts an engine that runs older code, once", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	// Another program (a git pull) already moved the copy to c2; the engine still runs c1.
	const git = fakeGit({ head: "c2", main: "c2" });
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	runningOn(dir, "c1");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: ["restarted the engine: it ran c1, the installed copy is c2"], problems: [] });
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// The new engine names c2: nothing more to do.
	runningOn(dir, "c2");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(restarts.length, 1);
	// An engine from before this record (no engine.json) is restarted; so is one whose record names another process.
	rmSync(join(dir, "engine.json"));
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["restarted the engine: it ran unknown code, the installed copy is c2"]);
	write(join(dir, "engine.json"), { pid: process.pid + 1, code: "c2" });
	assert.equal(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes.length, 1);
	// No engine runs (no live lock): launchd starts the installed code, nothing to restart.
	write(join(dir, "engine.pid"), "999999999");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(restarts.length, 3);
});

test("update-waits-for-walk: a checkout's engine that walks is left to restart itself; a walk over 15 minutes old holds nothing", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const git = fakeGit({ head: "c2", main: "c2" });
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	const now = Date.now();
	runningOn(dir, "c1");
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1", walkSince: now - 60_000 });
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry, now }).changes, ["left the engine to restart on c2 once its walk ends"]);
	assert.deepEqual(restarts, []);
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1", walkSince: now - WALK_HOLD_MS });
	update({ dir, root, auto: true, git, launchctl, uid: 501, dry, now });
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
});

test("update-job: the update job runs update --auto, every 5 minutes, not at load, logged to update.log", () => {
	const text = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor", update: true });
	assert.match(text, /<string>io\.github\.swarmjanitor\.update<\/string>/);
	assert.match(text, /exec "\$0" "\$1" update --auto<\/string>/);
	assert.match(text, /<key>StartInterval<\/key>\s*<integer>300<\/integer>/);
	assert.doesNotMatch(text, /RunAtLoad|KeepAlive/);
	assert.match(text, /\/Users\/me\/\.swarmjanitor\/update\.log/);
});

test("update-job-refresh: an engine start rewrites an older update job with the node and script it names, once; no job, nothing", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	const calls = [];
	const launchctl = (args) => calls.push(args.slice(0, 1).join(" "));
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: false });
	assert.deepEqual(calls, []);
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.update.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	// The job an older setup wrote: checked once a day.
	writeFileSync(file, jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }).replace("<integer>300</integer>", "<integer>86400</integer>"));
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: true });
	assert.equal(readFileSync(file, "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }));
	assert.deepEqual(calls, ["bootout", "bootstrap"]);
	calls.length = 0;
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: false });
	assert.deepEqual(calls, []);
});

test("engine-job-priority: the engine runs at standard priority, niced, never as background work; the update job stays background work", () => {
	const engine = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor" });
	assert.match(engine, /<key>ProcessType<\/key>\s*<string>Standard<\/string>\s*<key>Nice<\/key>\s*<integer>10<\/integer>/);
	assert.doesNotMatch(engine, /Background/);
	assert.match(jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor", update: true }), /<key>ProcessType<\/key>\s*<string>Background<\/string>/);
});

test("engine-job-refresh: an update rewrites and reloads an engine job an older setup wrote as background work, once; with --auto only while auto-update is on", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	const calls = [];
	const launchctl = (args) => calls.push(args.slice(0, 1).join(" "));
	assert.deepEqual(await refreshEngineJob({ home, dir, launchctl, uid: 501 }), { changes: [], problems: [] });
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.engine.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	const now = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir });
	const older = now.replace(/<key>ProcessType<\/key>[\s\S]*?<integer>10<\/integer>/, "<key>ProcessType</key>\n\t<string>Background</string>");
	assert.notEqual(older, now);
	writeFileSync(file, older);
	// Auto-update off: the job stays as it is.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: [], problems: [] });
	assert.equal(readFileSync(file, "utf8"), older);
	write(join(dir, "settings.json"), { autoUpdate: true });
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: ["rewrote the engine job and started the engine again"], problems: [] });
	assert.equal(readFileSync(file, "utf8"), now);
	assert.deepEqual(calls, ["bootout", "bootstrap"]);
	calls.length = 0;
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: [], problems: [] });
	// The job file is up to date: the run only checks that its job is loaded.
	assert.deepEqual(calls, ["print"]);
});

test("engine-job-reload: the update run loads the engine job again when its file exists and the job is not loaded, and says so", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const l = fakeLaunchctl();
	// No job file: nothing to load.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.engine.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	const text = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir });
	writeFileSync(file, text);
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: ["loaded the engine job again: it was not loaded"], problems: [] });
	assert.ok(l.loaded.has("io.github.swarmjanitor.engine"));
	assert.equal(readFileSync(file, "utf8"), text);
	// Loaded now: a second run changes nothing.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	// Auto-update off: the job is left as it is.
	l.loaded.clear();
	write(join(dir, "settings.json"), { autoUpdate: false });
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	assert.equal(l.loaded.size, 0);
});

test("update-dry-start-refuses: a new main whose engine does not load is not installed, the old copy keeps running, and the fault is reported once", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const calls = [];
	const state = { head: "c1", main: "c2" };
	const git = fakeGit(state, calls);
	const dried = [];
	const bad = (_root, commit) => (dried.push(commit), "SyntaxError: made-up import");
	const launchctl = () => assert.fail("no restart");
	runningOn(dir, "c1");
	const first = update({ dir, root, auto: true, git, launchctl, uid: 501, dry: bad });
	assert.deepEqual(first.changes, []);
	assert.equal(first.problems.length, 1);
	assert.match(first.problems[0], /^not installed c2: its engine does not load \(SyntaxError: made-up import\)/);
	assert.equal(state.head, "c1");
	assert.ok(!calls.some((c) => c.startsWith("git checkout")));
	// The same commit is not tried again and not reported again.
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry: bad }), { changes: [], problems: [] });
	assert.deepEqual(dried, ["c2"]);
	// A later main is tried, and installs once it loads.
	state.main = "c3";
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl: () => {}, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "c3");
});

test("update-rolls-back: an engine that is down at three runs in a row sends the copy back to the last good commit, which is not taken again", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const state = { head: "c1", main: "c1" };
	const git = fakeGit(state);
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	// c1 runs: it becomes the last good commit.
	runningOn(dir, "c1");
	update({ dir, root, auto: true, git, launchctl, uid: 501, dry });
	// main moves to c2, which loads in the dry start but fails at every real start: no engine runs.
	state.main = "c2";
	rmSync(join(dir, "engine.pid"));
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "c2");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(state.head, "c2");
	restarts.length = 0;
	const r = update({ dir, root, auto: true, git, launchctl, uid: 501, dry });
	assert.deepEqual(r.changes, ["went back to c1"]);
	assert.match(r.problems[0], /failed to start 3 times in a row; went back to c1/);
	assert.equal(state.head, "c1");
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// The bad commit stays refused, silently; the engine runs c1 again.
	runningOn(dir, "c1");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(state.head, "c1");
	assert.equal(restarts.length, 1);
});

test("update-dry-start-real: the load-check command of a real copy loads the engine and exits 0", () => {
	const r = spawnSync(process.execPath, [BIN, "load-check"], { encoding: "utf8" });
	assert.equal(r.status, 0, r.stderr);
	assert.match(r.stdout, /loaded/);
});

/** An installed git copy with a Rust crate; the fake cargo writes the binary unless told to fail or to be missing. */
function copyWithRust(tree = { id: "t1" }) {
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(root, "rust", "Cargo.toml"), "# made-up crate");
	const binary = join(root, "rust", "target", "release", "swarmjanitor-rs");
	const builds = [];
	const cargo = ({ cwd }) => {
		builds.push(cwd);
		if (cargo.missing) throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
		if (cargo.fail) throw new Error("error: made-up compile failure\nmore");
		write(binary, `binary of ${tree.id}`);
	};
	const git = (args) => (args[2] === "rev-parse" && args[3] === "HEAD:rust" ? `${tree.id}\n` : args[3] === "HEAD" || args[3] === "FETCH_HEAD" ? "c1\n" : "");
	return { root, cargo, builds, binary, git, tree, script: join(root, "bin", "swarmjanitor.mjs") };
}

test("rust-build-command: low priority, locked dependencies, release", () => {
	const c = rustBuildCommand("/opt/made-up/cargo");
	assert.deepEqual(c, { file: "/usr/bin/nice", args: ["-n", "19", "/opt/made-up/cargo", "build", "--release", "--locked"] });
});

test("rust-built-only-when-rust-changed: setup and update build once, again only when the rust tree differs", async () => {
	const { home } = oldWorld();
	const c = copyWithRust();
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, ...ctl });
	assert.deepEqual(r.problems, []);
	assert.ok(r.changes.includes("built the Rust engine (rust/target/release/swarmjanitor-rs)"));
	assert.equal(c.builds.length, 1);
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const launch = [];
	const up = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	assert.deepEqual(up(), { changes: [], problems: [] });
	assert.equal(c.builds.length, 1);
	c.tree.id = "t2";
	assert.deepEqual(up().changes, ["built the Rust engine"]);
	assert.equal(c.builds.length, 2);
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t2");
	assert.deepEqual(launch, ["kickstart -k gui/501/io.github.swarmjanitor.rust"]);
	assert.deepEqual(up(), { changes: [], problems: [] });
	assert.equal(c.builds.length, 2);
});

test("rust-no-cargo: the Node engine goes on, the status says why, a second run does not ask again", async () => {
	const { home } = oldWorld();
	const c = copyWithRust();
	c.cargo.missing = true;
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, ...ctl });
	assert.deepEqual(r.problems, ["rust engine not built: cargo not found: the Node engine goes on"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
	assert.ok(!ctl.loaded.has("io.github.swarmjanitor.rust"));
	const st = json(join(home, ".swarmjanitor", "rust.json"));
	assert.equal(st.state, "no-cargo");
	assert.match(st.why, /cargo not found/);
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const launch = [];
	const moved = update({ dir, root: c.root, auto: true, git: (a) => (a[3] === "FETCH_HEAD" ? "c2\n" : c.git(a)), cargo: c.cargo, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	assert.deepEqual(moved.changes, ["updated the installed copy and restarted the engine"]);
	assert.deepEqual(launch, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	assert.equal(c.builds.length, 1);
});

test("rust-build-fails: the last good binary stays, the status says why, the Rust job is not restarted", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithRust();
	const launch = [];
	const run = () => update({ dir, root: c.root, auto: true, git: (a) => (a[3] === "FETCH_HEAD" ? `c${launch.length + 2}\n` : c.git(a)), cargo: c.cargo, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	run();
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
	const before = launch.length;
	c.tree.id = "t2";
	c.cargo.fail = true;
	const r = run();
	assert.deepEqual(r.problems, ["rust engine not built: the build failed: error: made-up compile failure; the last good binary stays"]);
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
	assert.equal(json(join(dir, "rust.json")).state, "failed");
	assert.ok(!launch.slice(before).some((l) => l.endsWith(".rust")));
});

test("rust-own-job: its own label, log and lock; a failed load of it never stops the Node engine's job", async () => {
	const text = rustJobPlist({ binary: "/opt/made-up/rust/target/release/swarmjanitor-rs", dir: "/Users/me/.swarmjanitor" });
	assert.match(text, /<string>io\.github\.swarmjanitor\.rust<\/string>/);
	assert.match(text, /<string>\/opt\/made-up\/rust\/target\/release\/swarmjanitor-rs<\/string>\s*<string>--dir<\/string>\s*<string>\/Users\/me\/\.swarmjanitor<\/string>/);
	assert.match(text, /<string>--roots-from-cache<\/string>\s*<string>yes<\/string>/, "the preview walks the roots Node keeps, so its verdicts meet Node's");
	assert.match(text, /\/Users\/me\/\.swarmjanitor\/rust\.log/);
	assert.match(text, /<key>KeepAlive<\/key>/);
	assert.doesNotMatch(text, /engine\.log|engine\.pid|swarmjanitor\.engine/);
	// The lock is a file of its own in the binary itself.
	assert.match(readFileSync(new URL("../rust/src/consts.rs", import.meta.url), "utf8"), /LOCK_FILE: &str = "rust\.lock"/);
	const { home } = oldWorld();
	const c = copyWithRust();
	const ctl = fakeLaunchctl();
	const bad = (args) => {
		if (args[0] === "bootstrap" && args[2].includes(".rust.")) throw new Error("made-up load failure");
		return ctl.launchctl(args);
	};
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, launchctl: bad, uid: 501 });
	assert.deepEqual(r.problems, ["io.github.swarmjanitor.rust: launchctl bootstrap failed: made-up load failure"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
	assert.ok(!existsSync(agents(home, "io.github.swarmjanitor.rust")));
	// With the binary and a working launchctl, it loads on its own, once.
	const ok = fakeLaunchctl();
	const again = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, ...ok });
	assert.ok(again.changes.includes("loaded the job io.github.swarmjanitor.rust"));
	assert.equal((await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, ...ok })).changes.length, 0);
});
