// `swarmjanitor report --before`: the numbers of the old tools, Virama and Trash Panda, for one window, read from their
// own logs, so the week before the swap can be set beside the weeks after it. A number a log does not hold prints as
// unknown, never as zero. After `swarmjanitor retire` the logs are read from the copies it kept in ~/.swarmjanitor/old/.
//
//   Virama       <home>/.virama/log.jsonl (and .1): verdict lines (hot spells and their cause), the processes it ended
//                or paused, and its safety-check alerts.
//   Trash Panda  <home>/.trash-panda/removals.jsonl: one line per removed item, its kind and size, kept 30 days;
//                history.jsonl (and .1): one line per run (free space, the warnings it showed as a Mac alert), which
//                rotates within days; events.jsonl: free space each time it crossed a mark.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { HOUR_MS } from "./hourly.mjs";

export const WINDOW_DAYS = 7;
export const DAY_MS = 86_400_000;
const GIB = 1024 ** 3;
// A log whose first line is this much after the window start covers only part of the window.
const SLACK_MS = 3_600_000;
/** Whether a log whose first line is at `first` covers only part of a window that starts at `from`. */
export const startsLate = (first, from) => first > from + SLACK_MS;
/** Seconds of the span [start, end] that lie inside the window [from, to], rounded. */
export const clipSeconds = (start, end, from, to) => Math.round((Math.min(end, to) - Math.max(start, from)) / 1000);

/** The JSON lines of a log and its one rotated copy, oldest first; a line that does not parse is skipped. */
export function readLog(path) {
	const out = [];
	for (const p of [`${path}.1`, path]) {
		let text;
		try {
			text = readFileSync(p, "utf8");
		} catch {
			continue;
		}
		for (const line of text.split("\n")) {
			if (!line.trim()) continue;
			try {
				const v = JSON.parse(line);
				// A cut-off write can leave `null` or a bare number: only an object is a log line.
				if (v !== null && typeof v === "object" && !Array.isArray(v)) out.push(v);
			} catch {}
		}
	}
	return out;
}

/**
 * Reads the two tools' logs under a home folder: the copies `swarmjanitor retire` kept in ~/.swarmjanitor/old/<tool>/
 * when they are there, else the tool's own folder.
 */
export function readOldLogs(home) {
	const log = (tool, name) => {
		const kept = join(home, ".swarmjanitor", "old", tool, name);
		return readLog(existsSync(kept) ? kept : join(home, `.${tool}`, name));
	};
	return { virama: log("virama", "log.jsonl"), runs: log("trash-panda", "history.jsonl"), removals: log("trash-panda", "removals.jsonl"), events: log("trash-panda", "events.jsonl") };
}

const timeOfLine = (l) => Date.parse(l.at ?? l.finishedAt ?? l.startedAt);

// Lowest and highest of a list by loop: a spread of a long list overflows the call stack.
export const least = (xs) => xs.reduce((a, b) => (b < a ? b : a));
export const most = (xs) => xs.reduce((a, b) => (b > a ? b : a));

/**
 * The hours of the window [from, to) that hold a line of the log, or that a known spell ({ start, end } in ms) spans:
 * each counts as 1/24 of a day.
 */
export function coveredHoursOf(lines, { from, to }, timeOf = timeOfLine, spells = []) {
	const hours = new Set(lines.map(timeOf).filter((t) => t >= from && t < to).map((t) => Math.floor((t - from) / HOUR_MS)));
	for (const s of spells) {
		const last = Math.floor((Math.min(s.end, to - 1) - from) / HOUR_MS);
		for (let h = Math.floor((Math.max(s.start, from) - from) / HOUR_MS); h <= last; h++) hours.add(h);
	}
	return hours.size;
}
/** Whether a log reaches into the window [from, to): at least one of its lines is inside it, so a gap in the log is not coverage. */
export const covers = (lines, win, timeOf = timeOfLine, spells = []) => coveredHoursOf(lines, win, timeOf, spells) > 0;
/** Days (one decimal) for a count of covered hours. */
export const coveredDaysOf = (hours) => Math.round((hours / 24) * 10) / 10;
/** "3 of 7 days", or hours when the log covers under a day: the one wording of both reports. */
export const coverageText = (days, hours, windowDays) => (days > 0 || !hours ? `${days} of ${windowDays} days` : `${hours} ${hours === 1 ? "hour" : "hours"} of ${windowDays} days`);

/** The first and last time a log holds (`timeOf` reads a line's time), or null for an empty log. */
export function span(lines, timeOf = timeOfLine) {
	const ts = lines.map(timeOf).filter(Number.isFinite);
	if (!ts.length) return null;
	return { first: least(ts), last: most(ts) };
}

/**
 * The hot spells in Virama's verdict lines: a hot verdict starts one with its cause, the next cool verdict ends it.
 * A new life (its `start` line, or its first verdict, `initial`) ends an open spell at the last line before it, so its length is a lower
 * bound; a spell still open at the end of the log ends at its last line.
 */
