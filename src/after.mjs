// `swarmjanitor report --since <time>`: what Swarm Janitor did on this Mac over the proof window, read from its own
// engine log (engine.log in the settings folder, and .1), beside the old tools' numbers for the 7 days before the swap
// (src/before.mjs). A number the log does not hold prints as unknown, never as zero.
//
//   spells    memorySpell and cpuSpell lines: how many touch the window and the longest, cut to the window.
//   disk      disk lines (one a minute, the lowest free space in it): the lowest.
//   acts      act lines that were done: space freed by removals, memory freed by ended processes, processes ended and
//             paused, items removed by rule.
//   alerts    alert lines (free disk stays low, the Mac stays hot) and canary lines with a lost canary: each sent one
//             notification.
//   itself    self lines (one a minute): its highest and median resident memory, its mean and highest CPU.
//   canaries  canary lines: canaries planted and lost.

import { join } from "node:path";
import { label } from "./names.mjs";
import { WINDOW_DAYS, duration, formatBefore, readLog } from "./before.mjs";

const DAY_MS = 86_400_000;
// Lowest and highest of a list by loop: a spread of a long list overflows the call stack.
const least = (xs) => xs.reduce((a, b) => (b < a ? b : a));
const most = (xs) => xs.reduce((a, b) => (b > a ? b : a));
const HOUR_MS = 3_600_000;
const GIB = 1024 ** 3;
const MB = 1048576;
// A log whose first line is this much after the window start covers only part of the window.
const SLACK_MS = 3_600_000;
// Relief names a process as respawning when it is seen again this soon after its end (RELIEF.respawnMs).
const BACK_MS = 10 * 60_000;

/** The engine's log lines, oldest first. */
export const readEngineLog = (dir) => readLog(join(dir, "engine.log"));

const timeOf = (l) => Date.parse(l.at);

/** Spells `{ start, end }` (ISO) cut to the window: how many and the longest in seconds. */
function spellNumbers(spells, { from, to }) {
	const secs = spells
		.map((s) => ({ start: Date.parse(s.start), end: Date.parse(s.end) }))
		.filter((s) => Number.isFinite(s.start) && Number.isFinite(s.end) && s.start < to && s.end >= from)
		.map((s) => Math.round((Math.min(s.end, to) - Math.max(s.start, from)) / 1000));
	return { count: secs.length, longestSec: secs.length ? most(secs) : null };
}

/** The spells of `kind` that touch the window as points `{ kind, start, end, seconds }`, the seconds cut to the window, oldest first. */
export function spellPoints(lines, kind, { from, to }) {
	return lines
		.map((l) => l[`${kind}Spell`])
		.filter(Boolean)
		.map((s) => ({ kind, start: s.start, end: s.end, s: Date.parse(s.start), e: Date.parse(s.end) }))
		.filter((p) => Number.isFinite(p.s) && Number.isFinite(p.e) && p.s < to && p.e >= from)
		.map((p) => ({ kind, start: p.start, end: p.end, seconds: Math.round((Math.min(p.e, to) - Math.max(p.s, from)) / 1000), at: p.s }));
}

const median = (xs) => {
	const s = [...xs].sort((a, b) => a - b);
	return s.length % 2 ? s[(s.length - 1) / 2] : Math.round(((s[s.length / 2 - 1] + s[s.length / 2]) / 2) * 10) / 10;
};


/**
 * The act lines (`{ at, act }`, done ones, the whole log) whose thing came back within a day: a folder made again at
 * the same path and removed again, or a process of the same rule and name ended again. Such an act won nothing, so its
 * amount is taken out of the total; only the last act of a chain counts, and only if nothing comes back after it.
 */
export function cameBack(lines) {
	const keyOf = (a) => (a.subject === "process" ? `process:${a.rule}:${String(a.target).replace(/^\d+\s*/, "")}` : `folder:${a.target}`);
	const acts = lines.filter((l) => l.act?.done && (l.act.act === "remove" || l.act.act === "end") && Number.isFinite(timeOf(l))).map((l) => ({ line: l, t: timeOf(l), key: keyOf(l.act) }));
	acts.sort((a, b) => a.t - b.t);
	const next = new Map();
	const back = new Set();
	for (let i = acts.length - 1; i >= 0; i--) {
		const later = next.get(acts[i].key);
		if (later !== undefined && later - acts[i].t <= DAY_MS) back.add(acts[i].line);
		next.set(acts[i].key, acts[i].t);
	}
	return back;
}

/**
 * The after numbers for the window [from, to) in ms. Every number is null when the log does not reach into the
 * window; the lowest free disk is null also when no disk line is in it (an engine from before disk lines).
 * `partial` is the log's first time when it starts after the window does.
 */
