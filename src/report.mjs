/**
 * src/report.mjs — what the engine tells a person, and when.
 *
 *   act line    each act, done or refused: `{ act: { act, subject, target, rule, why, done, freedBytes | freedMb } }`.
 *               A folder's space is its listed size just before it went; a process's memory is its resident size.
 *   day line    once a day: `{ day: { from, to, acts, unmatched } }`, the acts summed by rule (count and space or
 *               memory freed), and the largest holders no rule matched (folders by size, processes by memory), so new
 *               rules get written.
 *   disk line   once a minute: `{ disk: { lowestBytes } }`, the lowest free disk read in that minute, so
 *               `swarmjanitor report --since` (src/after.mjs) finds the lowest over any window.
 *   alert       one notification when free disk stays low or the Mac stays hot for `staysMs`, naming the 5 biggest
 *               holders kept and why; at most one an hour. A memory spell past its end mark (src/spells.mjs) with
 *               nothing left to end sends its own, "memory stays hot", naming the 5 biggest processes kept or matched
 *               by no rule and why; at most one an hour, on a clock of its own.
 *
 * Alerts are for real failures only. An expected skip (a held lock, a missing tool, a kept item) is a log line and
 * never an alert: this file is the one way the loops reach `notify`, and it sends only the stays alert.
 */

import { dirname } from "node:path";
import { errorClass } from "./metrics.mjs";
import { label } from "./names.mjs";
import { platform } from "./platform/index.mjs";

// heldMax: the most kept and unmatched folders one walk hands the report, the first it saw (the rules' finds come
// before the folders no rule found), so a walk of 70,000 folders never holds them all.
export const REPORT_MARKS = { dayMs: 24 * 60 * 60_000, diskEveryMs: 60_000, staysMs: 10 * 60_000, alertEveryMs: 60 * 60_000, holders: 5, heldMax: 1000 };

const MB = 1048576;
const GB = 1024 * MB;

/** The sizes of `paths` in bytes: one listing of each parent folder (du -d 1), never one per path. `signal` ends the listing. */
export async function sizesOf(paths, { childSizes = platform.childSizes, signal } = {}) {
	const want = new Set(paths);
	const sizes = new Map();
	for (const parent of new Set(paths.map((p) => dirname(p)))) {
		if (signal?.aborted) break;
		for (const { path, bytes } of await childSizes(parent, { lowPriority: true, signal })) if (want.has(path)) sizes.set(path, bytes);
	}
	return sizes;
}

const size = (bytes) => (bytes >= GB ? `${(bytes / GB).toFixed(1)} GB` : `${Math.round(bytes / MB)} MB`);

/** One process as a holder: `{ pid, name, rssMb, rule, why }`. */
export const procHolder = (p, rule, why) => ({ pid: p.pid, name: label(p.command ?? ""), rssMb: Math.round((p.rssKb ?? 0) / 1024), rule, why });

/** The `count` biggest processes of one fast pass's holders, kept or matched by no rule, each as "<name> (<pid>) <MB> MB: <why>". */
export function biggestHeld({ kept = [], unmatched = [] } = {}, count = REPORT_MARKS.holders) {
	const by = new Map([...unmatched, ...kept].map((h) => [h.pid, h]));
	return [...by.values()]
		.sort((a, b) => b.rssMb - a.rssMb)
		.slice(0, count)
		.map((h) => `${h.name} (${h.pid}) ${h.rssMb} MB: ${h.why ?? "no rule matches it, so it is only named"}`);
}

/**
 * The report part. `act(record)` logs one act and counts it for the day. `sawFast({ kept, unmatched })` and
 * `sawSlow({ kept, unmatched })` hold the last pass's kept holders and those no rule matched: processes as
 * `procHolder`s, folders as `{ path, rule, why }`. `tick({ diskLow, hot, freeBytes })`, once a second, keeps the lowest
 * free disk and writes the disk line when a minute has passed, writes the day line when a
 * day has passed and sends the alert when a state has stayed, telling `onAlert(state)`; it gives the promise of what it
 * started, or null. `stop()` ends what runs with no line and no alert.
 */
