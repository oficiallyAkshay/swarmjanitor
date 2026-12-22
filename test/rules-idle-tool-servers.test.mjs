// Virama's idle tool server copies step, carried over as the idle-tool-servers rule: which processes count as a
// session's tool servers, when a copy counts as connected, and which copies go while the Mac is hot (over 10 minutes
// old, never connected, while another copy of the same command line did), each with its own processes and never the
// session. Ending them is the engine's act and is tested there.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import rule from "../src/rules/idle-tool-servers.mjs";
import { createRelief } from "../src/relief.mjs";
import { connected, parseLsof, readOpenFiles, toolServers } from "../src/virama.mjs";
import { pass, recheck, table as rowsTable } from "./_lib/virama-world.mjs";

const OLD = "Wed Nov 25 21:00:00 2026";
const YOUNG = "Wed Nov 25 21:02:30 2026";
// pid, parent, start, command
const table = (rows) => rowsTable(rows.map(([pid, ppid, start, cmd]) => [pid, ppid, "S", start, cmd]));

const world = () => [
	[100, 1, OLD, "/opt/homebrew/bin/claude --resume"],
	[110, 1, OLD, "node /usr/local/lib/node_modules/@anthropic-ai/claude-code/bin/claude"],
	...[201, 202, 203, 204].map((pid) => [pid, 100, OLD, "node /srv/quiet-server.mjs"]),
	[205, 110, OLD, "node /srv/quiet-server.mjs"],
	[206, 110, OLD, "node /srv/quiet-server.mjs"],
	[207, 110, OLD, "node /srv/quiet-server.mjs"],
	[208, 110, YOUNG, "node /srv/quiet-server.mjs"],
	// npx, through a shell, under a session
	[300, 100, OLD, "npm exec quiet-server"],
	[301, 300, OLD, "sh -c quiet-server"],
	[302, 301, OLD, "node /srv/quiet-server.mjs"],
	// a tool call: a shell straight under a session, and what it runs
	[400, 100, OLD, "/bin/zsh -c sleep 100"],
	[401, 400, OLD, "sleep 100"],
	// not under a session at all
	[500, 1, OLD, "node /srv/quiet-server.mjs"],
	...[601, 602, 603, 604, 605].map((pid) => [pid, 100, OLD, "uvx other-server"]),
];

/** `lsof -F pftdn` text: each copy's stdio is a local socket to its session; each holds an inner pipe of its own. */
function lsofText(pids, extra = {}) {
	const out = [];
	const session = { 100: [], 110: [] };
	const parentSession = (pid) => (pid === 302 ? 100 : pid >= 205 && pid <= 208 ? 110 : 100);
	for (const pid of pids.filter((p) => p !== 100 && p !== 110 && p !== 300 && p !== 301)) {
		out.push(`p${pid}`, "fcwd", "tDIR", "n/", "f0", "tunix", `d0xc${pid}`, `n->0xa${pid}`, "f4", "tPIPE", `d0xe${pid}`, `n->0xf${pid}`, "f5", "tPIPE", `d0xf${pid}`, `n->0xe${pid}`);
		for (const f of extra[pid] ?? []) out.push(...f);
		session[parentSession(pid)].push("f9", "tunix", `d0xa${pid}`, `n->0xc${pid}`);
	}
	for (const [pid, files] of Object.entries(session)) if (pids.includes(Number(pid))) out.push(`p${pid}`, ...files);
	if (pids.includes(300)) out.push("p300", "f0", "tunix", "d0xa302", "n->0xc302");
	return out.join("\n");
}
const EXTRA = { 207: [["f12", "tIPv4", "d0x5d09", "n127.0.0.1:58552->127.0.0.1:58551"], ["f13", "tIPv4", "d0x5d0a", "n*:8080"]] };

