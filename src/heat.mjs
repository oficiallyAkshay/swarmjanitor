/**
 * src/heat.mjs — CPU heat: what the fast loop slows or pauses while CPU is hot, and one line per CPU-hot spell.
 *
 *   bulk work   a process of this user that used at least `busyPct` of one core since the last process list
 *               (CPU time from the probe), never the engine, its probe, a paused process or the owner's own apps.
 *   at sight    a test run or a headless browser, and every process under one, is slowed the first time a process
 *               list shows it (the fast loop reads one every 30 seconds), hot or cool, and stays slowed until it
 *               exits: it is never resumed when cool. CPU heat is judged by idle CPU time (src/engine.mjs), never by
 *               load, so slowed work that waits in the queue does not read as heat.
 *   never       the owner's own apps (calls included), his sessions (a `claude` program) and the engine are never
 *               lowered, at sight or while hot; a program in an Applications folder is lowered only when it is the
 *               test run itself or runs under a headless browser (its helpers).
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

const TEST_RUN = [
	/(?:^|\/)(?:vitest|jest|mocha|ava|pytest|py\.test)(?:\.m?js)?(?:\s|$)/, // a test runner, run as a program or by node
	/\s--test(?:\s|=|$)/, // node --test, bun --test
	/(?:^|\/)(?:npm|pnpm|yarn|bun|deno|cargo|go|swift|playwright)\s+(?:run\s+)?test(?:\s|:|$)/, // npm test, swift test
	/(?:^|\/)xcodebuild\s(?:.*\s)?(?:test|test-without-building)(?:\s|$)/,
	/\s-m\s+pytest(?:\s|$)/,
	/(?:^|\/)(?:@playwright\/test|playwright)\/cli\.js\s+test(?:\s|$)/,
];
const HEADLESS = [/\s--headless(?:=|\s|$)/, /(?:^|\/)(?:chrome-headless-shell|headless_shell)(?:\s|$)/];

/** "a test run", "a headless browser" or null, from the command line alone. */
export function sightKind(command) {
	if (typeof command !== "string") return null;
	if (HEADLESS.some((re) => re.test(command))) return "a headless browser";
	if (TEST_RUN.some((re) => re.test(command))) return "a test run";
	return null;
}

/** Why process `p` is lowered at sight, or null: it is a test run or headless browser, or runs under one. */
function atSight(p, byPid, protectedList) {
	// A session's own command line can hold a prompt that names a test run: a session itself is never lowered.
	const by = protectedBy(p, [], protectedList);
	if (by && by !== "apps") return null;
	const own = sightKind(p.command);
	if (own) return own;
	const seen = new Set([p.pid]);
	for (let cur = byPid.get(p.ppid); cur && cur.pid > 1 && !seen.has(cur.pid); cur = byPid.get(cur.ppid)) {
		seen.add(cur.pid);
		const kind = sightKind(cur.command);
		if (!kind) continue;
		// The owner's app or session started from a test run stays his; a headless browser's helpers are the browser's.
		if (by && kind !== "a headless browser") return null;
		return `under ${kind}`;
	}
	return null;
}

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
	// Lowered at sight: kept across cool (it stays slowed until it exits), pruned to the live list.
	const lowered = new Set();
	return (processes, { since = null, hot = false } = {}) => {
		if (!Array.isArray(processes)) return [];
		const t = now();
		const before = last;
		const window = lastAt === null ? 0 : t - lastAt;
		last = new Map(processes.map((p) => [keyOf(p), p.cpuMs ?? 0]));
		lastAt = t;
		for (const k of lowered) if (!last.has(k)) lowered.delete(k);
		const never = new Set(skip());
		const mine = (p) => p.uid === uid && !never.has(p.pid) && !p.stat?.startsWith("T");
		const acts = [];
		const byPid = new Map(processes.map((p) => [p.pid, p]));
		for (const p of processes) {
			const k = keyOf(p);
			if (!mine(p) || lowered.has(k) || slowed.has(k) || paused.has(k)) continue;
			const why = atSight(p, byPid, protectedList);
			if (!why) continue;
			lowered.add(k);
			acts.push({ ...p, act: "slow", waste: true, stays: true, pause: `${why}: slowed at sight, hot or cool, until it exits` });
		}
		if (!hot) {
			slowed.clear();
			paused.clear();
			return acts;
		}
		if (window <= 0) return acts;
		const busy = [];
		for (const p of processes) {
			if (!mine(p) || !before.has(keyOf(p))) continue;
			const pct = (((p.cpuMs ?? 0) - before.get(keyOf(p))) / window) * 100;
			if (pct < marks.busyPct) continue;
			// The owner's apps and his sessions themselves are never lowered; the work under a session is.
			const own = protectedBy(p, [], protectedList);
			if (own === "apps" || own === "open sessions") continue;
			busy.push({ p, pct, by: protectedBy(p, processes, protectedList) });
		}
		busy.sort((a, b) => b.pct - a.pct);
		const cpu = (pct) => `${Math.round(pct)} percent of one core`;
		for (const { p, pct, by } of busy) {
			const k = keyOf(p);
			if (!by && !paused.has(k) && since !== null && t - since >= marks.pauseAfterMs) {
				paused.add(k);
				acts.push({ ...p, act: "pause", waste: true, pause: `bulk work at ${cpu(pct)} while CPU is hot: paused until cool, never ended` });
			} else if (!slowed.has(k) && !paused.has(k) && !lowered.has(k)) {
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