export function hotSpells(lines) {
	const spells = [];
	let cur = null;
	let lastAt = null;
	for (const l of lines) {
		const t = timeOfLine(l);
		if (!Number.isFinite(t)) continue;
		if (cur && l.action === "start") {
			cur.end = lastAt;
			spells.push(cur);
			cur = null;
		}
		if (l.action === "verdict") {
			if (cur && (l.initial || l.verdict !== "hot")) {
				cur.end = l.initial ? lastAt : t;
				spells.push(cur);
				cur = null;
			}
			if (l.verdict === "hot" && !cur) cur = { cause: l.cause, start: t };
		}
		lastAt = t;
	}
	if (cur) spells.push({ ...cur, end: lastAt });
	return spells;
}

/** Processes Virama ended and paused, by the same rules as its own incident count. */
function processCounts(lines) {
	let ended = 0;
	let paused = 0;
	for (const l of lines) {
		const result = l.result ?? "";
		if (l.action === "end-dead-work" && /ended orphan|force-ended/.test(result)) ended += l.processes ?? 0;
		if ((l.action === "end-leftover-tests" || l.action === "end-idle-tool-servers") && result !== "dry-run" && l.processes > 0) ended += l.processes;
		if ((l.action === "pause-bulk" || l.action === "cap-pause") && /^paused/.test(result)) paused += l.processes ?? 0;
	}
	return { ended, paused };
}

/**
 * The before numbers for the window [from, to) in ms. Each number is null when the log that would hold it does not
 * reach into the window; `partial` names each log that starts after the window does.
 */
export function beforeNumbers({ virama, runs, removals = [], events }, { from, to }) {
	const inside = (l) => {
		const t = timeOfLine(l);
		return t >= from && t < to;
	};
	const win = { from, to };
	const partial = [];
	// The four old logs, named once: the late-start notes and the covers lines both read this list.
	const old = [["Virama's log", virama], ["Trash Panda's removal log", removals], ["Trash Panda's run history", runs], ["Trash Panda's event log", events]];
	// Virama writes a verdict line only when the verdict changes, so a hot spell that spans the window leaves no line in it.
	const spellSpans = hotSpells(virama).filter((s) => s.start < to && s.end >= from);
	const spells = spellSpans.map((s) => ({ cause: s.cause, sec: clipSeconds(s.start, s.end, from, to) }));
	const logs = old.map(([log, lines]) => {
		const coveredHours = coveredHoursOf(lines, win, timeOfLine, lines === virama ? spellSpans : []);
		return { log, coveredDays: coveredDaysOf(coveredHours), coveredHours, missing: lines.length === 0 };
	});
	for (const [log, lines] of old) {
		if (covers(lines, win) && startsLate(span(lines).first, from)) partial.push({ log, from: span(lines).first });
	}
	const vSpan = span(virama);
	const hSpan = span(runs);
	const rSpan = span(removals);
	const eSpan = span(events);

	let memory = null;
	let cpu = null;
	let ended = null;
	let paused = null;
	let alertsVirama = null;
	const viramaCovers = covers(virama, win);
	if (viramaCovers || spells.length) {
		const of = (cause) => {
			const these = spells.filter((s) => s.cause === cause);
			// A loop, never a spread: a long log holds far more spells than a call can take as arguments.
			let longestSec = null;
			for (const s of these) if (longestSec === null || s.sec > longestSec) longestSec = s.sec;
			return { count: these.length, longestSec };
		};
		memory = of("memory");
		cpu = of("cpu");
	}
	// The other counts come from lines, so with no line in the window they stay unknown, never zero.
	if (viramaCovers) {
		({ ended, paused } = processCounts(virama.filter(inside)));
		alertsVirama = virama.filter((l) => inside(l) && l.action === "safety-check" && l.alert === true).length;
	}

	// Free space is known only from a reading inside the window.
	const free = [...runs.filter(inside).flatMap((r) => [r.freeBefore, r.freeAfter]), ...events.filter(inside).map((e) => e.freeBytes)].filter(Number.isFinite);
	const lowestFreeBytes = free.length ? least(free) : null;
	let freedBytes = null;
	let unsized = null;
	let removed = null;
	if (covers(removals, win)) {
		const items = removals.filter(inside);
		freedBytes = items.reduce((n, r) => n + (Number.isFinite(r.bytes) ? r.bytes : 0), 0);
		unsized = items.filter((r) => !Number.isFinite(r.bytes)).length;
		const byKind = {};
		for (const r of items) byKind[r.kind] = (byKind[r.kind] ?? 0) + 1;
		removed = { total: items.length, byKind };
	}
	const alertsTrashPanda = covers(runs, win) ? runs.filter((r) => inside(r) && Array.isArray(r.warnings) && r.warnings.length > 0).length : null;

	const firsts = [vSpan, hSpan, rSpan, eSpan].filter(Boolean).map((x) => x.first);
	const covered = spells.length > 0 || logs.some((l) => l.coveredHours > 0);
	return { from, to, covered, firstAt: firsts.length ? least(firsts) : null, memory, cpu, lowestFreeBytes, freedBytes, unsized, ended, paused, removed, alerts: { virama: alertsVirama, trashPanda: alertsTrashPanda }, partial, logs };
}

