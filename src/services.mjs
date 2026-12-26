/**
 * src/services.mjs — the services guard: just before the Mac gets hot it pauses the busy Apple background services
 * (photo analysis, the search indexer updater, Siri and contacts) and runs debloat, which switches off the unused ones
 * that can stay off; once the Mac has been cool for 5 unbroken minutes it resumes and restores every one. While the Mac is cool they run as normal. The list starts from mac-os-debloat (MIT,
 * github.com/OleksandrKrupko/mac-os-debloat), cut to what this Mac does not use. It never needs System Integrity
 * Protection off: a service macOS will not let stay off is paused or slowed instead.
 *
 *   warm      CPU over `actCpuPct` (65) for `actCpuMs` (30 seconds), or the kernel's memory pressure off normal.
 *             Hot is over 80 percent for 1 minute (engine.mjs), so the guard acts a little before that.
 *   act       off (debloat): `launchctl disable` (no new start) and the running one ended. pause: SIGSTOP, and slow:
 *             background priority (`taskpolicy -b`), each only for one that is busy (over `busyCpuPct`, 5 percent of
 *             a core, by `ps`). A system daemon goes to the Mac app's named admin helper ("Swarm Janitor:
 *             Pause unused Apple services", mac/Sources/ServicesHelper), or with no helper is only named in the log.
 *   restore   after `coolMs` (5 minutes) of unbroken readings under both marks: enable and start again what ran,
 *             SIGCONT, normal priority, and the helper's undo. A warm reading starts the 5 minutes again.
 *   no flap   two switches are at least `minGapMs` (5 minutes) apart.
 *   record    what it switched is written to `services-acted.json` in the settings folder before it acts. The engine's
 *             stop restores all of it, a start restores what a crashed engine left, and `swarmjanitor services
 *             restore` restores all of it at any time.
 *
 * Settings, in `services.json` in the settings folder: `{ "on": true, "contactsOff": false, "keep": [], "marks": {} }`.
 * Contacts stay on unless `contactsOff` is true: the production Mac's message monitor and dashboard read them.
 */

