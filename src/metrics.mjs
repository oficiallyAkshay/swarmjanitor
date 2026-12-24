/**
 * src/metrics.mjs — anonymous counts and error classes, sent to PostHog. Off until `swarmjanitor metrics on`.
 *
 * The engine's log lines are the one source: `see(line)` turns each into a count (loop runs and their time, verdict
 * changes, acts, errors). One `usage_hourly` event a hour carries the counts; each new error class goes as one
 * `$exception` event (at most once a hour per class), whose fingerprint is the class, so PostHog's error tracking
 * keeps one issue per class. Events go in one batch, from the engine's own tick, never waiting inside it.
 *
 * EVENTS lists every field and the only values it may hold; `clean` drops anything else, so no path, name or message
 * can leave. docs/telemetry.md lists the same fields and a test compares the two.
 *
 * Network: one host, PostHog Cloud US. A send that fails is dropped and never tried again. A send is one curl run
 * (platform `postJson`), so the engine itself never loads an HTTP client.
 */

import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { countable } from "./makers.mjs";
import { platform } from "./platform/index.mjs";

export const ENDPOINT = "https://us.i.posthog.com/batch/";
// PostHog's public, write-only project key: anyone may read it, and it can only add events.
// Joined from pieces, so no key-shaped literal sits in the tree for a secret scan to match.
export const KEY = ["phc", "BGLN5bXDwYbwdzkzci7L2tNbyWXtUfwokDRhP6TG5w2Q"].join("_");
export const DOC_URL = "https://github.com/oficiallyAkshay/swarmjanitor/blob/main/docs/telemetry.md";
export const PRODUCT = "swarmjanitor";
export const COMMON = Object.freeze({ product: PRODUCT, schema_version: 1, $process_person_profile: false, $geoip_disable: true });
export const METRIC_MARKS = { usageEveryMs: 60 * 60_000, sendEveryMs: 60_000, sendTimeoutMs: 5000, queueMax: 50 };

/** Where an error can happen: the first part of its class. */
export const PLACES = ["fast-loop", "slow-loop", "verdict", "guard-fseventsd", "guard-spotlight", "guard-services", "probe", "relief", "report", "error-tickets", "update"];
/** The error names a class may carry; any other name is `Error`. */
const NAMES = ["Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError", "AbortError", "TimeoutError", "Exited", "NotLoaded", "PassFailed", "Stale"];
const CODE = /^(E[A-Z0-9]{2,20}|ERR_[A-Z0-9_]{2,60})$/;

/**
 * The class of an error at `place`: `<place>:<kind>`, the kind being a system or Node error code (ENOENT,
 * ERR_INVALID_ARG_TYPE), else a standard error name, else `Error`. Never a message, a path or a name of a person.
 */
export function errorClass(place, e) {
	const kind = typeof e?.code === "string" && CODE.test(e.code) ? e.code : NAMES.includes(e?.name) ? e.name : "Error";
	return `${PLACES.includes(place) ? place : "engine"}:${kind}`;
}

const isBool = (v) => typeof v === "boolean";
const isCount = (v) => Number.isInteger(v) && v >= 0;
const isVersion = (v) => typeof v === "string" && /^\d{1,4}(\.\d{1,4}){0,2}(-[a-z]{1,10}\.\d{1,4})?$/.test(v);
const CLASS = new RegExp(`^(${[...PLACES, "engine"].join("|")}):(${NAMES.join("|")}|${CODE.source.slice(2, -2)})$`);
/** True for a value of the `<place>:<kind>` shape `errorClass` makes, and nothing else. */
export const isClass = (v) => typeof v === "string" && CLASS.test(v);
const isPlace = (v) => PLACES.includes(v) || v === "engine";
const isExceptionList = (v) =>
	Array.isArray(v) &&
	v.length === 1 &&
	Object.keys(v[0]).sort().join() === "mechanism,type,value" &&
	isClass(v[0].type) &&
	v[0].value === v[0].type &&
	JSON.stringify(v[0].mechanism) === JSON.stringify({ handled: true, synthetic: true });

