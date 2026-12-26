/**
 * src/api.mjs — the engine's read-only API for the dashboard, written in docs/api/openapi.json.
 *
 * JSON over HTTP on a local socket, `api.sock` in the settings folder (mode 0600: only this user opens it). No network
 * port. Every read is a GET and comes from what the engine already keeps (its own state, status.json, report.json,
 * history.jsonl); a read starts no walk and no process, and a file is read again only when its stat changed. The one
 * action is `POST /v1/run`: it starts one normal pass (src/run-now.mjs) and answers at once.
 *
 * Every answer holds `apiVersion`, `cursor` and `changed`. A reader that sends `since=<the cursor it saw>` for the same
 * read gets `{ changed: false }` and nothing else while the data is the same. Lists take `limit` (1 to 200, 50 by
 * default) and `after` (the `next` of the last page).
 */

import { chmodSync, existsSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { afterNumbers, readEngineLog, spellPoints } from "./after.mjs";
import { readHistory } from "./history.mjs";
import { HOUR_MS } from "./hourly.mjs";
import { reportFile } from "./report.mjs";
import { STATES, statusFile } from "./status.mjs";

// Exported on purpose: the version of the written API contract (docs/api/openapi.json), a public value for clients and tests.
export const API_VERSION = "1.4.0";
export const apiSocket = (dir) => join(dir, "api.sock");

const MINUTE_MS = 60_000;
// The scorecard's windows, each ending now.
const WINDOWS = [["6h", 6 * HOUR_MS], ["1d", 24 * HOUR_MS], ["1w", 7 * 24 * HOUR_MS], ["1mo", 30 * 24 * HOUR_MS]];
// What the engine does not record yet: each is null, never zero, until a line for it exists in the log.
const NOT_MEASURED = { right: null, wrong: null, missed: null, unclassifiedGb: null };
const MEASURED = ["diskFreedBytes", "memoryFreedMb", "cpuFreed", "ownMemoryMb", "ownCpuPct", "processesStopped", "stepIns", "hotTimes"];
const WHY = {
	clearable: "the judge lets it go now",
	backstop: "no owner is known and it changed lately: it goes once unchanged since the last restart or for the idle days",
	never: "protected, or not safe to touch: no rule clears it",
	kept: "kept for now: its owner is alive or unread, it is in use, it holds unsaved work, or its rule is off",
};

/** The plain kind of each rule that clears folders, for a dashboard that shows what a run would do. A rule not listed is "other". */
const PLAIN_KINDS = {
	worktrees: ["worktrees", "Old worktrees and copies"],
	"plain-copies": ["worktrees", "Old worktrees and copies"],
	"session-scratch": ["leftovers", "Leftovers of finished sessions"],
	"gone-session-leftover": ["leftovers", "Leftovers of finished sessions"],
	"finished-board-runs": ["leftovers", "Leftovers of finished sessions"],
	"listed-run-folders": ["leftovers", "Leftovers of finished sessions"],
	"gone-job-app": ["leftovers", "Leftovers of finished sessions"],
	"dev-caches": ["caches", "Caches and downloads that can be built again"],
	"module-caches": ["caches", "Caches and downloads that can be built again"],
	"uv-cache-entries": ["caches", "Caches and downloads that can be built again"],
	"playwright-browsers": ["caches", "Caches and downloads that can be built again"],
	"rebuildable-folders": ["caches", "Caches and downloads that can be built again"],
	"idle-node-modules": ["caches", "Caches and downloads that can be built again"],
	"chrome-copies": ["caches", "Caches and downloads that can be built again"],
	"claude-vm-images": ["caches", "Caches and downloads that can be built again"],
	"temp-entries": ["temp", "Temporary files"],
	"private-tmp-folders": ["temp", "Temporary files"],
	"no-rule-folder": ["temp", "Temporary files"],
	"test-folders": ["tests", "Folders of finished test runs"],
	"dead-test-runs": ["tests", "Folders of finished test runs"],
	"orphan-test-run": ["tests", "Folders of finished test runs"],
};
const plainKind = (rule) => PLAIN_KINDS[rule] ?? ["other", "Other folders"];
/** The periods of `counts`, newest window each: the last hour, the last 24 hours and the last 7 days. */
const PERIODS = [["hour", HOUR_MS], ["day", 24 * HOUR_MS], ["week", 7 * 24 * HOUR_MS]];
const RUN_ANSWERS = {
	started: { status: 202, started: true, waits: false, message: "A pass started now." },
	waits: { status: 202, started: false, waits: true, message: "The Mac is too hot for a pass: it waits and starts when the Mac is cool." },
	running: { status: 409, started: false, waits: false, message: "A pass is running: nothing was started." },
};

class Refused extends Error {
	constructor(status, code, message) {
		super(message);
		this.status = status;
		this.code = code;
	}
}

const stamp = (file) => {
	try {
		const s = statSync(file);
		return `${s.mtimeMs}:${s.size}:${s.ino}`;
	} catch {
		return "none";
	}
};
const readJson = (file) => {
	try {
		return JSON.parse(readFileSync(file, "utf8"));
	} catch {
		return null;
	}
};
const num = (n) => (Number.isFinite(n) ? n : null);

/** `{ limit, after }` of a query, refusing what is not a number in range. */
function pageOf(q) {
	const limit = q.get("limit") === null ? 50 : Number(q.get("limit"));
	const after = q.get("after") === null ? 0 : Number(q.get("after"));
	if (!Number.isInteger(limit) || limit < 1 || limit > 200) throw new Refused(400, "bad-limit", "limit is a whole number from 1 to 200");
	if (!Number.isInteger(after) || after < 0) throw new Refused(400, "bad-after", "after is the next of the last page");
	return { limit, after };
}
const paged = (list, { limit, after }, extra = {}) => ({ items: list.slice(after, after + limit), next: after + limit < list.length ? String(after + limit) : null, total: list.length, ...extra });
const oneOf = (q, name, allowed, fallback) => {
	const v = q.get(name) ?? fallback;
	if (!allowed.includes(v)) throw new Refused(400, `bad-${name}`, `${name} is one of ${allowed.join(", ")}`);
	return v;
};

/**
 * The API over the settings folder `dir`. `state()` gives the engine's live state `{ version, commit, startedAt,
 * verdict, reading, self }`. `run()` starts a pass and gives "started", "waits" or "running". `answer(path, query)` gives `{ status, body }`; `listen()` and `close()` run the socket.
 */
export function createApi({ dir, state, run = null, now = Date.now }) {
	const epoch = now();
	const cursors = new Map();
	let counter = 0;
	// A resource's cursor goes up only when what it answers changes, so a reader's `since` can match it.
	const cursorOf = (name, fingerprint) => {
		const c = cursors.get(name);
		if (c && c.fingerprint === fingerprint) return c.cursor;
		const cursor = `${epoch}-${++counter}`;
		cursors.set(name, { fingerprint, cursor });
		return cursor;
	};
	let historyKey = null;
	let historyLines = [];
	const history = () => {
		const key = `${stamp(join(dir, "history.jsonl"))}|${stamp(join(dir, "history.jsonl.1"))}`;
		if (key !== historyKey) {
			historyKey = key;
			historyLines = readHistory(dir);
		}
		return historyLines;
	};

	let logKey = null;
	let logLines = [];
	const engineLog = () => {
		const key = `${stamp(join(dir, "engine.log"))}|${stamp(join(dir, "engine.log.1"))}`;
		if (key !== logKey) {
			logKey = key;
			logLines = readEngineLog(dir);
		}
		return logLines;
	};

	const reads = {
		state() {
			const s = state();
			const r = s.reading ?? {};
			const self = s.self ?? {};
			return {
				data: {
					engine: { version: s.version ?? null, commit: s.commit ?? null, startedAt: s.startedAt ?? null, rssMb: num(self.rssMb), cpuPct: num(self.cpuPct), hourPct: num(self.hourPct) },
					verdict: s.verdict === "hot" ? "hot" : "cool",
					disk: { freeBytes: num(r.freeBytes), freePct: num(r.freePct), low: Boolean(s.diskLow) },
					memory: { pressure: r.pressure ?? null },
					cpu: { pct: num(r.cpuPct) },
				},
			};
		},
		space(q) {
			const by = oneOf(q, "by", ["agent", "session", "kind"], "agent");
			const status = readJson(statusFile(dir));
			const groups = new Map();
			for (const row of status?.rows ?? []) {
				const key = row[by] ?? "unknown";
				const zero = () => Object.fromEntries(STATES.map((st) => [st, 0]));
				const g = groups.get(key) ?? { key, counts: zero(), bytes: zero(), sized: zero() };
				for (const st of STATES) {
					g.counts[st] += row.counts?.[st] ?? 0;
					g.bytes[st] += num(row.bytes?.[st]) ?? 0;
					g.sized[st] += num(row.sized?.[st]) ?? 0;
				}
				groups.set(key, g);
			}
			const list = [...groups.values()].sort((a, b) => (a.key < b.key ? -1 : 1));
			return { page: list, by, data: { by, walkedAt: status?.at ?? null } };
		},
		items(q) {
			const group = oneOf(q, "group", STATES, "clearable");
			const status = readJson(statusFile(dir));
			const list = [];
			let omitted = 0;
			for (const row of status?.rows ?? []) {
				for (const [i, path] of (row[group] ?? []).entries()) list.push({ path, agent: row.agent ?? null, session: row.session ?? null, kind: row.kind, reason: (typeof row.reasons?.[row.why?.[group]?.[i]] === "string" && row.reasons[row.why[group][i]]) || WHY[group] });
				omitted += Math.max(0, (row.counts?.[group] ?? 0) - (row[group]?.length ?? 0));
			}
			return { page: list, data: { group, omitted, walkedAt: status?.at ?? null } };
		},
		history(q) {
			const by = oneOf(q, "by", ["hour", "maker"], "hour");
			const hours = q.get("hours") === null ? 24 : Number(q.get("hours"));
			if (!Number.isInteger(hours) || hours < 1 || hours > 720) throw new Refused(400, "bad-hours", "hours is a whole number from 1 to 720");
			const from = Math.floor(now() / HOUR_MS) * HOUR_MS - (hours - 1) * HOUR_MS;
			const sums = new Map();
			for (const line of history()) {
				const at = Date.parse(line.at);
				if (!(at >= from)) continue;
				for (const [rule, v] of Object.entries(line.rules)) {
					const key = by === "hour" ? new Date(Math.floor(at / HOUR_MS) * HOUR_MS).toISOString() : rule;
					const s = sums.get(key) ?? { candidates: 0, goes: 0 };
					s.candidates += Math.max(0, Number(v?.candidates) || 0);
					s.goes += Math.max(0, Number(v?.goes) || 0);
					sums.set(key, s);
				}
			}
			const list = [...sums.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([key, s]) => ({ [by]: key, ...s }));
			return { page: list, data: { by, hours } };
		},
		plan() {
			const status = readJson(statusFile(dir));
			const kinds = new Map();
			for (const row of status?.rows ?? []) {
				const things = row.counts?.clearable ?? 0;
				if (!things) continue;
				const [kind, label] = plainKind(row.kind);
				const k = kinds.get(kind) ?? { kind, label, things: 0, bytes: 0, sized: 0 };
				k.things += things;
				k.bytes += num(row.bytes?.clearable) ?? 0;
				k.sized += num(row.sized?.clearable) ?? 0;
				kinds.set(kind, k);
			}
			const list = [...kinds.values()].sort((a, b) => (a.kind < b.kind ? -1 : 1));
			const sum = (f) => list.reduce((n, k) => n + k[f], 0);
			return { data: { madeAt: status?.at ?? null, things: sum("things"), bytes: sum("bytes"), sized: sum("sized"), kinds: list } };
		},
		counts() {
			const status = readJson(statusFile(dir));
			// An agent is a session an owner reader knew. It runs while a folder of it is kept for its live owner; it has stopped
			// and is not cleared yet while none is and a folder of it still waits to go.
			const sessions = new Map();
			for (const row of status?.rows ?? []) {
				if (row.session == null) continue;
				const key = JSON.stringify([row.agent ?? null, row.session]);
				const s = sessions.get(key) ?? { alive: 0, waiting: 0 };
				s.alive += row.alive ?? 0;
				s.waiting += (row.counts?.clearable ?? 0) + (row.counts?.backstop ?? 0);
				sessions.set(key, s);
			}
			const agents = { running: 0, stopped: 0, walkedAt: status?.at ?? null };
			for (const s of sessions.values()) {
				if (s.alive > 0) agents.running++;
				else if (s.waiting > 0) agents.stopped++;
			}
			const to = now();
			const periods = PERIODS.map(([period, ms]) => ({ period, cleared: 0, steppedIn: 0, from: to - ms }));
			// Real acts only (the engine log's done acts, as the scorecard reads them): a removal is a thing cleared, an ended
			// process counts once however often the log says it ended, and every act is one step in.
			const ended = new Set();
			for (const line of engineLog()) {
				const a = line.act;
				if (!a?.done) continue;
				const at = Date.parse(line.at);
				const clears = a.act === "remove" || a.act === "end";
				if (!clears && a.act !== "pause") continue;
				for (const p of periods) {
					if (at < p.from || at > to) continue;
					if (a.act === "end") {
						const k = `${p.period}|${a.target}`;
						if (ended.has(k)) continue;
						ended.add(k);
					}
					if (clears) p.cleared++;
					p.steppedIn++;
				}
			}
			return { data: { agents, periods: periods.map(({ from, ...p }) => p) } };
		},
		scorecard() {
			// Every number comes from afterNumbers, the one the proof command `report --since` prints, so the two agree.
			const to = Math.floor(now() / MINUTE_MS) * MINUTE_MS;
			const lines = engineLog();
			const windows = WINDOWS.map(([window, ms]) => {
				const range = { from: to - ms, to };
				const n = afterNumbers(lines, range);
				const hot = n.covered ? [...spellPoints(lines, "memory", range), ...spellPoints(lines, "cpu", range)].sort((a, b) => a.at - b.at).map(({ at, ...p }) => p) : null;
				const numbers = { ...NOT_MEASURED, ...Object.fromEntries(MEASURED.map((k) => [k, null])) };
				if (n.covered) Object.assign(numbers, { diskFreedBytes: n.freedBytes, memoryFreedMb: n.freedMb, cpuFreed: n.freedCpuPct, ownMemoryMb: n.self?.peakMb ?? null, ownCpuPct: n.self?.meanCpuPct ?? null, processesStopped: n.ended, stepIns: n.ended + n.paused + n.removed.total, hotTimes: n.memory.count + n.cpu.count });
				return { window, from: new Date(range.from).toISOString(), to: new Date(to).toISOString(), numbers, hot };
			});
			return { data: { windows } };
		},
		cleared(q) {
			// The line-by-line history is OSS-5020's: until it is kept the list is empty, which the dashboard shows as nothing yet.
			const period = oneOf(q, "period", ["today", "7d", "30d", "all"], "7d");
			return { page: [], data: { period, disk: [] } };
		},
		totals() {
			const saved = readJson(reportFile(dir));
			const acts = Object.entries(saved?.acts ?? {})
				.map(([rule, a]) => ({ rule, count: num(a?.count) ?? 0, freedBytes: num(a?.freedBytes) ?? 0, freedMb: num(a?.freedMb) ?? 0 }))
				.sort((a, b) => (a.rule < b.rule ? -1 : 1));
			const total = acts.reduce((t, a) => ({ count: t.count + a.count, freedBytes: t.freedBytes + a.freedBytes, freedMb: t.freedMb + a.freedMb }), { count: 0, freedBytes: 0, freedMb: 0 });
			return { data: { since: Number.isFinite(saved?.dayFrom) ? new Date(saved.dayFrom).toISOString() : null, acts, total } };
		},
	};
	const ROUTES = { "/v1/state": "state", "/v1/space": "space", "/v1/items": "items", "/v1/history": "history", "/v1/totals": "totals", "/v1/cleared": "cleared", "/v1/scorecard": "scorecard", "/v1/plan": "plan", "/v1/counts": "counts" };

	function answer(path, q = new URLSearchParams()) {
		try {
			const name = ROUTES[path];
			if (!name) throw new Refused(404, "not-found", "no such read");
			const page = ["state", "totals", "scorecard", "plan", "counts"].includes(name) ? null : pageOf(q);
			const r = reads[name](q);
			// The cursor follows the whole data, never the page asked for, so a reader's `since` holds across pages.
			const fingerprint = JSON.stringify([r.data, r.page ?? null]);
			const cursor = cursorOf(`${name}?${q.get("by") ?? ""}${q.get("group") ?? ""}${q.get("period") ?? ""}${q.get("hours") ?? ""}`, fingerprint);
			const head = { apiVersion: API_VERSION, cursor };
			if (q.get("since") === cursor) return { status: 200, body: { ...head, changed: false } };
			return { status: 200, body: { ...head, changed: true, at: new Date(now()).toISOString(), ...r.data, ...(r.page ? paged(r.page, page) : {}) } };
		} catch (e) {
			if (!(e instanceof Refused)) throw e;
			return { status: e.status, body: { error: { code: e.code, message: e.message } } };
		}
	}

	/** The action: starts one pass (or says why not) and answers at once. */
	function start() {
		if (!run) return { status: 501, body: { error: { code: "no-run", message: "this engine cannot start a pass" } } };
		const result = run();
		const { status, ...answer } = RUN_ANSWERS[result];
		return { status, body: { apiVersion: API_VERSION, result, ...answer, at: new Date(now()).toISOString() } };
	}

	const server = createServer((req, res) => {
		let out;
		try {
			const url = new URL(req.url, "http://local");
			if (url.pathname === "/v1/run") out = req.method === "POST" ? start() : { status: 405, body: { error: { code: "post-only", message: "starts a pass: POST" } }, allow: "POST" };
			else out = req.method === "GET" ? answer(url.pathname, url.searchParams) : { status: 405, body: { error: { code: "read-only", message: "reads only: GET" } }, allow: "GET" };
		} catch (e) {
			out = { status: 500, body: { error: { code: "failed", message: String(e?.message ?? e) } } };
		}
		const text = JSON.stringify(out.body);
		res.writeHead(out.status, { "content-type": "application/json", "content-length": Buffer.byteLength(text), ...(out.status === 405 && { allow: out.allow ?? "GET" }) });
		res.end(text);
	});
	server.keepAliveTimeout = 1000;
	server.maxConnections = 8;
	// A bad request or a socket error never reaches the engine.
	server.on("clientError", (_e, socket) => socket.destroy());
	server.on("error", () => {});

	return {
		answer,
		file: apiSocket(dir),
		/** Starts the socket (an old file of a dead engine goes first: the engine holds the lock). Resolves true when it listens. */
		listen: () =>
			new Promise((resolve) => {
				const file = apiSocket(dir);
				try {
					if (existsSync(file)) rmSync(file, { force: true });
				} catch {}
				server.once("error", () => resolve(false));
				server.listen(file, () => {
					try {
						chmodSync(file, 0o600);
					} catch {}
					resolve(true);
				});
			}),
		close: () =>
			new Promise((resolve) => {
				server.closeAllConnections?.();
				server.close(() => resolve());
				rmSync(apiSocket(dir), { force: true });
			}),
	};
}