import { execFile } from "node:child_process";
import { judgeService } from "./judge.mjs";
import { parseJobs } from "./launchd.mjs";
import { readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { errorClass } from "./metrics.mjs";
import { appProgram, findApp, HELPER_OFF } from "./spotlight.mjs";

export const SERVICE_MARKS = { actCpuPct: 65, actCpuMs: 30_000, coolMs: 5 * 60_000, minGapMs: 5 * 60_000, reapplyEveryMs: 30_000, busyCpuPct: 5 };

const LAUNCHCTL = "/bin/launchctl";
const PS = "/bin/ps";
const TASKPOLICY = "/usr/sbin/taskpolicy";

/**
 * The services, each `{ label, how, what }`, `system: true` for a system daemon (the admin helper's), `contacts: true`
 * for the contacts group. `how` is `off` where macOS lets it stay off with protection on, else `pause` for pure
 * background work and `slow` for one a person's action may still call. Kept, never listed: dictation and speech (with the Siri core, assistantd, that dictation shares),
 * FaceTime and iMessage, the developer tools, software updates, the photo library and iCloud Photos.
 */
export const SERVICES = Object.freeze([
	// Siri, the assistant
	{ label: "com.apple.Siri.agent", how: "off", what: "Siri agent" },
	{ label: "com.apple.assistant_service", how: "off", what: "Siri execution" },
	{ label: "com.apple.siriappintentsd", how: "off", what: "Siri app intents" },
	{ label: "com.apple.SiriTTSTrainingAgent", how: "off", what: "Siri voice training" },
	{ label: "com.apple.assistant_cdmd", how: "slow", what: "Siri dialog manager" },
	{ label: "com.apple.siriinferenced", how: "slow", what: "on-device Siri inference" },
	{ label: "com.apple.siriknowledged", how: "pause", what: "Siri knowledge graph" },
	{ label: "com.apple.knowledge-agent", how: "pause", what: "knowledge graph extraction" },
	// Apple Intelligence
	{ label: "com.apple.intelligencecontextd", how: "off", what: "Apple Intelligence context" },
	{ label: "com.apple.intelligencetasksd", how: "off", what: "Apple Intelligence tasks" },
	{ label: "com.apple.mlruntimed", how: "off", what: "federated model evaluation" },
	{ label: "com.apple.textunderstandingd", how: "off", what: "text understanding" },
	{ label: "com.apple.visualintelligenced", how: "off", what: "Visual Intelligence" },
	{ label: "com.apple.callintelligenced", how: "off", what: "call summaries" },
	{ label: "com.apple.intelligenceplatformd", how: "slow", what: "Apple Intelligence platform" },
	{ label: "com.apple.mlhostd", how: "pause", what: "on-device model training" },
	// Photo analysis (the photo library itself stays on)
	{ label: "com.apple.photoanalysisd", how: "pause", what: "photo face and scene analysis" },
	{ label: "com.apple.mediaanalysisd", how: "pause", what: "media analysis" },
	// Search indexer updaters and suggestions (Spotlight search itself stays on)
	{ label: "com.apple.spotlightknowledged.updater", how: "pause", what: "semantic search updater" },
	{ label: "com.apple.parsecd", how: "slow", what: "Siri and Spotlight suggestions" },
	{ label: "com.apple.suggestd", how: "slow", what: "smart suggestions" },
	{ label: "com.apple.duetexpertd", how: "slow", what: "prediction engine" },
	// Contacts: on unless the settings say contactsOff
	{ label: "com.apple.contactsd", how: "off", what: "contacts sync", contacts: true },
	{ label: "com.apple.contacts.postersyncd", how: "off", what: "contact poster sync", contacts: true },
	{ label: "com.apple.contacts.donation-agent", how: "pause", what: "contacts to Siri suggestions", contacts: true },
	// Other unused apps and nags
	{ label: "com.apple.gamed", how: "off", what: "Game Center" },
	{ label: "com.apple.newsd", how: "off", what: "News" },
	{ label: "com.apple.navd", how: "off", what: "commute predictions" },
	{ label: "com.apple.ndoagent", how: "off", what: "new-device outreach" },
	{ label: "com.apple.weatherd", how: "pause", what: "weather" },
	{ label: "com.apple.tipsd", how: "pause", what: "Tips" },
	{ label: "com.apple.helpd", how: "pause", what: "Help indexer" },
	{ label: "com.apple.familycircled", how: "pause", what: "Family Sharing" },
	{ label: "com.apple.followupd", how: "pause", what: "Apple ID nags" },
	{ label: "com.apple.ap.adprivacyd", how: "pause", what: "ad privacy" },
	{ label: "com.apple.ap.promotedcontentd", how: "pause", what: "promoted apps" },
	{ label: "com.apple.geoanalyticsd", how: "pause", what: "location analytics" },
	// System daemons: the admin helper's (mac/Sources/SwarmJanitorCore/Services.swift holds the same list)
	{ label: "com.apple.SubmitDiagInfo", how: "off", what: "diagnostics upload", system: true },
	{ label: "com.apple.analyticsd", how: "pause", what: "diagnostics", system: true },
	{ label: "com.apple.contextstored", how: "pause", what: "context store", system: true },
]);

/** The guard's settings: `services.json` in the settings folder, or the defaults. `SWARMJANITOR_SERVICES=off` (tests) turns it off. */
export function serviceSettings(dir, env = process.env) {
	let s = {};
	try {
		s = JSON.parse(readFileSync(join(dir, "services.json"), "utf8")) ?? {};
	} catch {}
	return {
		on: env.SWARMJANITOR_SERVICES !== "off" && s.on !== false,
		contactsOff: s.contactsOff === true,
		keep: Array.isArray(s.keep) ? s.keep.filter((k) => typeof k === "string") : [],
		marks: { ...SERVICE_MARKS, ...Object.fromEntries(Object.entries(s.marks ?? {}).filter(([k, v]) => k in SERVICE_MARKS && Number.isFinite(v) && v >= 0)) },
	};
}

/** The services this Mac switches: the list less contacts (unless contactsOff) and less every label in `keep`. */
export const serviceList = ({ contactsOff = false, keep = [] } = {}) => SERVICES.filter((s) => (contactsOff || !s.contacts) && !keep.includes(s.label));

export const recordFile = (dir) => join(dir, "services-acted.json");

export function readRecord(dir) {
	try {
		return JSON.parse(readFileSync(recordFile(dir), "utf8"));
	} catch {
		return null;
	}
}

function writeRecord(dir, record) {
	const tmp = `${recordFile(dir)}.${process.pid}.tmp`;
	writeFileSync(tmp, `${JSON.stringify(record)}\n`);
	renameSync(tmp, recordFile(dir));
}

/** `ps -o pid=,%cpu=`: pid to its CPU in percent of one core. */
export function parseCpu(text) {
	const cpu = new Map();
	for (const line of String(text ?? "").split("\n")) {
		const [pid, pct] = line.trim().split(/\s+/);
		if (/^\d+$/.test(pid) && Number.isFinite(Number(pct))) cpu.set(Number(pid), Number(pct));
	}
	return cpu;
}

/** The pids of `pids` over `busyPct` percent of a core now; one `ps` call. */
async function busyPids(pids, busyPct, d) {
	if (!pids.length) return new Set();
	const cpu = parseCpu((await d.run([PS, "-o", "pid=,%cpu=", "-p", pids.join(",")])).out);
	return new Set(pids.filter((p) => (cpu.get(p) ?? 0) > busyPct));
}

/** Runs a program and gives `{ code, out }`; never throws. */
export function exec(argv, { timeoutMs = 30_000 } = {}) {
	return new Promise((done) => {
		execFile(argv[0], argv.slice(1), { encoding: "utf8", timeout: timeoutMs }, (err, out) => done({ code: err ? (typeof err.code === "number" ? err.code : 1) : 0, out: out ?? "" }));
	});
}

const signal = (pid, sig) => {
	try {
		process.kill(pid, sig);
		return true;
	} catch {
		return false;
	}
};

/** The parts the switch reaches; each one injected in tests. */
const defaults = (o) => ({ uid: process.getuid?.(), run: exec, kill: signal, app: findApp(), judge: judgeService, ...o });

/** True when the one judge lets the guard end or pause this service (a keep, or a judge that failed, stops it). */
const allowed = async (d, s, pid) => {
	const v = await d.judge({ label: s.label, pid }).catch(() => ({ keep: "the judge could not answer" }));
	return Boolean(v?.remove) && !v.keep;
};

async function helper(dirn, labels, d) {
	if (!labels.length) return null;
	if (!d.app) return "not installed";
	const r = await d.run([appProgram(d.app), dirn === "off" ? "--services-off" : "--services-on", ...labels], { timeoutMs: 60_000 });
	return r.code === 0 ? "done" : r.code === HELPER_OFF ? "not installed" : `failed: ${r.code}`;
}

/**
 * Switches the list off now. The record is written before each act, so a stop in the middle restores too. Gives the
 * record: `{ at, off: [{label, ran}], paused: [{label, pid}], slowed: [{label, pid}], system: [label], helper }`.
 */
export async function switchOff(dir, list, deps = {}, busyPct = SERVICE_MARKS.busyCpuPct) {
	const d = defaults(deps);
	const pids = parseJobs((await d.run([LAUNCHCTL, "list"])).out);
	const busy = await busyPids(list.map((s) => pids.get(s.label)).filter(Boolean), busyPct, d);
	const rec = { at: new Date(d.now?.() ?? Date.now()).toISOString(), off: [], paused: [], slowed: [], system: list.filter((s) => s.system).map((s) => s.label), helper: null };
	writeRecord(dir, rec);
	for (const s of list.filter((x) => !x.system)) {
		const pid = pids.get(s.label);
		if (s.how === "off") {
			// The judge is asked before the service is turned off, and again before it is ended or paused.
			if (!(await allowed(d, s, pid))) continue;
			const r = await d.run([LAUNCHCTL, "disable", `gui/${d.uid}/${s.label}`]);
			// macOS refused to keep it off: it is paused instead.
			if (r.code !== 0) {
				if (busy.has(pid)) await hold(dir, rec, { ...s, how: "pause" }, pid, d);
				continue;
			}
			rec.off.push({ label: s.label, ran: Boolean(pid) });
			writeRecord(dir, rec);
			if (pid && (await allowed(d, s, pid))) d.kill(pid, "SIGKILL");
		} else if (busy.has(pid)) await hold(dir, rec, s, pid, d);
	}
	rec.helper = await helper("off", rec.system, d);
	writeRecord(dir, rec);
	return rec;
}

/** Pauses or slows one running service, and records it first. */
async function hold(dir, rec, s, pid, d) {
	const into = s.how === "slow" ? rec.slowed : rec.paused;
	if (into.some((x) => x.label === s.label && x.pid === pid)) return;
	if (!(await allowed(d, s, pid))) return;
	into.push({ label: s.label, pid });
	writeRecord(dir, rec);
	if (s.how === "slow") await d.run([TASKPOLICY, "-b", "-p", String(pid)]);
	else d.kill(pid, "SIGSTOP");
}

/**
 * While acted: a busy service (one macOS started again, an off one running anyway, or one that turned busy) is
 * paused or slowed too.
 * Gives the record, or null when there is none (restored by the command).
 */
export async function reapply(dir, list, deps = {}, busyPct = SERVICE_MARKS.busyCpuPct) {
	const d = defaults(deps);
	const rec = readRecord(dir);
	if (!rec) return null;
	const pids = parseJobs((await d.run([LAUNCHCTL, "list"])).out);
	const user = list.filter((x) => !x.system);
	const busy = await busyPids(user.map((s) => pids.get(s.label)).filter(Boolean), busyPct, d);
	for (const s of user) {
		const pid = pids.get(s.label);
		if (!busy.has(pid)) continue;
		const how = s.how === "off" ? "pause" : s.how;
		await hold(dir, rec, { ...s, how }, pid, d);
	}
	return rec;
}

/**
 * Restores everything the record names: enable and start again what ran, SIGCONT and normal priority only for a
 * pid launchd still runs under that label (never a reused pid), and the helper's undo. Removes the record, unless the helper failed: then it keeps the system services still off.
 */
export async function restoreAll(dir, deps = {}) {
	const d = defaults(deps);
	const rec = readRecord(dir);
	if (!rec) return { restored: 0 };
	const pids = parseJobs((await d.run([LAUNCHCTL, "list"])).out);
	let n = 0;
	for (const { label, ran } of rec.off ?? []) {
		if ((await d.run([LAUNCHCTL, "enable", `gui/${d.uid}/${label}`])).code === 0) n++;
		if (ran) await d.run([LAUNCHCTL, "kickstart", `gui/${d.uid}/${label}`]);
	}
	for (const { label, pid } of rec.paused ?? []) if (pids.get(label) === pid && d.kill(pid, "SIGCONT")) n++;
	for (const { label, pid } of rec.slowed ?? []) if (pids.get(label) === pid && (await d.run([TASKPOLICY, "-B", "-p", String(pid)])).code === 0) n++;
	const sys = await helper("on", rec.system ?? [], d);
	// A helper that failed leaves those system services off: keep only them, so the next restore tries again.
	// "not installed" never succeeds later, so that record goes.
	if (sys?.startsWith("failed")) writeRecord(dir, { ...rec, off: [], paused: [], slowed: [], helper: sys });
	else rmSync(recordFile(dir), { force: true });
	return { restored: n, system: rec.system?.length ?? 0, helper: sys };
}

/**
 * The guard. `tick(reading)` once a second with the engine's reading (`{ cpuPct, pressure }`); it decides at once and
 * starts at most one switch, never waiting inside the tick. `settled()` waits for a running switch; `stop()` restores
 * all at the engine's stop.
 */
export function servicesGuard({ dir, now = Date.now, log = () => {}, settings = () => serviceSettings(dir), deps = {} }) {
	// A record at start is what a crashed engine left: the first tick restores it.
	let leftover = Boolean(readRecord(dir));
	let acted = leftover;
	let lastSwitchAt = -Infinity;
	let overSince = null;
	let coolSince = null;
	let lastReapplyAt = -Infinity;
	let running = null;
	const start = (what, job) => {
		running = job()
			.then((line) => line && log({ guard: "services", [what]: line }))
			.catch((e) => log({ guard: "services", error: String(e?.message ?? e), class: errorClass("guard-services", e) }))
			.finally(() => {
				running = null;
			});
	};
	return {
		tick(reading = {}) {
			const t = now();
			const s = settings();
			const m = s.marks;
			const pressed = reading.pressure === "warn" || reading.pressure === "critical";
			const over = reading.cpuPct != null && reading.cpuPct > m.actCpuPct;
			overSince = over ? (overSince ?? t) : null;
			coolSince = !over && !pressed ? (coolSince ?? t) : null;
			const warm = pressed || (overSince !== null && t - overSince >= m.actCpuMs);
			if (running) return;
			if (leftover) {
				leftover = acted = false;
				lastSwitchAt = t;
				return start("restored", async () => ({ why: "engine start", ...(await restoreAll(dir, deps)) }));
			}
			const list = serviceList(s);
			if (!acted && warm && s.on && t - lastSwitchAt >= m.minGapMs) {
				acted = true;
				lastSwitchAt = lastReapplyAt = t;
				const why = pressed ? `memory ${reading.pressure}` : `CPU over ${m.actCpuPct} percent for ${m.actCpuMs / 1000} seconds`;
				start("off", async () => {
					const r = await switchOff(dir, list, { now, ...deps }, m.busyCpuPct);
					return { why, off: r.off.map((x) => x.label), paused: r.paused.map((x) => x.label), slowed: r.slowed.map((x) => x.label), system: r.system, helper: r.helper };
				});
			} else if (acted && coolSince !== null && t - coolSince >= m.coolMs && t - lastSwitchAt >= m.minGapMs) {
				acted = false;
				lastSwitchAt = t;
				start("restored", async () => ({ why: `cool for ${m.coolMs / 60_000} minutes`, ...(await restoreAll(dir, deps)) }));
			} else if (acted && t - lastReapplyAt >= m.reapplyEveryMs) {
				lastReapplyAt = t;
				start("reapplied", async () => {
					// No record: `swarmjanitor services restore` restored all; the gap holds the next act.
					if (!(await reapply(dir, list, deps, m.busyCpuPct))) {
						acted = false;
						lastSwitchAt = now();
					}
					return null;
				});
			}
		},
		acted: () => acted,
		async settled() {
			while (running) await running;
		},
		/** The engine's stop: waits for a running switch, then restores everything still switched. */
		async stop() {
			while (running) await running;
			leftover = acted = false;
			if (!readRecord(dir)) return;
			try {
				log({ guard: "services", restored: { why: "engine stop", ...(await restoreAll(dir, deps)) } });
			} catch (e) {
				log({ guard: "services", error: String(e?.message ?? e), class: errorClass("guard-services", e) });
			}
		},
	};
}