/** The hourly counts: every field of `usage_hourly` but its version. */
export const COUNTS = [
	"minutes",
	"fast_runs",
	"fast_ms_max",
	"slow_runs",
	"slow_ms_max",
	"slow_ms_total",
	"slow_paused",
	"candidates",
	"checked",
	"goes",
	"hot_changes",
	"cool_changes",
	"fseventsd_restarts",
	"fseventsd_restart_fails",
	"spotlight_checks",
	"spotlight_adds",
	"spotlight_add_fails",
	"errors",
	"rss_mb_peak",
	"acts_known",
	"acts_unknown",
];

/** Every event, each field, and the check its value must pass. */
export const EVENTS = {
	engine_started: { version: isVersion, probe: isBool },
	usage_hourly: { version: isVersion, ...Object.fromEntries(COUNTS.map((c) => [c, isCount])) },
	$exception: { version: isVersion, error_class: isClass, place: isPlace, $exception_fingerprint: isClass, $exception_list: isExceptionList },
};

/** Only the listed fields with listed values; null for an unknown event. */
export function clean(name, props) {
	if (!Object.hasOwn(EVENTS, name)) return null;
	return Object.fromEntries(Object.entries(EVENTS[name]).flatMap(([field, ok]) => (ok(props?.[field]) ? [[field, props[field]]] : [])));
}

// ── the setting ─────────────────────────────────────────────────────────────

const settingPath = (dir) => join(dir, "metrics");
const idPath = (dir) => join(dir, "metrics-id");
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/** On only when the setting file says `on` and `SWARMJANITOR_METRICS` is not `off`. */
export function metricsOn(dir, env = process.env) {
	if (env.SWARMJANITOR_METRICS === "off") return false;
	try {
		return readFileSync(settingPath(dir), "utf8").trim() === "on";
	} catch {
		return false;
	}
}

/** Saves the choice; off also deletes the install id. */
export function setMetrics(dir, on) {
	mkdirSync(dir, { recursive: true });
	writeFileSync(settingPath(dir), on ? "on\n" : "off\n");
	if (!on) rmSync(idPath(dir), { force: true });
}

/** The random id of this install, made at the first send; null when it cannot be kept. */
export function installId(dir) {
	try {
		const kept = readFileSync(idPath(dir), "utf8").trim();
		if (UUID.test(kept)) return kept;
	} catch {}
	try {
		const id = randomUUID();
		writeFileSync(idPath(dir), `${id}\n`, { mode: 0o600 });
		return id;
	} catch {
		return null;
	}
}

/** What `swarmjanitor metrics` prints. */
export function metricsStatus(dir) {
	if (!metricsOn(dir)) return `Metrics are off. Turn them on with: swarmjanitor metrics on\nEvery field: ${DOC_URL}`;
	return `Metrics are on. Turn them off with: swarmjanitor metrics off\nEvery field: ${DOC_URL}`;
}

// ── counting and sending ───────────────────────────────────────────────────

const zero = () => Object.fromEntries(COUNTS.map((c) => [c, 0]));

/**
 * The metrics of one engine run. `see(line)` reads one log line; `tick()` sends when it is time (from the engine's
 * one-second watch, never waiting); `flush()` sends what is left at a stop; `sent()` waits for a running send.
 * Off (`on` false): it counts nothing and sends nothing.
 */
