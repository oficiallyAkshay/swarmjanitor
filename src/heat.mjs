/**
 * src/heat.mjs — CPU heat: what the fast loop slows or pauses while CPU is hot, and one line per CPU-hot spell.
 *
 *   bulk work   a process of this user that used at least `busyPct` of one core since the last process list
 *               (CPU time from the probe), never the engine, its probe, a paused process or the owner's own apps.
 *   slow        as soon as a spell starts, every piece of bulk work is slowed (`slow`: background priority, held to
 *               the efficiency cores), live owner or not: slowing ends nothing.
 *   pause       when CPU has stayed over 80 percent for `pauseAfterMs` (2 minutes: 1 minute after the spell starts),
 *               the bulk work no protected entry covers (an open session's tree, the Outcome Factory engine's tree) is
 *               paused too. Nothing is ever ended here.
 *   resume      relief resumes both once cool (src/relief.mjs `resume`).
 *   spell line  a spell starts when CPU stays over 80 percent for 1 minute (src/engine.mjs) and ends at the first
 *               reading back under: `{ cpuSpell: { start, end, lengthMs, slowed, paused, handStep } }`, its start the
 *               moment CPU went over, the names slowed and paused in it, and the hand step asked (the stays-hot alert,
 *               src/report.mjs) or null. High CPU never starts the slow loop.
 */

import { label } from "./names.mjs";
import { protectedBy } from "./protected.mjs";

export const HEAT = { busyPct: 20, pauseAfterMs: 120_000 };

const keyOf = (p) => `${p.pid}@${p.startKey}`;

/**
 * The bulk-work picker. `pick(processes, { since, hot })` gives the acts for one fast-loop run: none while cool; while
 * hot, `slow` for each busy process not yet slowed, and once CPU has been over 80 percent for `pauseAfterMs`, `pause`
 * for each busy one no protected entry covers. `since` is when CPU went over 80 percent. `skip` gives the pids never
 * touched (the engine, its probe).
 */
export function bulkPicker({ now = Date.now, uid = process.getuid?.(), skip = () => [process.pid], marks = HEAT, protectedList } = {}) {
	let last = new Map();
	let lastAt = null;
	const slowed = new Set();
	const paused = new Set();
	return (processes, { since = null, hot = false } = {}) => {
		if (!Array.isArray(processes)) return [];
		const t = now();
		const before = last;
		const window = lastAt === null ? 0 : t - lastAt;
		last = new Map(processes.map((p) => [keyOf(p), p.cpuMs ?? 0]));
		lastAt = t;
		if (!hot) {
			slowed.clear();
			paused.clear();
			return [];
		}
		if (window <= 0) return [];
		const never = new Set(skip());
		const busy = [];
		for (const p of processes) {
			if (p.uid !== uid || never.has(p.pid) || p.stat?.startsWith("T") || !before.has(keyOf(p))) continue;
			const pct = (((p.cpuMs ?? 0) - before.get(keyOf(p))) / window) * 100;
			if (pct < marks.busyPct) continue;
			const by = protectedBy(p, processes, protectedList);
			if (by === "apps") continue;
			busy.push({ p, pct, by });
		}
		busy.sort((a, b) => b.pct - a.pct);
		const acts = [];
		const cpu = (pct) => `${Math.round(pct)} percent of one core`;
		for (const { p, pct, by } of busy) {
			const k = keyOf(p);
			if (!by && !paused.has(k) && since !== null && t - since >= marks.pauseAfterMs) {
				paused.add(k);
				acts.push({ ...p, act: "pause", waste: true, pause: `bulk work at ${cpu(pct)} while CPU is hot: paused until cool, never ended` });
			} else if (!slowed.has(k) && !paused.has(k)) {
				slowed.add(k);
				acts.push({ ...p, act: "slow", waste: true, pause: `bulk work at ${cpu(pct)} while CPU is hot: slowed until cool` });
			}
		}
		return acts;
	};
}

/**
 * The spell line. `tick({ hot, since })` once a second with the engine's CPU state (`cpuHot`, `cpuOverSince`);
 * `acted(item)` for each slow or pause in the spell; `handStep(what)` when a person is asked to act. Logs one
 * `cpuSpell` line when the spell ends.
 */
export function cpuSpells({ now = Date.now, log = () => {} } = {}) {
	let spell = null;
	return {
		tick({ hot, since }) {
			if (hot && !spell) spell = { start: since ?? now(), slowed: [], paused: [], handStep: null };
			else if (!hot && spell) {
				const end = now();
				log({ cpuSpell: { start: new Date(spell.start).toISOString(), end: new Date(end).toISOString(), lengthMs: end - spell.start, slowed: spell.slowed, paused: spell.paused, handStep: spell.handStep } });
				spell = null;
			}
		},
		acted(item) {
			if (!spell) return;
			const list = item.act === "pause" ? spell.paused : item.act === "slow" ? spell.slowed : null;
			const name = `${label(item.command ?? "")} (${item.pid})`;
			if (list && !list.includes(name)) list.push(name);
		},
		handStep(what) {
			if (spell) spell.handStep ??= what;
		},
		/** When the spell in progress started, or null. */
		since: () => spell?.start ?? null,
	};
}
