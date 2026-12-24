/**
 * src/heat.mjs — CPU heat: what the fast loop slows or pauses while CPU is hot, and one line per CPU-hot spell.
 *
 *   bulk work   a process of this user that stayed over `busyPct` of one core for `busyForMs` (readings of CPU time
 *               from the probe, one after another: a burst in one reading is not bulk work), never a program that serves
 *               others (it listens on a TCP port or a local socket, or it is a direct child of an open app; its own busy
 *               children are still bulk work), never the engine, its probe, a paused process or the owner's own apps.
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
 *   resume      relief resumes both once cool (src/relief.mjs `resume`). A slow or pause made for CPU heat ends with the
 *               CPU spell, whatever memory does; at start a hold an earlier run left on a program that is now never
 *               slowed is undone (`release`).
 *   spell line  a spell starts when CPU stays over 80 percent for 1 minute (src/engine.mjs) and ends at the first
 *               reading back under: `{ cpuSpell: { start, end, lengthMs, slowed, paused, handStep } }`, its start the
 *               moment CPU went over, the names slowed and paused in it, and the hand step asked (the stays-hot alert,
 *               src/report.mjs) or null. High CPU never starts the slow loop.
 */

import { execFile } from "node:child_process";
import { label } from "./names.mjs";
import { platform } from "./platform/index.mjs";
import { protectedBy } from "./protected.mjs";

// busyForMs: how long a process must stay over busyPct, reading after reading, before it is bulk work.
export const HEAT = { busyPct: 20, busyForMs: 60_000, pauseAfterMs: 120_000 };

/**
 * The pids that listen on a TCP port or a local socket, from two lsof calls: a program that does so serves other
 * programs. An empty set when lsof cannot be read.
 */
export async function listenerPids({ execImpl = execFile } = {}) {
	const run = (args) =>
		new Promise((done) => execImpl(platform.LSOF_BIN, args, { encoding: "utf8", timeout: 20_000, killSignal: "SIGKILL", maxBuffer: 64 * 1024 * 1024 }, (err, out) => done(err && (err.code !== 1 || out) ? "" : String(out ?? ""))));
	const [tcp, local] = await Promise.all([run(["-n", "-P", "-w", "-iTCP", "-sTCP:LISTEN", "-F", "p"]), run(["-n", "-P", "-w", "-U", "-F", "pn"])]);
	const pids = new Set();
	for (const line of tcp.split("\n")) if (line.startsWith("p")) pids.add(Number(line.slice(1)));
	let pid = null;
	for (const line of local.split("\n")) {
		if (line.startsWith("p")) pid = Number(line.slice(1));
		// A socket with a path of its own and no peer is one it listens on (a connected end shows `->`).
		else if (line.startsWith("n/") && !line.includes("->") && pid) pids.add(pid);
	}
	pids.delete(NaN);
	return pids;
}

/**
 * True when process `p` serves other programs and is never slowed or paused: it listens on a port or a local socket
 * (`listening`, the pids from listenerPids), or it is a direct child of an open app. Its own busy children are not covered.
 */
export function serves(p, byPid, listening, protectedList) {
	if (listening?.has(p.pid)) return true;
	const parent = byPid.get(p.ppid);
	return Boolean(parent && parent.pid > 1 && protectedBy(parent, [], protectedList) === "apps");
}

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

/**
 * What the commands say, kept from pass to pass: both answers are a function of the command line alone (and the protected
 * list), and most of the 400 commands of a pass were in the pass before. Dropped whole at 4000 commands, so it never grows.
 */
function sightMemo(protectedList) {
	const kinds = new Map();
	const bys = new Map();
	const put = (m, k, f) => {
		let v = m.get(k);
		if (v === undefined) {
			if (m.size > 4000) m.clear();
			m.set(k, (v = f()));
		}
		return v;
	};
	return {
		list: protectedList,
		kind: (command) => (typeof command === "string" ? put(kinds, command, () => sightKind(command)) : null),
		by: (p) => (typeof p?.command === "string" ? put(bys, p.command, () => protectedBy(p, [], protectedList)) : null),
	};
}

/** Why process `p` is lowered at sight, or null: it is a test run or headless browser, or runs under one. */
function atSight(p, byPid, protectedList, memo) {
	// A session's own command line can hold a prompt that names a test run: a session itself is never lowered.
	const by = memo.by(p);
	if (by && by !== "apps") return null;
	const own = memo.kind(p.command);
	if (own) return own;
	const seen = new Set([p.pid]);
	for (let cur = byPid.get(p.ppid); cur && cur.pid > 1 && !seen.has(cur.pid); cur = byPid.get(cur.ppid)) {
		seen.add(cur.pid);
		const kind = memo.kind(cur.command);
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
export function bulkPicker({ now = Date.now, uid = process.getuid?.(), skip = () => [process.pid], marks = HEAT, protectedList, listening = () => new Set() } = {}) {
	let last = new Map();
	// key -> when the process was first read busy, in readings that follow one another.
	let busySince = new Map();
	let lastAt = null;
	const slowed = new Set();
	const paused = new Set();
	// Lowered at sight: kept across cool (it stays slowed until it exits), pruned to the live list.
	const lowered = new Set();
	let memo = null;
	return (processes, { since = null, hot = false } = {}) => {
		if (!Array.isArray(processes)) return [];
		if (!memo || memo.list !== protectedList) memo = sightMemo(protectedList);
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
			const why = atSight(p, byPid, protectedList, memo);
			if (!why) continue;
			lowered.add(k);
			acts.push({ ...p, act: "slow", waste: true, stays: true, pause: `${why}: slowed at sight, hot or cool, until it exits` });
		}
		// Who has stayed busy, reading after reading (hot or cool): its first busy reading began when the last list was read.
		const stillBusy = new Map();
		if (window > 0)
			for (const p of processes) {
				const k = keyOf(p);
				if (before.has(k) && (((p.cpuMs ?? 0) - before.get(k)) / window) * 100 >= marks.busyPct) stillBusy.set(k, busySince.get(k) ?? t - window);
			}
		busySince = stillBusy;
		if (!hot) {
			slowed.clear();
			paused.clear();
			return acts;
		}
		if (window <= 0) return acts;
		const busy = [];
		const quiet = new Set(listening());
		for (const p of processes) {
			if (!mine(p) || !before.has(keyOf(p))) continue;
			const pct = (((p.cpuMs ?? 0) - before.get(keyOf(p))) / window) * 100;
			if (pct < marks.busyPct) continue;
			// Bulk work is work that stayed busy: one reading over is no bulk work.
			if (t - (busySince.get(keyOf(p)) ?? t) < marks.busyForMs) continue;
			// A program that serves others (a listener, an open app's own child) is never slowed or paused.
			if (serves(p, byPid, quiet, protectedList)) continue;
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
				acts.push({ ...p, act: "pause", waste: true, cpu: true, pause: `bulk work at ${cpu(pct)} while CPU is hot: paused until cool, never ended` });
			} else if (!slowed.has(k) && !paused.has(k) && !lowered.has(k)) {
				slowed.add(k);
				acts.push({ ...p, act: "slow", waste: true, cpu: true, pause: `bulk work at ${cpu(pct)} while CPU is hot: slowed until cool` });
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
