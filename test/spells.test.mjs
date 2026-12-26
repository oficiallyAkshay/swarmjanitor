// The memory-spell line: one line per spell (start, end, length, peak, memory freed, hand steps), from the kernel's
// pressure level; a spell open when the engine stops carries over to the next engine.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { SPELL, appQuit, memorySpells, spellFile } from "../src/spells.mjs";

const MIN = 60_000;
const T0 = Date.parse("2026-12-21T10:00:00Z");

function clocked(opts = {}) {
	let t = T0;
	const lines = [];
	const s = memorySpells({ log: (o) => lines.push(o), now: () => t, ...opts });
	return { s, lines, at: (ms) => (t = T0 + ms), spells: () => lines.map((l) => l.memorySpell).filter(Boolean) };
}

test("spells: one line per spell, from warn or critical back to normal, with its peak and memory freed", () => {
	const { s, at, spells } = clocked();
	s.update("normal");
	assert.deepEqual(spells(), []);
	at(1 * MIN);
	s.update("warn");
	at(2 * MIN);
	s.update("critical");
	s.freed(300);
	s.freed(212);
	at(3 * MIN);
	s.update("warn");
	assert.deepEqual(spells(), [], "no line while the spell is open");
	at(4 * MIN + 30_000);
	s.update("normal");
	at(5 * MIN);
	s.update(null); // an unknown reading neither starts nor ends a spell
	s.update("normal");
	assert.deepEqual(spells(), [{ start: "2026-12-21T10:01:00.000Z", end: "2026-12-21T10:04:30.000Z", sec: 210, peak: "critical", freedMb: 512, handSteps: [], heavy: false, tried: { passes: 0, processes: 0, candidates: 0, acted: 0, named: 0, folders: 0, folderCandidates: 0 } }]);
});

test("spells: longerThan is true only once the open spell has lasted that long", () => {
	const { s, at } = clocked();
	assert.equal(s.longerThan(SPELL.pauseAfterMs), false);
	s.update("warn");
	at(SPELL.pauseAfterMs - 1);
	assert.equal(s.longerThan(SPELL.pauseAfterMs), false);
	at(SPELL.pauseAfterMs);
	assert.equal(s.longerThan(SPELL.pauseAfterMs), true);
	s.update("normal");
	assert.equal(s.longerThan(SPELL.pauseAfterMs), false);
});

test("spells: an app of the owner's that quits during a spell is a hand step; its helpers and other programs are not", () => {
	const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
	const helper = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer) --type=renderer";
	assert.equal(appQuit({ command: chrome }), "Google Chrome");
	assert.equal(appQuit({ command: helper }), null);
	assert.equal(appQuit({ command: `${chrome} --headless=new` }), null);
	assert.equal(appQuit({ command: "/usr/local/bin/node /code/x.mjs" }), null);

	const { s, at, spells } = clocked();
	const notes = { pid: 50, startKey: "a", command: "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus", rssKb: 900 * 1024 };
	const app = { pid: 60, startKey: "b", command: chrome };
	const tab = { pid: 61, startKey: "c", command: helper };
	const tool = { pid: 70, startKey: "d", command: "/usr/local/bin/node /code/x.mjs" };
	s.sawProcesses([notes, app, tab, tool]); // before any spell: not watched
	s.update("warn");
	s.sawProcesses([notes, app, tab, tool]);
	at(1 * MIN);
	s.sawProcesses([app]); // Notes Plus quit; a tab and a tool ended
	s.sawProcesses([{ ...app, startKey: "z" }]); // the same id, another start: the app was quit and opened again
	s.sawProcesses(null); // an unknown list proves nothing
	at(2 * MIN);
	s.update("normal");
	assert.deepEqual(spells()[0].handSteps, ["quit Notes Plus (900 MB)", "quit Google Chrome (0 MB)"]);
});

