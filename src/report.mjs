/**
 * src/report.mjs — what the engine tells a person, and when.
 *
 *   act line    each act, done or refused: `{ act: { act, subject, target, rule, why, maker, done, freedBytes | freedMb } }`;
 *               `maker` is `{ app, company, type, source, agent, session }`, each `unknown` when nothing shows it (src/makers.mjs).
 *               A folder's space is its listed size just before it went (the rise in free disk when its files are shared); a process's memory is its private footprint, null when unreadable. An act that comes back within a day leaves the saved sums (`cameBack`).
 *   day line    once a day: `{ day: { from, to, acts, unknownShare?, unmatched } }`, the acts summed by rule (count and space or
 *               memory freed, and `unknownBytes`: the freed space whose app is unknown; `unknownShare` is that share of all of it), and the largest holders no rule matched (folders by size, processes by memory), so new
 *               rules get written.
 *   disk line   once a minute: `{ disk: { lowestBytes } }`, the lowest free disk read in that minute, so
 *               `swarmjanitor report --since` (src/after.mjs) finds the lowest over any window.
 *   alert       one notification when free disk stays low or the Mac stays hot for `staysMs`, naming the 5 biggest
 *               holders kept and why; at most one an hour. A memory spell past its end mark (src/spells.mjs) with
 *               nothing left to end sends its own, "memory stays hot", naming the 5 biggest processes kept or matched
 *               by no rule and why; at most one an hour, on a clock of its own.
 *
 *   state       the start of the day, the acts summed by rule so far and the time of the last alert of each kind are
 *               kept in `report.json` in the settings folder, and the folders no rule matched on the last whole slow
 *               pass in `report-holders.json`, so an engine that restarts goes on with the same day and the same alert
 *               hour: the day line comes 24 hours after the saved start, also when that falls at an engine start.
 *
 * Alerts are for real failures only. An expected skip (a held lock, a missing tool, a kept item) is a log line and
 * never an alert: this file is the one way the loops reach `notify`, and it sends only the stays alert.
 */

import { closeSync, openSync, readFileSync, renameSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { makerOf, UNKNOWN } from "./makers.mjs";
import { realMb } from "./memreader.mjs";
import { errorClass } from "./metrics.mjs";
import { label } from "./names.mjs";
import { platform } from "./platform/index.mjs";

// heldMax: the most kept and unmatched folders one walk hands the report, the first it saw (the rules' finds come
// before the folders no rule found), so a walk of 70,000 folders never holds them all.
// dayWaitMs: how long a day line that is due at an engine start waits for the first fast pass, which names the processes.
export const REPORT_MARKS = { dayMs: 24 * 60 * 60_000, dayWaitMs: 60_000, diskEveryMs: 60_000, staysMs: 10 * 60_000, alertEveryMs: 60 * 60_000, holders: 5, heldMax: 1000 };

/** The report's saved state, in the settings folder. */
export const reportFile = (dir) => join(dir, "report.json");
/** The folders no rule matched on the last whole slow pass, in the settings folder. */
const holdersFile = (dir) => join(dir, "report-holders.json");

const readJson = (file) => {
	try {
		return JSON.parse(readFileSync(file, "utf8"));
	} catch {
		return null;
	}
};
const writeJson = (file, data) => {
	const tmp = `${file}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify(data)}\n`);
	renameSync(tmp, file);
};
/**
 * A time kept as the modified time of an empty file, which a full disk still takes: a state file cannot be written
 * when free disk is low, which is when the alert hour matters. A new file is set to the epoch, which means "never".
 */