export function afterNumbers(lines, { from, to }) {
	const ts = lines.map(timeOf).filter(Number.isFinite);
	// One loop, never a spread: a full engine log holds far more lines than a call can take as arguments.
	let first = Infinity;
	let last = -Infinity;
	for (const t of ts) {
		if (t < first) first = t;
		if (t > last) last = t;
	}
	const covers = ts.length > 0 && first < to && last >= from;
	const partial = covers && first > from + SLACK_MS ? first : null;
	const none = { from, to, firstAt: ts.length ? first : null, covered: false, coveredDays: 0, coveredHours: 0, freedCpuPct: null, memory: null, cpu: null, lowestFreeBytes: null, freedBytes: null, freedMb: null, ended: null, paused: null, removed: null, alerts: null, self: null, canaries: null, partial: null };
	if (!covers) return none;
	// Days the engine really logged: each hour of the window that holds a log line counts as 1/24 of a day.
	const hours = new Set(ts.filter((t) => t >= from && t < to).map((t) => Math.floor((t - from) / HOUR_MS)));
	const coveredDays = Math.round((hours.size / 24) * 10) / 10;

	// A spell line is written at its end, so one that started in the window and ended after it is still read.
	const memory = spellNumbers(lines.filter((l) => l.memorySpell).map((l) => l.memorySpell), { from, to });
	const cpu = spellNumbers(lines.filter((l) => l.cpuSpell).map((l) => l.cpuSpell), { from, to });
	const inside = lines.filter((l) => {
		const t = timeOf(l);
		return t >= from && t < to;
	});

	const free = inside.map((l) => l.disk?.lowestBytes).filter(Number.isFinite);
	const back = cameBack(lines);
	const acts = inside.map((l) => l.act).filter((a) => a?.done);
	// An ended process that came back freed nothing: a respawning line for its command, within BACK_MS after its end.
	const backs = lines.filter((l) => l.relief === "respawning" && typeof l.name === "string").map((l) => ({ name: label(l.name), t: timeOf(l) }));
	const respawned = (l) => {
		const name = String(l.act.target).replace(/^\d+\s*\((.*)\)$/, "$1");
		const t = timeOf(l);
		return backs.some((b) => b.name === name && b.t >= t && b.t - t <= BACK_MS);
	};
	const won = inside.filter((l) => l.act?.done && !back.has(l) && !(l.act.act === "end" && respawned(l))).map((l) => l.act);
	const byKind = {};
	for (const a of acts) if (a.act === "remove") byKind[a.rule] = (byKind[a.rule] ?? 0) + 1;
	const removes = acts.filter((a) => a.act === "remove");
	// A process the log says it ended more than once (same target) is one process.
	const once = (list) => [...new Map(list.filter((a) => a.act === "end").map((a) => [a.target ?? a, a])).values()];
	const endedOnce = once(acts);

	const stays = inside.filter((l) => l.alert).length;
	const canaryRuns = inside.map((l) => l.canary).filter((c) => Number.isFinite(c?.planted));
	const lost = canaryRuns.filter((c) => Array.isArray(c.lost) && c.lost.length > 0);

	const self = inside.map((l) => l.self).filter(Boolean);
	const mem = self.map((s) => s.peakMb ?? s.rssMb).filter(Number.isFinite);
	const rss = self.map((s) => s.rssMb).filter(Number.isFinite);
	const cpuPct = self.map((s) => s.cpuPct).filter(Number.isFinite);

	return {
		from,
		to,
		firstAt: first,
		covered: true,
		coveredDays,
		coveredHours: hours.size,
		memory,
		cpu,
		lowestFreeBytes: free.length ? least(free) : null,
		freedBytes: won.filter((a) => a.act === "remove").reduce((n, a) => n + (Number.isFinite(a.freedBytes) ? a.freedBytes : 0), 0),
		// The CPU the ended processes were using, in percent of one core, summed: null until some end line carries it.
		freedCpuPct: lines.some((l) => l.act?.act === "end" && Number.isFinite(l.act.freedCpuPct)) ? Math.round(once(won).reduce((n, a) => n + (Number.isFinite(a.freedCpuPct) ? a.freedCpuPct : 0), 0) * 10) / 10 : null,
		freedMb: once(won).reduce((n, a) => n + (Number.isFinite(a.freedMb) ? a.freedMb : 0), 0),
		ended: endedOnce.length,
		paused: acts.filter((a) => a.act === "pause").length,
		removed: { total: removes.length, byKind },
		alerts: { total: stays + lost.length, stays, canary: lost.length },
		self: mem.length
			? { peakMb: most(mem), medianMb: rss.length ? median(rss) : null, meanCpuPct: cpuPct.length ? Math.round((cpuPct.reduce((n, p) => n + p, 0) / cpuPct.length) * 100) / 100 : null, peakCpuPct: cpuPct.length ? most(cpuPct) : null }
			: null,
		canaries: { runs: canaryRuns.length, planted: canaryRuns.reduce((n, c) => n + c.planted, 0), lost: lost.reduce((n, c) => n + c.lost.length, 0) },
		partial,
	};
}

