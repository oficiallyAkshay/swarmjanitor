// The runaway-agent-command rule: one command of an agent's shell is ended when memory has been critical for 20 seconds,
// the command with its children holds over 40 percent of the Mac's memory (the real count), an agent's shell started it,
// it is not the agent, the engine, an app, a service or a tool server, and the check for unsaved work passes. With any one
// missing the command is kept. Only that command is signalled: the agent and its other commands stay.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { realAct } from "../src/act.mjs";
import rule from "../src/rules/runaway-agent-command.mjs";
import { pass, table } from "./_lib/virama-world.mjs";

const START = "Wed Nov 25 21:00:00 2026";
const NOW = Date.now();
const plain = mkdtempSync(join(tmpdir(), "runaway-"));
const dirty = mkdtempSync(join(tmpdir(), "runaway-"));
execFileSync("git", ["init", "-q"], { cwd: dirty });
writeFileSync(join(dirty, "notes.txt"), "not saved");

// pid, parent, memory in MB, command
const WORLD = [
	[100, 1, 50, "/opt/homebrew/bin/codex"], // the agent
	[110, 100, 1, "/bin/zsh -c run"], // its shell
	[111, 110, 500, "node /srv/leak.mjs"], // the runaway: 500 of 1000 MB with its child
	[112, 111, 50, "node /srv/leak-child.mjs"],
	[120, 100, 1, "/bin/zsh -c other"], // another shell, another command
	[121, 120, 100, "node /srv/small.mjs"],
	[201, 100, 90, "node /srv/server.mjs"], // a tool server straight under the agent
];

function world(change = (rows) => rows) {
	const procs = table(change(WORLD.map((r) => [...r])).map(([pid, ppid, , cmd]) => [pid, ppid, "S", START, cmd]));
	const mb = new Map(change(WORLD.map((r) => [...r])).map((r) => [r[0], r[2]]));
	for (const p of procs) p.memMb = mb.get(p.pid);
	return procs;
}

const look = (more = {}) => ({ memSpell: true, criticalSince: NOW - 30_000, totalMb: 1000, now: NOW, commandCwd: async () => plain, ...more });
const run = (procs = world(), more = {}) => pass(rule, procs, { ctx: look(more) });

test("runaway-agent-command: the runaway command goes with a reason that names its size; the agent and the others are not chosen", async () => {
	const r = await run();
	assert.deepEqual(r.goes, [111]);
	assert.equal(r.candidates, 1);
	assert.equal(r.items[0].act, "end");
	assert.match(r.items[0].remove, /holds 550 MB, 55 percent of the Mac's memory/);
	assert.match(r.items[0].remove, /normal stop first/);
});

const KEPT = {
	"memory critical for less than 20 seconds": [undefined, { criticalSince: NOW - 10_000 }],
	"memory not critical": [undefined, { criticalSince: null }],
	"a command at 40 percent, not over": [undefined, { totalMb: 1375 }],
	"a command whose shell no agent started": [(rows) => rows.map((r) => (r[0] === 110 ? [110, 1, r[2], r[3]] : r))],
	"a command an agent started with no shell": [(rows) => rows.map((r) => (r[0] === 111 ? [111, 100, r[2], r[3]] : r))],
	"an app": [(rows) => rows.map((r) => (r[0] === 111 ? [111, 110, r[2], "/Applications/Big.app/Contents/MacOS/Big"] : r))],
	"the engine": [(rows) => rows.map((r) => (r[0] === 111 ? [111, 110, r[2], "node /srv/Outcome Factory/engine/run.mjs"] : r))],
	"a service launchd runs": [undefined, { launchdJobs: async () => new Set([111]) }],
	"a tool server": [(rows) => [...rows.filter((r) => r[0] !== 111), [300, 100, 1, "npm exec big-server"], [301, 300, 1, "/bin/sh -c big-server"], [302, 301, 600, "node /srv/big-server.mjs"]]],
	"a command in a checkout with unsaved work": [undefined, { commandCwd: async () => dirty }],
	"a command whose folder cannot be read": [undefined, { commandCwd: async () => null }],
	"a command the user listed as never touched": [undefined, null, { neverTouch: "leak.mjs" }],
};

for (const [name, [change, more, marks]] of Object.entries(KEPT)) {
	test(`runaway-agent-command: with this one missing the command is kept: ${name}`, async () => {
		const r = await pass(rule, world(change), { ctx: look(more ?? {}), marks: marks ?? {} });
		assert.deepEqual(r.goes, [], name);
	});
}

test("runaway-agent-command: the agent itself, however large, is never chosen", async () => {
	const r = await run(world((rows) => rows.map((x) => (x[0] === 100 ? [100, 1, 900, x[3]] : x[0] === 111 ? [111, 110, 5, x[3]] : x))));
	assert.deepEqual(r.goes, []);
});

test("runaway-agent-command: a Claude session's command goes too, as a part under an open session", async () => {
	const r = await run(world((rows) => rows.map((x) => (x[0] === 100 ? [100, 1, 50, "/opt/homebrew/bin/claude"] : x))));
	assert.deepEqual(r.goes, [111]);
});

test("runaway-agent-command: the end signals that command alone, with a normal stop first, and the agent stays", async () => {
	const procs = world();
	const r = await run(procs);
	const signals = [];
	let gone = false;
	const act = realAct({
		report: { act() {} },
		processes: async () => (gone ? procs.filter((p) => p.pid !== 111) : procs),
		kill: (pid, sig) => {
			signals.push([pid, sig]);
			gone = true;
		},
		sleep: async () => {},
	});
	const out = await act(r.items[0]);
	assert.deepEqual(signals, [[111, "SIGTERM"]]);
	assert.equal(out.ended, true);
});