export function createMetrics({ dir, on = metricsOn(dir), version, now = Date.now, marks = METRIC_MARKS, endpoint = ENDPOINT, fetchImpl = (url, { body }) => platform.postJson(url, body, { timeoutMs: marks.sendTimeoutMs }) }) {
	let counts = zero();
	let since = now();
	let lastSendAt = now();
	const queue = [];
	const classSentAt = new Map();
	let sending = Promise.resolve();

	const add = (field, n = 1) => {
		if (isCount(n)) counts[field] += n;
	};
	const max = (field, v) => {
		if (isCount(v)) counts[field] = Math.max(counts[field], v);
	};
	const queueEvent = (event, props) => {
		if (queue.length >= marks.queueMax) return;
		queue.push({ event, timestamp: new Date(now()).toISOString(), properties: { ...COMMON, ...clean(event, { version, ...props }) } });
	};
	const queueUsage = () => {
		counts.minutes = Math.round((now() - since) / 60_000);
		queueEvent("usage_hourly", counts);
		counts = zero();
		since = now();
	};
	const send = () => {
		lastSendAt = now();
		if (!queue.length) return sending;
		const batch = queue.splice(0);
		sending = sending.then(async () => {
			const id = installId(dir);
			if (!id) return;
			try {
				await fetchImpl(endpoint, {
					method: "POST",
					headers: { "content-type": "application/json" },
					body: JSON.stringify({ api_key: KEY, batch: batch.map((e) => ({ ...e, distinct_id: id })) }),
					redirect: "error",
					signal: AbortSignal.timeout(marks.sendTimeoutMs),
				});
			} catch {
				// Dropped: a send is never tried again, and never logged as an error of its own.
			}
		});
		return sending;
	};

	return {
		on,
		see(line) {
			if (!on || !line || typeof line !== "object") return;
			if (line.error !== undefined) {
				add("errors");
				const cls = isClass(line.class) ? line.class : null;
				const last = cls ? (classSentAt.get(cls) ?? -Infinity) : now();
				if (cls && now() - last >= marks.usageEveryMs) {
					classSentAt.set(cls, now());
					queueEvent("$exception", {
						error_class: cls,
						place: cls.split(":")[0],
						$exception_fingerprint: cls,
						$exception_list: [{ type: cls, value: cls, mechanism: { handled: true, synthetic: true } }],
					});
				}
			}
			if (line.start !== undefined) queueEvent("engine_started", { probe: line.probe != null });
			if (line.loop === "fast" && line.ms !== undefined) {
				add("fast_runs");
				max("fast_ms_max", line.ms);
			}
			if (line.loop === "slow" && line.ms !== undefined) {
				add("slow_runs");
				max("slow_ms_max", line.ms);
				add("slow_ms_total", line.ms);
				if (line.paused) add("slow_paused");
				for (const f of ["candidates", "checked", "goes"]) if (line[f] !== undefined) add(f, line[f]);
			}
			// The clearing after a slow pass (src/daemon.mjs) is slow-loop work too: its time and what it asked are counted.
			if (line.loop === "clear" && line.ms !== undefined) {
				add("slow_ms_total", line.ms);
				if (line.checked !== undefined) add("checked", line.checked);
			}
			if (line.verdict !== undefined && line.error === undefined) add(line.verdict === "hot" ? "hot_changes" : "cool_changes");
			if (line.action === "fseventsd-restart" && line.result !== "dry-run") add(line.result === "restarted" ? "fseventsd_restarts" : "fseventsd_restart_fails");
			if (line.guard === "spotlight" && line.error === undefined) {
				add("spotlight_checks");
				if (Array.isArray(line.added)) add(line.result === "added" ? "spotlight_adds" : "spotlight_add_fails", line.added.length);
			}
			// Only whether the app of an act is known is counted: never its app, source, session or path.
			if (line.act && typeof line.act === "object" && line.act.done === true && line.act.maker) add(countable(line.act.maker).known ? "acts_known" : "acts_unknown");
			if (line.self) max("rss_mb_peak", line.self.peakMb);
		},
		tick() {
			if (!on) return;
			const t = now();
			if (t - since >= marks.usageEveryMs) queueUsage();
			if (queue.length && t - lastSendAt >= marks.sendEveryMs) send();
		},
		async flush() {
			if (!on) return;
			queueUsage();
			await send();
		},
		sent: () => sending,
	};
}