const UNKNOWN = "unknown";
const noHistory = (what, firstAt) => `No history exists yet: ${what} ${firstAt === null ? "has no entries" : `began ${stamp(firstAt)}`}.`;
const stamp = (ms) => `${new Date(ms).toISOString().slice(0, 16).replace("T", " ")} UTC`;
const gb = (bytes) => `${(bytes / GIB).toFixed(1)} GB`;
const known = (n, show = String) => (n === null || n === undefined ? UNKNOWN : show(n));
const spellsLine = (s) => (s === null ? UNKNOWN : s.count === 0 ? "0" : `${s.count}, longest ${duration(s.longestSec)}`);

/** The after numbers as text, one number a line, in the order of the before report. */
export function formatAfter(n, { mac = null } = {}) {
	const days = Math.round(((n.to - n.from) / DAY_MS) * 10) / 10;
	const kinds = n.removed ? Object.entries(n.removed.byKind).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([k, c]) => `${k} ${c}`) : [];
	const s = n.self;
	const head = [
		`Swarm Janitor${mac ? ` on ${mac}` : ""}, from its engine log`,
		`Window: ${stamp(n.from)} to ${stamp(n.to)} (${days} days)`,
		`Engine log covers: ${n.coveredDays > 0 || !n.coveredHours ? `${n.coveredDays} of ${days} days` : `${n.coveredHours} ${n.coveredHours === 1 ? "hour" : "hours"} of ${days} days`}`,
	];
	if (!n.covered || !n.coveredHours) return `${[...head, noHistory("the engine log", n.firstAt)].join("\n")}\n`;
	const lines = [
		...head,
		`Memory-hot spells: ${spellsLine(n.memory)}`,
		`CPU-hot spells: ${spellsLine(n.cpu)}`,
		`Lowest free disk: ${known(n.lowestFreeBytes, gb)}`,
		`Space freed: ${known(n.freedBytes, gb)}${n.freedMb ? ` (and ${gb(n.freedMb * MB)} of memory from ended processes)` : ""}`,
		`Processes ended: ${known(n.ended)}`,
		`Processes paused: ${known(n.paused)}`,
		`Items removed: ${n.removed === null ? UNKNOWN : `${n.removed.total}${kinds.length ? ` (${kinds.join(", ")})` : ""}`}`,
		`Alerts sent: ${n.alerts === null ? UNKNOWN : `${n.alerts.total} (stays low or hot ${n.alerts.stays}, canary lost ${n.alerts.canary})`}`,
		`Own memory: ${s === null ? UNKNOWN : `highest ${s.peakMb} MB, median ${known(s.medianMb)} MB`}`,
		`Own CPU: ${s === null || s.meanCpuPct === null ? UNKNOWN : `mean ${s.meanCpuPct}% of one core, highest minute ${s.peakCpuPct}%`}`,
		`Canaries lost: ${n.canaries === null ? UNKNOWN : `${n.canaries.lost} of ${n.canaries.planted} planted in ${n.canaries.runs} runs`}`,
		...(n.partial ? [`Note: the engine log starts ${stamp(n.partial)}, so its numbers cover only that part of the window.`] : []),
	];
	return `${lines.join("\n")}\n`;
}

/** The whole report: this Mac's after numbers, then the old tools' before numbers. */
export const formatReport = ({ mac, after, before }) => `${formatAfter(after, { mac })}\n${formatBefore(before)}`;

/**
 * The windows from `--since` (the swap, the proof window's start) and `--to` (default now), any date Date.parse
 * reads: the proof window [since, to), and the before window, the 7 days up to `--since`. Returns { after, before }
 * in ms, or { error }.
 */
export function windowsOf(args, now = Date.now()) {
	const value = (name) => {
		const i = args.indexOf(name);
		return i >= 0 ? args[i + 1] : undefined;
	};
	const since = Date.parse(value("--since") ?? "");
	if (!Number.isFinite(since)) return { error: "report --since needs a date, such as 2026-12-21 or 2026-12-21T09:00:00-05:00" };
	const toArg = value("--to");
	const to = toArg === undefined ? now : Date.parse(toArg);
	if (!Number.isFinite(to)) return { error: "--to needs a date, such as 2026-12-28" };
	if (since >= to) return { error: "--since must be before --to" };
	return { after: { from: since, to }, before: { from: since - WINDOW_DAYS * DAY_MS, to: since } };
}