test("idle-tool-servers: tool servers are what a session starts, directly or through npx, never a tool call's shell", () => {
	const found = toolServers(table(world()));
	assert.deepEqual(found.map((s) => s.proc.pid), [201, 202, 203, 204, 205, 206, 207, 208, 302, 601, 602, 603, 604, 605]);
	assert.deepEqual(found.find((s) => s.proc.pid === 302).chain.map((p) => p.pid), [301, 300, 100]);
	assert.deepEqual(toolServers(table([[300, 1, OLD, "npm exec x"], [301, 300, OLD, "node x.mjs"], [700, 1, OLD, "/opt/claude"], [701, 700, OLD, "bash -c x"], [702, 701, OLD, "node y.mjs"]])), []);
});

test("idle-tool-servers: a copy whose stdio goes to its session and inner pipe to itself has not connected", () => {
	const procs = table([[100, 1, OLD, "/opt/claude"], ...[201, 202].map((pid) => [pid, 100, OLD, "node /srv/quiet-server.mjs"])]);
	const files = parseLsof(lsofText([100, 201, 202], { 202: EXTRA[207] }));
	const [quiet, talker] = toolServers(procs);
	assert.equal(connected(quiet, files), false);
	assert.equal(connected(talker, files), true);
});

test("idle-tool-servers: the open files of real processes come from one lsof call", async () => {
	const files = await readOpenFiles([process.pid, 999_999]);
	if (files !== null) assert.ok(files.get(process.pid)?.some((f) => f.type));
	assert.deepEqual(parseLsof("p7\nf0\ntunix\nd0x1\nn->0x2\nx\np8"), new Map([[7, [{ type: "unix", dev: "0x1", name: "->0x2" }]], [8, []]]));
});

const LATER = Date.parse("Wed Nov 25 21:30:00 2026");
const RECENT = "Wed Nov 25 21:25:00 2026";

/** Each child's stdin is a local socket to its parent; `talking` pids also hold a network connection. */
function openFilesOf(procs, talking, calls = []) {
	return async (pids) => {
		calls.push(pids);
		const out = [];
		for (const pid of pids) {
			out.push(`p${pid}`, "f0", "tunix", `d0xc${pid}`, `n->0xa${pid}`);
			for (const k of procs.filter((p) => p.ppid === pid)) out.push("f9", "tunix", `d0xa${k.pid}`, `n->0xc${k.pid}`);
			if (talking.includes(pid)) out.push("f12", "tIPv4", `d0x5${pid}`, "n127.0.0.1:58552->127.0.0.1:58551");
		}
		return parseLsof(out.join("\n"));
	};
}

// Virama's session here was a Claude session; the protected list now guards every process under a running Claude
// session, so a Codex session holds the copies (the last test shows the Claude case).
const idleWorld = (session = "/opt/codex --output-format stream-json") =>
	table([
		[100, 1, OLD, session],
		[201, 100, OLD, "node /srv/bridge.mjs"], // connected
		[202, 100, OLD, "node /srv/bridge.mjs"], // idle
		[203, 100, RECENT, "node /srv/bridge.mjs"], // under 10 minutes
		[204, 100, OLD, "node /srv/bridge.mjs"], // holds a never-touch process
		[304, 204, OLD, "keep-me"],
		[205, 100, OLD, "node /srv/bridge.mjs"], // its child is connected
		[305, 205, OLD, "python worker.py"],
		[206, 100, OLD, "node /srv/bridge.mjs"], // idle, with an idle child
		[306, 206, OLD, "python worker.py"],
		[207, 100, OLD, "node /srv/bridge.mjs"], // holds an agent session of its own
		[307, 207, OLD, "/opt/codex"],
		// no copy of this one ever connects: it may work through its session alone
		[601, 100, OLD, "caffeinate -i"],
		[602, 100, OLD, "caffeinate -i"],
		// the same short name from another command is not a copy
		[701, 100, OLD, "node /elsewhere/bridge.mjs"],
	]);