export function createReport({ log = () => {}, notify = platform.notify, onAlert = () => {}, now = Date.now, marks = REPORT_MARKS, sizes = sizesOf }) {
	let dayFrom = now();
	let acts = {};
	const last = { fast: { kept: [], unmatched: [] }, slow: { kept: [], unmatched: [] } };
	const since = { diskLow: null, hot: null };
	let alertedAt = -Infinity;
	// The memory-spell alert keeps its own hour, so a disk alert never hides it.
	let memAlertedAt = -Infinity;
	let busy = null;
	const halt = new AbortController();
	let disk = { from: now(), lowestBytes: null };

	const biggestFolders = async (list) => {
		const by = await sizes(list.map((f) => f.path), { signal: halt.signal });
		return list
			.map((f) => ({ ...f, bytes: by.get(f.path) ?? 0 }))
			.sort((a, b) => b.bytes - a.bytes)
			.slice(0, marks.holders);
	};
	const biggestProcs = (list) => [...list].sort((a, b) => b.rssMb - a.rssMb).slice(0, marks.holders);

	const day = async () => {
		const to = now();
		const unmatched = { folders: (await biggestFolders(last.slow.unmatched)).map(({ path, bytes }) => ({ path, bytes })), processes: biggestProcs(last.fast.unmatched).map(({ pid, name, rssMb }) => ({ pid, name, rssMb })) };
		if (halt.signal.aborted) return;
		log({ day: { from: new Date(dayFrom).toISOString(), to: new Date(to).toISOString(), acts, unmatched } });
		dayFrom = to;
		acts = {};
	};

	const alert = async (what) => {
		alertedAt = now();
		const lines = [];
		if (what.diskLow) for (const f of await biggestFolders(last.slow.kept)) lines.push(`${f.path} ${size(f.bytes)}: ${f.why}`);
		if (what.hot) for (const p of biggestProcs(last.fast.kept)) lines.push(`${p.name} (${p.pid}) ${p.rssMb} MB: ${p.why}`);
		if (halt.signal.aborted) return;
		const state = [what.diskLow && "free disk stays low", what.hot && "the Mac stays hot"].filter(Boolean).join(" and ");
		const body = `${state[0].toUpperCase()}${state.slice(1)}. Biggest kept: ${lines.length ? lines.join("; ") : "none known"}`;
		log({ alert: { state, holders: lines } });
		onAlert(state);
		await notify({ title: "Swarm Janitor", body });
	};

	const memAlert = async () => {
		memAlertedAt = now();
		const lines = biggestHeld(last.fast);
		const state = "memory stays hot";
		log({ alert: { state, holders: lines } });
		onAlert(state);
		await notify({ title: "Swarm Janitor", body: `Memory stays hot and nothing is left to end. Biggest kept: ${lines.length ? lines.join("; ") : "none known"}` });
	};

	const run = (fn) => {
		busy = (async () => {
			try {
				await fn();
			} catch (e) {
				log({ report: "failed", error: String(e?.message ?? e), class: errorClass("report", e) });
			} finally {
				busy = null;
			}
		})();
		return busy;
	};

	return {
		act(record) {
			log({ act: record });
			if (!record.done) return;
			const sum = (acts[record.rule] ??= { count: 0, freedBytes: 0, freedMb: 0 });
			sum.count++;
			sum.freedBytes += record.freedBytes ?? 0;
			sum.freedMb += record.freedMb ?? 0;
		},
		sawFast(seen) {
			last.fast = seen;
		},
		sawSlow(seen) {
			last.slow = seen;
		},
		tick({ diskLow, hot, freeBytes, memStays = false }) {
			const t = now();
			if (Number.isFinite(freeBytes)) disk.lowestBytes = Math.min(disk.lowestBytes ?? freeBytes, freeBytes);
			if (t - disk.from >= marks.diskEveryMs) {
				if (disk.lowestBytes !== null) log({ disk: { lowestBytes: disk.lowestBytes } });
				disk = { from: t, lowestBytes: null };
			}
			since.diskLow = diskLow ? (since.diskLow ?? t) : null;
			since.hot = hot ? (since.hot ?? t) : null;
			if (busy) return null;
			if (t - dayFrom >= marks.dayMs) return run(day);
			const stays = { diskLow: since.diskLow !== null && t - since.diskLow >= marks.staysMs, hot: since.hot !== null && t - since.hot >= marks.staysMs };
			if ((stays.diskLow || stays.hot) && t - alertedAt >= marks.alertEveryMs) return run(() => alert(stays));
			if (memStays && t - memAlertedAt >= marks.alertEveryMs) return run(memAlert);
			return null;
		},
		settled: () => busy ?? Promise.resolve(),
		/** Ends a running measure of the holders, so a stop never waits for it: on a full disk it takes minutes. */
		stop() {
			halt.abort();
			return busy ?? Promise.resolve();
		},
	};
}