const stampFile = (dir, name) => join(dir, `${name}.stamp`);
const readStamp = (file) => {
	try {
		const ms = statSync(file).mtimeMs;
		return ms > 1000 ? ms : null;
	} catch {
		return null;
	}
};
const writeStamp = (file, ms) => {
	try {
		try {
			closeSync(openSync(file, "wx"));
			utimesSync(file, 0, 0);
		} catch (e) {
			if (e?.code !== "EEXIST") throw e;
		}
		utimesSync(file, ms / 1000, ms / 1000);
	} catch {
		// a stamp that cannot be set leaves the saved state to hold the time
	}
};
/** An empty stamp file, set to the epoch ("never"), when none is there yet: a later change of its time needs no new space. */
const ensureStamp = (file) => {
	try {
		closeSync(openSync(file, "wx"));
		utimesSync(file, 0, 0);
	} catch {
		// there already, or the disk cannot take it: the saved state holds the time
	}
};
const count = (n) => (Number.isFinite(n) && n > 0 ? n : 0);
/** The saved sums by rule, each `{ count, freedBytes, freedMb }`; what is not such a sum is left out. */
const savedActs = (by) => {
	const acts = {};
	if (by === null || typeof by !== "object" || Array.isArray(by)) return acts;
	for (const [rule, sum] of Object.entries(by)) if (count(sum?.count)) acts[rule] = { count: sum.count, freedBytes: count(sum.freedBytes), freedMb: count(sum.freedMb), ...(Number.isFinite(sum.unknownBytes) ? { unknownBytes: count(sum.unknownBytes) } : {}) };
	return acts;
};

// An alert with no holder is still real (the state itself is measured); it says why no holder is named.
const NONE_KNOWN = "none known yet: no whole pass has named a kept holder since this engine started";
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
export const procHolder = (p, rule, why) => ({ pid: p.pid, name: label(p.command ?? ""), rssMb: Math.round(realMb(p)), rule, why, maker: makerOf({ subject: "process", command: p.command, rule }) });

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
 * started, or null. `stop()` ends what runs with no line and no alert. With `dir` (the settings folder) the day, its
 * sums and the alert hours are read from there at the start and saved there: after an alert or a day line at once,
 * after an act on the next tick or stop. Without it they live in memory only.
 */