const MARKS = { neverTouch: '["keep-me", "--output-format stream-json"]' };
function run({ heat = { cpuHot: true }, openFiles, procs = idleWorld(), calls } = {}) {
	return pass(rule, procs, { marks: MARKS, ctx: { ...heat, now: LATER, openFiles: openFiles ?? openFilesOf(procs, [201, 305], calls) } });
}

test("idle-tool-servers: while hot, a copy over 10 minutes old that never connected goes, with its own processes, never the session", async () => {
	for (const heat of [{ cpuHot: true }, { memHot: true }]) {
		const r = await run({ heat });
		assert.deepEqual(r.goes, [202, 206, 306], "only the idle copies, each with its own processes");
		assert.ok(r.items.every((g) => g.act === "end"));
		assert.deepEqual(r.items.map((g) => g.copyPid).sort(), [202, 206, 206]);
	}
	const calls = [];
	await run({ calls });
	assert.equal(calls.length, 1, "one lsof call for the whole set, never one a copy");
});

test("idle-tool-servers: nothing goes while cool, when open files are unreadable, or when no copy ever connected", async () => {
	assert.equal((await run({ heat: { cpuHot: false, memHot: false } })).candidates, 0);
	assert.equal((await run({ openFiles: async () => null })).candidates, 0);
	await assert.rejects(rule.find({ cpuHot: true, now: LATER, processes: idleWorld(), openFiles: async () => { throw new Error("boom"); } }, { ...rule.marks, ...MARKS }), /boom/);
	const caffeinate = table([[100, 1, OLD, "/opt/claude"], [601, 100, OLD, "caffeinate -i"], [602, 100, OLD, "caffeinate -i"]]);
	assert.deepEqual((await run({ procs: caffeinate, openFiles: openFilesOf(caffeinate, []) })).goes, []);
});

test("idle-tool-servers: copies under a running Claude session are kept on the protected list", async () => {
	const procs = idleWorld("/opt/claude --output-format stream-json");
	const r = await run({ procs, openFiles: openFilesOf(procs, [201, 305]) });
	assert.deepEqual(r.goes, []);
	assert.ok(r.candidates > 0, "the rule still finds them");
	const c = (await rule.find({ cpuHot: true, now: LATER, processes: procs, openFiles: openFilesOf(procs, [201, 305]) }, { ...rule.marks, ...MARKS }))[0];
	assert.match((await recheck(rule, c, procs)).keep, /on the protected list: open sessions/);
});

test("idle-tool-servers: a copy gone before the act is kept", async () => {
	const r = await run();
	const c202 = r.items.find((g) => g.pid === 202);
	assert.equal((await recheck(rule, c202, idleWorld().filter((p) => p.pid !== 202))).keep, "the process is gone");
	assert.equal((await recheck(rule, c202, idleWorld())).keep, undefined);
});

test("idle-tool-servers: in a memory spell, copies under a running Claude session go as rebuildable things, largest first, until memory is cool", async () => {
	const procs = idleWorld("/opt/claude --output-format stream-json");
	const r = await run({ procs, heat: { memHot: true, memSpell: true }, openFiles: openFilesOf(procs, [201, 305]) });
	assert.deepEqual(r.goes, [202, 206, 306], "the idle copies under the session, never the session");
	assert.ok(r.items.every((g) => g.act === "end" && g.waste === false), "rebuildable, so they go only under pressure");
	// CPU heat alone does not reach under the session.
	assert.deepEqual((await run({ procs, heat: { cpuHot: true, memHot: true }, openFiles: openFilesOf(procs, [201, 305]) })).goes, []);
	const sizes = { 202: 30, 206: 90, 306: 60 };
	const ended = [];
	const relief = createRelief({ act: async (it) => (ended.push(it.pid), { ended: true }) });
	const items = r.items.map((g) => ({ ...g, rssKb: sizes[g.pid] * 1024 }));
	const left = await relief.run(items, { pressed: () => ended.length < 2 });
	assert.deepEqual(ended, [206, 306], "largest first, and none once memory is back under the cool mark");
	assert.deepEqual(left.left, ["node /srv/bridge.mjs"]);
});
