/**
 * src/spells.mjs — the memory-spell line. A spell starts when the kernel's memory pressure level reaches warn or
 * critical and ends when it is back to normal; at its end one line goes to the log:
 *
 *   {"memorySpell":{"start","end","sec","peak","freedMb","handSteps":[...],"heavy":false,"tried":{...},"why":"..."}}
 *
 * `peak` is the highest level seen (warn or critical), `freedMb` the resident memory of the processes the engine ended
 * in it, `handSteps` what a person did that the engine can see: an app of the owner's (a program in an Applications
 * folder, which no rule ever ends) that quit during the spell, as "quit <name> (<MB> MB)". An empty list is a spell
 * that ended with no hand step. `tried` is what the spell's passes did (`passes` process lists read, the most `processes`
 * and `candidates` one pass saw, `acted`, `named`, `folders` removed, `folderCandidates`); `why` is there when `freedMb`
 * is 0 and names why no act freed memory (`whyNone`). `heavy` is true when, in some pass of the spell, one command of an
 * agent's shell held over 40 percent of the memory (the share the runaway-agent-command rule uses), else false.
 *
 * A spell open when the engine stops is not over: it is kept in `spell.json` and the next engine goes on with it. When
 * the next engine starts cool, or more than `carryMs` later, the spell ends at the last time it was known hot, and its
 * line says `"cut":"engine stopped"`.
 *
 * `longerThan(ms)` tells the fast loop when a spell has lasted long enough that work with a live owner is paused too
 * (src/judge.mjs, question 6), so each spell ends within `endWithinMs`.
 */

import { readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

export const SPELL = { pauseAfterMs: 2 * 60_000, endWithinMs: 5 * 60_000, carryMs: 10 * 60_000 };

const LEVEL = { warn: 1, critical: 2 };
const HEADLESS = /\s--headless(?:=|\s|$)/;
const newTried = () => ({ passes: 0, processes: 0, candidates: 0, acted: 0, named: 0, folders: 0, folderCandidates: 0, kept: {} });
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The file an open spell is kept in while no engine runs. */
export const spellFile = (dir) => join(dir, "spell.json");

/** The name of the owner's app whose main program `proc` is (not a helper inside it, not started headless), or null. */
export function appQuit(proc, home = homedir()) {
	const cmd = proc?.command;
	if (typeof cmd !== "string" || HEADLESS.test(cmd)) return null;
	const m = new RegExp(`^(?:/System|${esc(home)})?/Applications/((?:[^/]+/)*?)([^/]+)\\.app/Contents/MacOS/`).exec(cmd);
	return m && !m[1].includes(".app/") ? m[2] : null;
}

/** Why a spell that freed nothing found no act that could: from what its passes saw. */
function whyNone(t) {
	if (t.passes === 0) return "no process list was read in the spell";
	const why = [];
	if (t.candidates === 0 && t.folderCandidates === 0) why.push(`no rule matched any of the ${t.processes} processes or a rebuildable folder`);
	if (t.acted + t.folders > 0) why.push(`${t.acted + t.folders} acts ran, none ended a process that held memory`);
	if (t.named > 0) why.push(`${t.named} candidates were only named (respawning, or refused for want of permission)`);
	const kept = Object.entries(t.kept).sort((a, b) => b[1] - a[1]).slice(0, 3).map(([k, n]) => `${k} (${n})`);
	if (kept.length) why.push(`kept: ${kept.join("; ")}`);
	return why.join("; ") || "the rules matched processes, but none was past its mark";
}

/**
 * The spell tracker. `update(pressure)` with each reading (`normal`, `warn`, `critical`, or null when unknown);
 * `sawProcesses(list)` with each process list; `freed(mb)` for each process the engine ended; `stop()` when the
 * engine stops.
 */
export function memorySpells({ dir = null, log = () => {}, now = Date.now, marks = SPELL } = {}) {
	let cur = null;
	let carried = null;
	// When the pressure last turned critical and has stayed there, or null. An engine's start counts from its first reading.
	let criticalSince = null;
	if (dir) {
		try {
			carried = JSON.parse(readFileSync(spellFile(dir), "utf8"));
		} catch {}
	}
	const iso = (t) => new Date(t).toISOString();
	const close = (end, cut) => {
		const { start, peak, freedMb, handSteps, tried } = cur;
		const heavy = cur.heavy === true;
		const { kept, ...did } = tried;
		log({ memorySpell: { start: iso(start), end: iso(end), sec: Math.round((end - start) / 1000), peak, freedMb: Math.round(freedMb), handSteps, heavy, tried: did, ...(Math.round(freedMb) === 0 ? { why: whyNone(tried) } : {}), ...(cut ? { cut } : {}) } });
		cur = null;
	};

	return {
		update(pressure) {
			if (pressure == null) return;
			const t = now();
			const hot = pressure in LEVEL;
			criticalSince = pressure === "critical" ? (criticalSince ?? t) : null;
			if (carried) {
				cur = { ...carried, tried: { ...newTried(), ...carried.tried }, apps: new Map() };
				carried = null;
				rmSync(spellFile(dir), { force: true });
				if (!hot || t - cur.lastHot > marks.carryMs) close(cur.lastHot, "engine stopped");
			}
			if (hot) {
				cur ??= { start: t, peak: pressure, freedMb: 0, handSteps: [], heavy: false, tried: newTried(), apps: new Map() };
				if (LEVEL[pressure] > LEVEL[cur.peak]) cur.peak = pressure;
				cur.lastHot = t;
			} else if (cur) close(t);
		},
		sawProcesses(list) {
			if (!cur || !Array.isArray(list)) return;
			const now = new Map(list.map((p) => [p.pid, p]));
			for (const [pid, app] of cur.apps) {
				if (now.get(pid)?.startKey === app.startKey) continue;
				cur.handSteps.push(`quit ${app.name} (${app.mb} MB)`);
				cur.apps.delete(pid);
			}
			for (const p of list) {
				const name = cur.apps.has(p.pid) ? null : appQuit(p);
				if (name) cur.apps.set(p.pid, { name, startKey: p.startKey, mb: Math.round((p.rssKb ?? 0) / 1024) });
			}
		},
		// What one pass tried: `{ processes, candidates, acted, named, kept: [reasons] }` of a fast pass, or
		// `{ folders, folderCandidates }` of the memory walk.
		tried({ processes, candidates = 0, acted = 0, named = 0, kept = [], folders, folderCandidates } = {}) {
			if (!cur) return;
			const t = cur.tried;
			if (folders !== undefined || folderCandidates !== undefined) {
				t.folders += folders ?? 0;
				t.folderCandidates = Math.max(t.folderCandidates, folderCandidates ?? 0);
				return;
			}
			t.passes++;
			t.processes = Math.max(t.processes ?? 0, processes ?? 0);
			t.candidates = Math.max(t.candidates, candidates);
			t.acted += acted;
			t.named += named;
			for (const k of kept) t.kept[k] = (t.kept[k] ?? 0) + 1;
		},
		/** A pass of the open spell saw one command of an agent holding over the heavy share of the memory (`heavy` in the line). */
		sawHeavy(found) {
			if (cur && found) cur.heavy = true;
		},
		freed(mb) {
			if (cur && Number.isFinite(mb)) cur.freedMb += mb;
		},
		/** When the pressure turned critical and has stayed critical since, or null (a reading that is not critical ends it). */
		criticalSince: () => criticalSince,
		// A spell carried from the last engine counts from its first start before this engine's first reading.
		longerThan: (ms) => {
			const open = cur ?? (carried && now() - carried.lastHot <= marks.carryMs ? carried : null);
			return open !== null && now() - open.start >= ms;
		},
		stop() {
			if (!cur || !dir) return;
			// It was hot up to the stop.
			const { apps, ...keep } = { ...cur, lastHot: now() };
			const tmp = `${spellFile(dir)}.${process.pid}.tmp`;
			writeFileSync(tmp, JSON.stringify(keep));
			renameSync(tmp, spellFile(dir));
		},
	};
}
