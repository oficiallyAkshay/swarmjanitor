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
	assert.deepEqual(spells(), [{ start: "2026-12-21T10:01:00.000Z", end: "2026-12-21T10:04:30.000Z", sec: 210, peak: "critical", freedMb: 512, handSteps: [] }]);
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
	assert.deepEqual(b.spells(), [{ start: "2026-12-21T10:00:00.000Z", end: "2026-12-21T10:04:00.000Z", sec: 240, peak: "critical", freedMb: 100, handSteps: [] }]);

	// Restarted cool: the spell ended by the stop, at the last time it was known hot.
	const c = clocked({ dir });
	c.s.update("warn");
	c.at(1 * MIN);
	c.s.stop();
	const d = clocked({ dir });
	d.at(3 * MIN);
	d.s.update("normal");
	assert.deepEqual(d.spells(), [{ start: "2026-12-21T10:00:00.000Z", end: "2026-12-21T10:01:00.000Z", sec: 60, peak: "warn", freedMb: 0, handSteps: [], cut: "engine stopped" }]);
});