export function createReport({ log = () => {}, notify = platform.notify, onAlert = () => {}, onSizes = () => {}, onAct = () => {}, now = Date.now, marks = REPORT_MARKS, sizes = sizesOf, dir = null }) {
	const began = now();
	const saved = dir ? readJson(reportFile(dir)) : null;
	// A saved time after now (the clock was set back) is not kept: the day or the hour would never end.
	const at = (v) => (Number.isFinite(v) && v <= began ? v : null);
	// The later of the saved state and its stamp: the state file may have failed to save on a full disk.
	const later = (v, name) => {
		const a = at(v);
		const b = dir ? at(readStamp(stampFile(dir, name))) : null;
		return a === null ? b : b === null ? a : Math.max(a, b);
	};
	const stamp = (name, ms) => dir && Number.isFinite(ms) && writeStamp(stampFile(dir, name), ms);
	const savedDay = later(saved?.dayFrom, "day");
	let dayFrom = savedDay ?? began;
	let acts = savedActs(saved?.acts);
	const heldBefore = dir ? readJson(holdersFile(dir)) : null;
	// Until this engine's first whole slow pass, the folders no rule matched are those the last engine saw.
	const last = { fast: { kept: [], unmatched: [] }, slow: { kept: [], unmatched: Array.isArray(heldBefore) ? heldBefore.filter((p) => typeof p === "string").map((path) => ({ path })) : [] } };
	let sawFast = false;
	const since = { diskLow: null, hot: null };
	let alertedAt = later(saved?.alertedAt, "alert") ?? -Infinity;
	// The memory-spell alert keeps its own hour, so a disk alert never hides it.
	let memAlertedAt = later(saved?.memAlertedAt, "mem-alert") ?? -Infinity;
	// The latest alert time of a kind as the stamp file holds it now, which another engine of the same folder may have moved.
	const stamped = (name, own, t) => {
		const v = dir ? readStamp(stampFile(dir, name)) : null;
		return v !== null && v <= t ? Math.max(own, v) : own;
	};
	let unsaved = false;
	// The acts counted today, newest last, by what they were done to: what comes back is taken out of the sums once.
	const counted = new Map();
	const keyOfAct = (record) => (record.subject === "process" ? `process:${String(record.target).replace(/^\d+\s*\((.*)\)$/, "$1")}` : `folder:${record.target}`);
	// A save that fails (a full disk) is a log line and is not tried again until the state next changes.
	const write = (file, data, quiet = false) => {
		try {
			writeJson(file, data);
		} catch (e) {
			if (!quiet) log({ report: "failed", error: String(e?.message ?? e), class: errorClass("report", e) });
		}
	};
	const save = (quiet = false) => {
		unsaved = false;
		if (dir) write(reportFile(dir), { dayFrom, acts, alertedAt: Number.isFinite(alertedAt) ? alertedAt : null, memAlertedAt: Number.isFinite(memAlertedAt) ? memAlertedAt : null }, quiet);
	};
	// The start of the day and the stamp files are written at once, while the disk can still take a new file: an engine that
	// restarts before any act or alert would otherwise start a new day each time, and a full disk takes no new file later.
	if (dir) {
		for (const name of ["day", "alert", "mem-alert"]) ensureStamp(stampFile(dir, name));
		if (savedDay === null) stamp("day", dayFrom);
		save(true);
	}
	let busy = null;
	const halt = new AbortController();
	let disk = { from: now(), lowestBytes: null };

	const biggestFolders = async (list) => {
		const by = await sizes(list.map((f) => f.path), { signal: halt.signal });
		onSizes(by);
		return list
			.map((f) => ({ ...f, bytes: by.get(f.path) ?? 0 }))
			.sort((a, b) => b.bytes - a.bytes)
			.slice(0, marks.holders);
	};
	const biggestProcs = (list) => [...list].sort((a, b) => b.rssMb - a.rssMb).slice(0, marks.holders);

	const day = async () => {
		const to = now();
		const unmatched = { folders: (await biggestFolders(last.slow.unmatched)).map(({ path, bytes }) => ({ path, bytes })), processes: biggestProcs(last.fast.unmatched).map(({ pid, name, rssMb }) => ({ pid, name, rssMb })) };
		// A stop mid-measure still writes the line (sizes not read are 0): a day that never ends in a line is the fault.
		const sums = Object.values(acts);
		const freed = sums.reduce((n, a) => n + (a.freedBytes ?? 0), 0);
		// The share of the day's cleared space whose app nothing showed; left out when no act carried a maker or nothing was freed.
		const share = freed > 0 && sums.some((a) => a.unknownBytes !== undefined) ? sums.reduce((n, a) => n + (a.unknownBytes ?? 0), 0) / freed : null;
		log({ day: { from: new Date(dayFrom).toISOString(), to: new Date(to).toISOString(), acts, ...(share === null ? {} : { unknownShare: Math.round(share * 1000) / 1000 }), unmatched } });
		dayFrom = to;
		acts = {};
		stamp("day", dayFrom);
		save();
	};

	const alert = async (what) => {
		alertedAt = now();
		stamp("alert", alertedAt);
		save();
		const lines = [];
		if (what.diskLow) for (const f of await biggestFolders(last.slow.kept)) lines.push(`${f.path} ${size(f.bytes)}: ${f.why}`);
		if (what.hot) for (const p of biggestProcs(last.fast.kept)) lines.push(`${p.name} (${p.pid}) ${p.rssMb} MB: ${p.why}`);
		if (halt.signal.aborted) return;
		const state = [what.diskLow && "free disk stays low", what.hot && "the Mac stays hot"].filter(Boolean).join(" and ");
		const body = `${state[0].toUpperCase()}${state.slice(1)}. Biggest kept: ${lines.length ? lines.join("; ") : NONE_KNOWN}`;
		log({ alert: { state, holders: lines } });
		onAlert(state);
		await notify({ title: "Swarm Janitor", body });
	};

	const memAlert = async () => {
		memAlertedAt = now();
		stamp("mem-alert", memAlertedAt);
		save();
		const lines = biggestHeld(last.fast);
		const state = "memory stays hot";
		log({ alert: { state, holders: lines } });
		onAlert(state);
		await notify({ title: "Swarm Janitor", body: `Memory stays hot and nothing is left to end. Biggest kept: ${lines.length ? lines.join("; ") : NONE_KNOWN}` });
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

	const count = (record) => {
		if (!record.done) return;
		const sum = (acts[record.rule] ??= { count: 0, freedBytes: 0, freedMb: 0 });
		sum.count++;
		sum.freedBytes += record.freedBytes ?? 0;
		sum.freedMb += record.freedMb ?? 0;
		if (record.act === "remove" || record.act === "end") {
			const key = keyOfAct(record);
			counted.set(key, [...(counted.get(key) ?? []), { rule: record.rule, day: dayFrom, freedBytes: record.freedBytes ?? 0, freedMb: record.freedMb ?? 0 }]);
		}
		// The space whose app nothing showed: the day line gives its share (a record with no maker is not counted).
		if (record.maker) sum.unknownBytes = (sum.unknownBytes ?? 0) + (record.maker.app === UNKNOWN ? (record.freedBytes ?? 0) : 0);
		unsaved = true;
		onAct(record);
	};

	return {
		act(record) {
			log({ act: record });
			count(record);
		},
		/** Many act lines written together (`log.many`, one write), each counted as `act` counts it. */
		acts(records) {
			if (!records.length) return;
			if (log.many) log.many(records.map((record) => ({ act: record })));
			else for (const record of records) log({ act: record });
			records.forEach(count);
		},
		/** What was removed or ended came back within a day (`name` its path or command): the act's amount leaves today's sums. */
		cameBack({ name, folder }) {
			const key = folder ? `folder:${name}` : `process:${label(name)}`;
			const e = (counted.get(key) ?? []).pop();
			const sum = e && e.day === dayFrom ? acts[e.rule] : null;
			if (!sum) return;
			sum.freedBytes = Math.max(0, sum.freedBytes - e.freedBytes);
			sum.freedMb = Math.max(0, sum.freedMb - e.freedMb);
			unsaved = true;
		},
		sawFast(seen) {
			last.fast = seen;
			sawFast = true;
		},
		sawSlow(seen) {
			last.slow = seen;
			if (dir) write(holdersFile(dir), seen.unmatched.map((f) => f.path));
		},
		tick({ diskLow, hot, freeBytes, memStays = false }) {
			const t = now();
			if (unsaved) save();
			if (Number.isFinite(freeBytes)) disk.lowestBytes = Math.min(disk.lowestBytes ?? freeBytes, freeBytes);
			if (t - disk.from >= marks.diskEveryMs) {
				if (disk.lowestBytes !== null) log({ disk: { lowestBytes: disk.lowestBytes } });
				disk = { from: t, lowestBytes: null };
			}
			since.diskLow = diskLow ? (since.diskLow ?? t) : null;
			since.hot = hot ? (since.hot ?? t) : null;
			if (busy) return null;
			// A day that ended while no engine ran is written at the start, once the first fast pass has named the processes.
			if (t - dayFrom >= marks.dayMs && (sawFast || t - began >= (marks.dayWaitMs ?? REPORT_MARKS.dayWaitMs))) return run(day);
			const stays = { diskLow: since.diskLow !== null && t - since.diskLow >= marks.staysMs, hot: since.hot !== null && t - since.hot >= marks.staysMs };
			// The hour is read from the stamp files at the moment of sending, so no other copy of this state lets one through.
			if ((stays.diskLow || stays.hot) && t - stamped("alert", alertedAt, t) >= marks.alertEveryMs) return run(() => alert(stays));
			if (memStays && t - stamped("mem-alert", memAlertedAt, t) >= marks.alertEveryMs) return run(memAlert);
			return null;
		},
		settled: () => busy ?? Promise.resolve(),
		/** Ends a running measure of the holders, so a stop never waits for it: on a full disk it takes minutes. */
		stop() {
			if (unsaved) save();
			halt.abort();
			return busy ?? Promise.resolve();
		},
	};
}