export const UNKNOWN = "unknown";
export const stamp = (ms) => `${new Date(ms).toISOString().slice(0, 16).replace("T", " ")} UTC`;
export const gb = (bytes) => `${(bytes / GIB).toFixed(1)} GB`;
/**
 * The line a report prints when its logs hold nothing for the window; `what` is the logs, `verb` is "has" or "have".
 * Logs that began before the window end hold entries, just none in it; only logs with no entries at all have no history.
 */
export const noHistory = (what, firstAt, to, verb = "has") => {
	if (firstAt != null && firstAt < to) return `${what[0].toUpperCase()}${what.slice(1)} ${verb} no entries in this window; ${verb === "has" ? "it" : "they"} began ${stamp(firstAt)}.`;
	return `No history exists yet: ${what} ${firstAt == null ? `${verb} no entries` : `began ${stamp(firstAt)}`}.`;
};

/** 45 s, 4 min 10 s, 2 h 5 min. */
export function duration(sec) {
	if (sec < 60) return `${sec} s`;
	if (sec < 3600) return `${Math.floor(sec / 60)} min ${sec % 60} s`;
	return `${Math.floor(sec / 3600)} h ${Math.floor((sec % 3600) / 60)} min`;
}

export const spellsLine = (s) => (s === null ? UNKNOWN : s.count === 0 ? "0" : `${s.count}, longest ${duration(s.longestSec)}`);
export const known = (n, show = String) => (n === null || n === undefined ? UNKNOWN : show(n));

/** The report as text, one number a line. */
export function formatBefore(n) {
	const days = Math.round(((n.to - n.from) / DAY_MS) * 10) / 10;
	const kinds = n.removed ? Object.entries(n.removed.byKind).sort((a, b) => b[1] - a[1]).map(([k, c]) => `${k} ${c}`) : [];
	const { virama, trashPanda } = n.alerts;
	const alerts =
		virama === null && trashPanda === null
			? UNKNOWN
			: `${virama === null || trashPanda === null ? UNKNOWN : virama + trashPanda} (Trash Panda run warnings ${known(trashPanda)}, Virama ${known(virama)}; Trash Panda's low-disk alerts are not logged)`;
	const head = ["Before Swarm Janitor: Virama and Trash Panda, from their logs", `Window: ${stamp(n.from)} to ${stamp(n.to)} (${days} days)`];
	const coverLines = n.logs.map((l) => `${l.log} covers: ${coverageText(l.coveredDays, l.coveredHours, days)}${l.missing ? " (no log)" : ""}`);
	if (!n.covered) return `${[...head, noHistory("the old tools' logs", n.firstAt, n.to, "have"), ...coverLines].join("\n")}\n`;
	const lines = [
		...head,
		`Memory-hot spells: ${spellsLine(n.memory)}`,
		`CPU-hot spells: ${spellsLine(n.cpu)}`,
		`Lowest free disk: ${known(n.lowestFreeBytes, gb)}`,
		`Space freed: ${known(n.freedBytes, gb)}${n.unsized ? ` and ${n.unsized} items of unknown size` : ""}`,
		`Processes ended: ${known(n.ended)}`,
		`Processes paused: ${known(n.paused)}`,
		`Items removed: ${n.removed === null ? UNKNOWN : `${n.removed.total}${kinds.length ? ` (${kinds.join(", ")})` : ""}`}`,
		`Alerts sent: ${alerts}`,
		...coverLines,
		...n.partial.map((p) => `Note: ${p.log} starts ${stamp(p.from)}, so its numbers cover only that part of the window.`),
	];
	return `${lines.join("\n")}\n`;
}

/**
 * The window from `--from` and `--to` (any date Date.parse reads): with neither, the 7 days up to now; with one, the
 * 7 days after `--from` or before `--to`. Returns { from, to } in ms, or { error }.
 */
export function windowOf(args, now = Date.now()) {
	const value = (name) => {
		const i = args.indexOf(name);
		return i >= 0 ? args[i + 1] : undefined;
	};
	const parse = (name) => {
		const v = value(name);
		if (v === undefined) return undefined;
		const t = Date.parse(v);
		return Number.isFinite(t) ? t : NaN;
	};
	let from = parse("--from");
	let to = parse("--to");
	if (Number.isNaN(from) || Number.isNaN(to)) return { error: "--from and --to need a date, such as 2026-12-21 or 2026-12-21T09:00:00-05:00" };
	if (from === undefined && to === undefined) to = now;
	if (from === undefined) from = to - WINDOW_DAYS * DAY_MS;
	if (to === undefined) to = from + WINDOW_DAYS * DAY_MS;
	if (from >= to) return { error: "--from must be before --to" };
	return { from, to };
}