test("spells: a spell open when the engine stops goes on in the next engine, or ends at the stop when it starts cool", () => {
	const dir = mkdtempSync(join(tmpdir(), "spell-"));
	const a = clocked({ dir });
	a.s.update("warn");
	a.s.freed(100);
	a.at(2 * MIN);
	a.s.stop();
	assert.deepEqual(a.spells(), [], "a stop writes no line: the spell is not over");
	assert.ok(existsSync(spellFile(dir)));

	// Restarted hot: the same spell goes on, from its first start.
	const b = clocked({ dir });
	b.at(2 * MIN + 5_000);
	// Its relief goes on at once: before the first reading it already counts from the first start.
	assert.equal(b.s.longerThan(SPELL.pauseAfterMs), true);
	b.s.update("critical");
	assert.equal(b.s.longerThan(SPELL.pauseAfterMs), true);
	assert.equal(existsSync(spellFile(dir)), false);
	b.at(4 * MIN);
	b.s.update("normal");
	assert.deepEqual(b.spells(), [{ start: "2026-12-21T10:00:00.000Z", end: "2026-12-21T10:04:00.000Z", sec: 240, peak: "critical", freedMb: 100, handSteps: [], heavy: false, tried: { passes: 0, processes: 0, candidates: 0, acted: 0, named: 0, folders: 0, folderCandidates: 0 } }]);

	// Restarted cool: the spell ended by the stop, at the last time it was known hot.
	const c = clocked({ dir });
	c.s.update("warn");
	c.at(1 * MIN);
	c.s.stop();
	const d = clocked({ dir });
	d.at(3 * MIN);
	d.s.update("normal");
	assert.deepEqual(d.spells(), [{ start: "2026-12-21T10:00:00.000Z", end: "2026-12-21T10:01:00.000Z", sec: 60, peak: "warn", freedMb: 0, handSteps: [], heavy: false, tried: { passes: 0, processes: 0, candidates: 0, acted: 0, named: 0, folders: 0, folderCandidates: 0 }, why: "no process list was read in the spell", cut: "engine stopped" }]);
});

test("spells: a spell that freed nothing names why no act was possible, from what its passes saw", () => {
	const { s, at, spells } = clocked();
	s.update("warn");
	at(10_000);
	s.update("normal");
	assert.equal(spells()[0].why, "no process list was read in the spell");

	at(20_000);
	s.update("warn");
	s.tried({ processes: 300, candidates: 0, kept: [] });
	s.tried({ processes: 310, candidates: 2, acted: 0, named: 1, kept: ["a person works in it", "a person works in it", "its parent runs"] });
	s.tried({ folders: 0, folderCandidates: 0 });
	at(30_000);
	s.update("normal");
	const line = spells()[1];
	assert.equal(line.freedMb, 0);
	assert.deepEqual(line.tried, { passes: 2, processes: 310, candidates: 2, acted: 0, named: 1, folders: 0, folderCandidates: 0 });
	assert.equal(line.why, "1 candidates were only named (respawning, or refused for want of permission); kept: a person works in it (2); its parent runs (1)");

	at(40_000);
	s.update("warn");
	s.tried({ processes: 50, candidates: 0 });
	s.freed(100);
	at(50_000);
	s.update("normal");
	assert.equal("why" in spells()[2], false, "a spell that freed memory has no why");
});

test("spells: criticalSince is when the pressure turned critical and has stayed there; warn, normal or a new spell clear it", () => {
	const { s, at } = clocked();
	assert.equal(s.criticalSince(), null);
	at(1000);
	s.update("warn");
	assert.equal(s.criticalSince(), null);
	at(2000);
	s.update("critical");
	at(9000);
	s.update("critical");
	s.update(null);
	assert.equal(s.criticalSince(), T0 + 2000);
	at(10_000);
	s.update("warn");
	assert.equal(s.criticalSince(), null);
	at(11_000);
	s.update("critical");
	assert.equal(s.criticalSince(), T0 + 11_000);
});

test("spells: heavy is true when a pass of the spell saw one command of an agent over the share, else false", () => {
	const { s, at, spells } = clocked();
	s.update("warn");
	s.sawHeavy(false);
	at(MIN);
	s.update("normal");
	s.update("warn");
	at(2 * MIN);
	s.sawHeavy(true);
	s.sawHeavy(false); // a later pass without it does not undo it
	at(3 * MIN);
	s.update("normal");
	s.sawHeavy(true); // no spell is open: nothing is kept
	assert.deepEqual(spells().map((l) => l.heavy), [false, true]);
});

test("spells: heavy is kept when a spell carries over to the next engine", () => {
	const dir = mkdtempSync(join(tmpdir(), "spell-heavy-"));
	const first = clocked({ dir });
	first.s.update("critical");
	first.s.sawHeavy(true);
	first.s.stop();
	const second = clocked({ dir });
	second.s.update("normal");
	assert.equal(second.spells()[0].heavy, true);
});
