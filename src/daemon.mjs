/**
 * src/daemon.mjs — the one background process (`swarmjanitor run`), which launchd keeps alive
 * (io.github.swarmjanitor.engine). It holds the lock, starts the kernel reader once, and runs the engine's watch
 * every second. A second start finds the lock held by a live process and exits; a lock left by a dead one is taken.
 * The holder reads the lock on each tick and stops if it no longer names it, so two starts at once leave one.
 *
 * A session's end hook runs `swarmjanitor session-end --pid <its pid>`, which leaves a notice; the watch starts the
 * slow loop once that process has exited.
 *
 * The standing guards (guards.mjs) tick on the same watch: fseventsd is restarted past 200 MB, and the slow loop
 * walks nothing while it stays over that; code folders are kept out of Spotlight, checked every hour; and the unused
 * Apple services are switched off a little before the Mac is hot, then restored after 5 cool minutes and at every stop (services.mjs).
 *
 * The fast loop's hot or cool verdict goes to `verdict` in the settings folder (one word and a newline, replaced whole
 * at each change and every 10 seconds), so other tools can run less while the Mac is hot; a file older than a few of
 * those writes means the engine is down.
 *
 * Each loop run, verdict change, act and error is one log line (stdout, JSON), and the same lines feed the anonymous
 * counts sent to PostHog when metrics are on (metrics.mjs, docs/telemetry.md).
 * Each hour the canary self-test (canary.mjs) plants its canaries and runs the slow loop at once, on the canaries
 * alone; after the run it logs one canary line. A lost canary stops the slow loop's removals until a person runs `swarmjanitor resume`.
 * The engine names the commit it runs in its start and self lines. A start on a commit the canary has not yet tested
 * (an update, kept in the cache as `testedOn`) runs the self-test at once, halted or not; when every canary survives on
 * the new code the halt is lifted and the canary line says so. At start it also brings the update job's file up to
 * date (setup.mjs `refreshUpdateJob`), so an install set up with an older job checks for a new main every 5 minutes.
 * Beside its lock it writes the code it started from (`engine.json`, `{ pid, code }`): the update job restarts the
 * engine whenever the installed copy differs, also when another program pulled the copy.
 * Each minute it reads the commit of its code folder again; once the folder is at another commit (another program pulled
 * it before the update job ran) it stops with code 75 and launchd starts it on the new code.
 * When the last plant and the last walk began is kept in the cache (`canaryAt`, `walkedAt`), so a restart plants no
 * canary before its hour and walks for no low disk within 15 minutes of the last walk. The last Spotlight check is
 * kept there too (`spotlightAt`), so a restart does not find the code folders again within the hour.
 *
 * Each minute it logs a self line with its own memory and CPU, and the peak since the last hour line, kept in
 * `self-peak.json` across a restart. Over 150 MB it stops with code 75, and launchd starts
 * it again fresh: it never holds more than that for longer than one second. A stop ends a running walk at its next item,
 * and a running measure of the biggest holders too, and no loop starts after it. launchd starts the next engine only once
 * this process has gone, so a stop waits at most 10 seconds for what still runs, names what it left, and exits.
 *
 * Both loops run every registered rule (src/rules.mjs, one file each in src/rules/): the fast loop the process rules
 * on each process list, the slow loop the folder rules' finders. The user's `rules.json` in the settings folder
 * switches rules and sets marks, read again at each loop when it changed. A rule that does not load is refused and
 * named in the log, and the engine runs the rest. One judge decides every candidate by the same questions; every folder
 * in the temp, scratch and code folders is judged even when no rule matches, and a process no rule matches is only
 * named. The fast line also names the largest processes no rule matched (`unmatched`), which are never ended.
 *
 * What the judge lets go goes through relief (relief.mjs): all waste on every run, largest first, then rebuildables
 * only while memory (fast loop) or disk (slow loop) is pressed, until 1 minute back under its mark; paused work
 * resumes when cool, and what comes back within 10 minutes is only named. While CPU is hot the bulk-work rules
 * (lower-bulk-work, pause-bulk-work) slow and pause bulk work through the one judge; each CPU-hot spell logs one
 * `cpuSpell` line when it ends. Every act goes through one queue (act.mjs `realAct`): a process is ended, paused,
 * slowed, lowered or resumed by its id and start time, a folder removed only while it is the folder judged, and each
 * act is logged with what it freed. While a lost canary halts the engine no act runs but a resume.
 *
 * After each slow-loop walk it writes `status.json` in the settings folder (status.mjs): per agent, session and kind,
 * the folders clearable now, waiting for the backstop, never clearable, and kept for now, for the light Mac app.
 *
 * Each day it logs the day line, and when free disk stays low or the Mac stays hot it sends one alert naming the 5
 * biggest holders kept and why, at most one an hour (report.mjs). Nothing else alerts but a lost canary: an expected
 * skip (the lock held, no probe, a kept item) is a log line.
 *
 * Each memory-hot spell (warn or critical pressure, back to normal) logs one memory-spell line at its end: start, end,
 * length, peak, the memory freed and any hand step (spells.mjs). A spell open at a stop goes on in the next engine.
 * Once a spell has lasted 2 minutes, work with a live owner that a rule matches is paused as well, and resumes when
 * memory is cool again, so each spell ends within 5 minutes.
 *
 * Every hour it logs the hour line: its own CPU as a percent of one core over that hour, the engine's, its reaped
 * programs' and the probe's, read by the kernel (with no probe, the engine's alone).
 */

import { execFile, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir, tmpdir, totalmem, uptime } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { setTimeout as sleep } from "node:timers/promises";
import { openCache } from "./cache.mjs";
import { MARKS, cpuSampler, createEngine, diskMeter, ownCpuMs, packHeap, selfMeter, selfSampler, selfWatch, systemCpu } from "./engine.mjs";
import { folderPrint, realAct } from "./act.mjs";
import { createCanary } from "./canary.mjs";
import { createHeavyTrial } from "./heavy-trial.mjs";
import { heavyCommands } from "./rules/runaway-agent-command.mjs";
import { createErrorTicketsWatch } from "./error-tickets-job.mjs";
import { createGuards } from "./guards.mjs";
import { readTop, realMb, withRealMemory } from "./memreader.mjs";
import { appendHistory } from "./history.mjs";
import { refreshUpdateJob } from "./setup.mjs";
import { createHooks, hooksFile, hooksSettings } from "./hooks.mjs";
import { createMetrics, errorClass } from "./metrics.mjs";
import { makerOf } from "./makers.mjs";
import { loadOwners, newAnswers } from "./owners/index.mjs";
import { platform } from "./platform/index.mjs";
import { JUDGE_KINDS, useRules } from "./judge.mjs";
import { keepProbe, probePath } from "./probe.mjs";
import { isAlive, readProcesses } from "./proc.mjs";
import { readJobPids } from "./launchd.mjs";
import { coolMark, createRelief } from "./relief.mjs";
import { RULES_DIR, createRegistry, folderFinders, processPass, rulesFile, unmatched } from "./rules.mjs";
import { cpuSpells, listenerPids, serves } from "./heat.mjs";
import { REPORT_MARKS, biggestHeld, createReport, procHolder } from "./report.mjs";
import { createSettings } from "./settings.mjs";
import { lookPrint, slowPass } from "./slow.mjs";
import { SPELL, memorySpells } from "./spells.mjs";
import { SIZER_MARKS, loadSizes, sizePass } from "./sizer.mjs";
import { loadStore, saveStore, sizeStore, statusRows, writeStatus } from "./status.mjs";
import { createApi } from "./api.mjs";
import { RUN_REASON, createRunNow } from "./run-now.mjs";
import { codeFolders, spotlightCheck } from "./spotlight.mjs";
import { rotateLog } from "./history.mjs";
import { claimMeter } from "./claims.mjs";
import { EMPTY_PROGRAM_MB, compareMeter, countStarts, nodeSample, readRustReport, rustSample } from "./compare.mjs";
import { HOUR_PHASES, inPhase, jobMeter } from "./hourly.mjs";

/**
 * The folders whose every folder the slow loop judges, a rule matching it or not: the temp folder, Claude's scratch
 * folder, and each code folder that holds checkouts (a worktree root, a folder of repositories), not a checkout itself.
 */
export async function backstopRoots(home = homedir()) {
	const code = (await codeFolders(home)).filter((d) => !existsSync(join(d, ".git")));
	return [tmpdir(), platform.scratchRoot(), ...code];
}

/** The folder rules as a look keep reads them: each one's name, switch, owner, judge kind and marks. */
const rulesPrint = (view) => [...(view?.rules?.values() ?? [])].filter((a) => a.rule.subject === "folder").map(({ rule, on, marks }) => [rule.name, on, rule.owner ?? null, rule.judge ?? null, marks ?? null]);

/**
 * When the Mac started, to 10 minutes: part of a walk's look, since a restart of the Mac lifts every keep for a change
 * made before it, and the slow loop holds such a keep until the time it can lift (src/slow.mjs).
 */
const bootMinute = () => Math.round((Date.now() - uptime() * 1000) / 600_000);

/** How long a walk uses the backstop roots last found before they are looked for again. */
const ROOTS_EVERY_MS = 60 * 60_000;

/**
 * The backstop roots for a walk, without waiting for `find()`: finding the code folders walks the home folder and
 * takes a minute or more on a Mac with many checkouts, far past a walk's budget. A walk uses the roots last found (kept
 * in the cache as `roots`, so a restart has them), and once they are an hour old they are found again beside the walk,
 * for the walks after it; only a walk with none yet waits for them.
 */
export function heldRoots(find, cache, { now = Date.now, everyMs = ROOTS_EVERY_MS, phaseMs = 0 } = {}) {
	let finding = null;
	const again = () =>
		(finding ??= (async () => {
			try {
				const list = await find();
				cache.data.roots = { at: now(), list };
				return list;
			} finally {
				finding = null;
			}
		})());
	return async () => {
		const held = cache.data.roots;
		if (!Array.isArray(held?.list)) return again();
		if (!(now() - held.at < everyMs) && inPhase(now(), phaseMs)) again().catch(() => {});
		return held.list;
	};
}

/**
 * What the judge reads beside each slow-loop candidate, read once for a walk: the working folder of every live
 * process, the process list (`processes()`, null when it cannot be read: every folder is then kept), and the owner
 * readers (`owners`, src/owners/): the desktop app's session records and worktree registry, the headless session
 * files, the boards and owner commands of settings.json, with the cache. When one reader cannot read its records
 * `owners` is null, so every folder whose rule asks its session is kept, and one log line names that reader. The open
 * files are the walk's own check (slow.mjs). `swarmjanitor explain` and `preview` read the same.
 */
export async function engineLook({ processes = readProcesses, dir = platform.settingsDir(), cache = openCache(dir), settings = createSettings(dir), alive = isAlive, log = () => {} } = {}) {
	// The working folders are one lsof run: it runs beside the process list and the owner readers.
	const cwds = platform.liveCwds();
	let procs = null;
	try {
		procs = await processes();
	} catch (e) {
		// How often the list fails, and why, goes to the log: every folder is kept and asked again on the next pass.
		log({ procs: "unreadable", error: String(e?.killed ? `ps killed after ${e.signal ?? "timeout"}` : (e?.message ?? e)).split("\n")[0].slice(0, 200) });
	}
	const { boards, ownerCommands } = settings.current();
	const answers = newAnswers();
	const owners = loadOwners({ sessionsDir: platform.appSessionsDir, registryPath: platform.worktreeRegistryPath(), headlessDir: platform.headlessSessionsDir, historyDir: platform.historyDir, boards, commands: ownerCommands, execImpl: execFileP, cache, alive, answers });
	if (!owners) log({ owners: "unreadable", reader: answers.unreadable[0], error: answers.error });
	return { cwds: await cwds, openPaths: [], procs, owners, answers };
}

/** The sum of a walk's stage times (`stages` of its log line, the rules' among them), in ms. */
export const stageSum = ({ rules = {}, ...rest }) => [...Object.values(rules), ...Object.values(rest)].reduce((a, b) => a + b, 0);

/** The exit code of a stop for memory over the mark (EX_TEMPFAIL): launchd starts the engine again. */
export const OVER_CODE = 75;
const { version: VERSION } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const execFileP = promisify(execFile);
const NOTICE_MAX_AGE_MS = 24 * 60 * 60 * 1000;
const lockFile = (dir) => join(dir, "engine.pid");
const noticeDir = (dir) => join(dir, "ended");

const readPid = (file) => {
	try {
		return Number.parseInt(readFileSync(file, "utf8"), 10);
	} catch {
		return null;
	}
};

/** The file other tools read for the fast loop's verdict, "hot" or "cool". */
export const verdictFile = (dir) => join(dir, "verdict");

/** Writes the verdict whole: a reader never sees half a word. */
function writeVerdict(dir, verdict) {
	const tmp = `${verdictFile(dir)}.${process.pid}.tmp`;
	writeFileSync(tmp, `${verdict}\n`);
	renameSync(tmp, verdictFile(dir));
}

/** Takes the engine's lock for `pid`: true when taken, false when a live process holds it. */
export function takeLock(dir, pid = process.pid, alive = isAlive) {
	mkdirSync(dir, { recursive: true });
	const file = lockFile(dir);
	for (let i = 0; i < 2; i++) {
		try {
			writeFileSync(file, String(pid), { flag: "wx", mode: 0o600 });
			return true;
		} catch (e) {
			if (e.code !== "EEXIST") throw e;
		}
		const holder = readPid(file);
		if (holder === pid) return true;
		if (holder && alive(holder)) return false;
		rmSync(file, { force: true });
	}
	return false;
}

/** True while the lock still names `pid`. */
export const holdsLock = (dir, pid = process.pid) => readPid(lockFile(dir)) === pid;

/** Leaves the notice that the session process `pid` is ending. */
export function noteSessionEnd(dir, pid) {
	mkdirSync(noticeDir(dir), { recursive: true });
	writeFileSync(join(noticeDir(dir), String(pid)), "");
}

/** The noticed sessions whose process has exited (their notices go), and notices over a day old dropped. */
export function endedSessions(dir, { alive = isAlive, now = Date.now() } = {}) {
	let names;
	try {
		names = readdirSync(noticeDir(dir));
	} catch {
		return [];
	}
	const ended = [];
	for (const name of names) {
		const file = join(noticeDir(dir), name);
		const pid = Number(name);
		let old = true;
		try {
			old = now - statSync(file).mtimeMs > NOTICE_MAX_AGE_MS;
		} catch {}
		if (Number.isInteger(pid) && pid > 0 && !alive(pid)) ended.push(pid);
		else if (!old) continue;
		rmSync(file, { force: true });
	}
	return ended;
}

/** The commit of the checkout at `root` the engine runs, or null when it is no git checkout (a package install). */
function runningCommit(root = fileURLToPath(new URL("..", import.meta.url))) {
	try {
		return execFileSync("git", ["--no-optional-locks", "-C", root, "rev-parse", "HEAD"], { encoding: "utf8", timeout: 5000, stdio: ["ignore", "pipe", "ignore"] }).trim() || null;
	} catch {
		return null;
	}
}

/** The engine's log: one JSON line each on standard output, and many lines in one write with `.many`. */
const lineOf = (o) => `${JSON.stringify({ at: new Date().toISOString(), ...o })}\n`;
const writeLines = Object.assign((o) => process.stdout.write(lineOf(o)), { many: (list) => process.stdout.write(list.map(lineOf).join("")) });

/**
 * Runs the engine until a stop signal. Gives the exit code: 0 when another engine already runs (the second start
 * exits) or on a stop, 1 when the lock was lost, 75 when its memory went over the mark.
 */
export async function runDaemon({ dir = platform.settingsDir(), rulesDir = RULES_DIR, look = engineLook, roots = backstopRoots, marks = MARKS, log: write = writeLines, notify = platform.notify, metrics = createMetrics({ dir, version: VERSION }), guards, canary, report, act, actDeps = {}, ticketsWatch, codeCommit = runningCommit, commit = codeCommit(), updateJob = refreshUpdateJob } = {}) {
	// Every line goes to the log and to the counts (metrics.mjs), so the two never differ.
	let lastSelf = null;
	const log = (o) => {
		if (o.self) lastSelf = o.self;
		write(o);
		metrics.see(o);
	};
	// Many lines in one write, where the writer takes them so (the act lines of many removals, src/report.mjs).
	log.many = (list) => {
		if (write.many) write.many(list);
		else list.forEach(write);
		list.forEach((o) => metrics.see(o));
	};
	const cache = openCache(dir);
	const keptSizes = loadSizes(dir);
	let sizing = null;
	let sizedAt = Date.now();
	// When the last Spotlight check began is kept in the cache, as the last walk and the last plant are.
	// Each hourly job logs its own CPU and time (hourly.mjs), and has its own minute of the hour.
	const job = jobMeter({ log });
	guards ??= createGuards({ dir, log, spotlightAt: cache.data.spotlightAt ?? null, onSpotlight: (at) => (cache.data.spotlightAt = at), spotlight: (a) => job("spotlight", () => spotlightCheck(a)), phaseMs: HOUR_PHASES.spotlight });
	const walkRoots = heldRoots(() => job("roots", () => roots()), cache, { phaseMs: HOUR_PHASES.roots });
	// The code the canary must test: the commit, or the package version when this is no checkout.
	const tested = commit ?? VERSION;
	canary ??= createCanary({ dir, commit: tested, log, notify, lastAt: cache.data.canaryAt, retest: cache.data.testedOn !== tested, phaseMs: HOUR_PHASES.canary });
	// The heavy-command trial (heavy-trial.mjs): every 10 minutes, kept across restarts in the cache.
	const heavyTrial = createHeavyTrial({ log, view: () => registry.current(), lastAt: cache.data.heavyAt, readProcesses });
	// The maintainer's error-ticket job, only where settings.json holds errorTickets (error-tickets-job.mjs).
	ticketsWatch ??= createErrorTicketsWatch({ dir, root: fileURLToPath(new URL("..", import.meta.url)), log });
	const checkTickets = () => ticketsWatch.check().catch((e) => log({ errorTickets: "check", error: String(e?.message ?? e), class: errorClass("error-tickets", e) }));
	// A CPU-hot spell notes any alert raised during it as a hand step (heat.mjs).
	const spells = cpuSpells({ log });
	if (!takeLock(dir)) {
		log({ exit: "already running", pid: readPid(lockFile(dir)) });
		return 0;
	}
	// Made once the lock is held: the saved day and alert hours are read after the engine before this one has written them.
	const claims = claimMeter({ freeBytes: () => platform.diskSpace().freeBytes });
	const folders = loadStore(dir);
	report ??= createReport({ onSizes: (by) => sizeStore(folders, by), log, notify, dir, onAct: (r) => claims.claim(r), onAlert: (state) => spells.handStep(`alert: ${state}`) });
	// The code this engine started from, beside its lock: `swarmjanitor update` restarts it when the installed copy differs,
	// and leaves it to restart itself while `walkSince` names a running walk.
	const record = (walk = {}) => writeFileSync(join(dir, "engine.json"), `${JSON.stringify({ pid: process.pid, code: tested, ...walk })}\n`);
	record();
	const bin = probePath();
	let probe = null;
	let timer = null;
	let hourTimer = null;
	let code = 0;
	let stopped = false;
	let done;
	const finished = new Promise((r) => {
		done = r;
	});
	if (bin)
		probe = keepProbe(bin, {
			// A probe that ends (the kernel took it, or it did not answer) is started again: the engine goes on. `ended`
			// is how it ended (its exit code or signal, or no answer in time), so the log says why.
			onRestart: (pid, ended) => log({ warn: "probe ended: started again", probe: pid, ended }),
			onExit: (ended) => {
				log({ error: "probe keeps ending", class: errorClass("probe", ended), ended });
				stop(1, "probe ended");
			},
		});
	else log({ warn: "no swarmjanitor-probe: memory pressure and the process list are unknown" });

	const registry = createRegistry({ dir: rulesDir, settings: rulesFile(dir), taken: JUDGE_KINDS, log });
	await registry.load();
	useRules(() => registry.current());
	// The boards the process rules read board runs from (settings.json), read again when the file changes.
	const settings = createSettings(dir, { log });

	const cpu = cpuSampler();
	// The person's scripts for the Mac turning hot or cold (hooks.json in the settings folder) run on the verdict's changes.
	const hooks = createHooks({ settings: hooksSettings(hooksFile(dir), { log }), log });
	// The pids that listen on a port or a local socket serve other programs and are never slowed or paused (the bulk-work rules).
	let listening = new Set();
	let listeningAt = -Infinity;
	let released = false;
	let reading = false;
	let known = false;
	const memMark = coolMark();
	// One `top` reading at most every 10 seconds, shared by the passes of a memory spell (a test passes `topText`).
	let topAt = -Infinity;
	let topText = null;
	const topReader = async () => {
		if (Date.now() - topAt >= 10_000) {
			topAt = Date.now();
			topText = await (actDeps.topText ?? readTop)();
		}
		return topText;
	};
	const diskMark = coolMark();
	const memSpells = memorySpells({ dir, log });
	// True while the last fast pass of a memory spell past its pause mark had nothing left to end.
	let memLeft = false;
	// The running walk of a memory spell (folders that can be rebuilt), or null.
	let memWalk = null;
	// The real acts, one at a time, each read against a fresh process list. A test passes `act` to carry out the acts
	// on what it planted alone (test/pressure.test.mjs), or `actDeps` to stand in for the system calls.
	const listProcesses = async () => (probe ? probe.processes() : readProcesses());
	act ??= realAct({ report, processes: listProcesses, engineDir: dir, ...actDeps });
	const relief = createRelief({ dir, log, onBack: (b) => report.cameBack?.(b), actMany: act.many && (async (items) => ((stopped || canary.halted()) ? items.map(() => ({})) : act.many(items))), act: async (item) => {
			// A lost canary halts every act but a resume, which only undoes a pause or a slow, until a person looks.
			// A stop ends a batch of removals at its next folder, so the walk ends, and saves its verdicts, within the stop's wait.
			if ((stopped || canary.halted()) && item.act !== "resume") return {};
			const r = await act(item);
			if (item.act === "slow" || item.act === "pause") spells.acted(item);
			if (r?.ended && realMb(item) > 0) memSpells.freed(realMb(item));
			return r;
		},
	});
	// Where the running walk is, for the line that ends a hung one: the stage it is in and the last rule it judged.
	// `epoch` moves when the watch ends a hung loop: that walk stops at its next item and never meets the next walk.
	let epoch = 0;
	const at = { stage: null, stageAt: 0, rule: null, ruleAt: 0 };
	const engine = createEngine({
		onHung: () => epoch++,
		where: () => ({ stage: at.stage, stageMs: at.stage ? Date.now() - at.stageAt : null, lastRule: at.rule, lastRuleMs: at.rule ? Date.now() - at.ruleAt : null }),
		sample: () => {
			const { freePct, freeBytes } = platform.diskSpace();
			return { pressure: probe?.pressure() ?? null, cpuPct: cpu(), freePct, freeBytes };
		},
		processes: () => probe?.processes() ?? Promise.resolve(null),
		endedSessions: () => endedSessions(dir),
		lastSlowAt: cache.data.walkedAt ?? null,
		onFast: async ({ processes }) => {
			// While memory is short every process is ranked and logged by the memory macOS counts (compressed memory
			// included), not its resident size, which a compressed or swapped process shows far too small.
			if (memMark.pressed()) withRealMemory(processes, await topReader());
			const seen = { kept: [], unmatched: [] };
			const onSeen = (p, v, kind) => {
				if (kind === "no-rule-process") seen.unmatched.push(procHolder(p, kind, v.keep ?? null));
				if (v.keep !== undefined) seen.kept.push(procHolder(p, kind, v.keep));
			};
			// The bulk-work rules act only while the Mac is hot, or only once it is cool again: their finds read the heat.
			memSpells.sawProcesses(processes);
			// memSpell: a memory spell is open (the kernel's pressure, not CPU heat); memLong: it passed its pause mark.
			const look = { cpuHot: engine.state.cpuHot, memHot: memMark.pressed(), memSpell: memSpells.longerThan(0), memLong: memSpells.longerThan(SPELL.pauseAfterMs), criticalSince: memSpells.criticalSince(), launchdJobs: () => readJobPids(platform.launchctlList) };
			const rules = await processPass(registry.current(), { processes, ctx: { ...look, boards: settings.current().boards, listening: known ? listening : null, skipPids: [process.pid, probe?.pid].filter(Boolean) }, look, log, onSeen });
			report.sawFast(seen);
			// A spell's line says whether one command of an agent held over the runaway share of the memory in any pass.
			if (look.memSpell) {
				const share = registry.current().rules.get("runaway-agent-command")?.marks.sharePercent;
				memSpells.sawHeavy(Number.isFinite(share) && heavyCommands(processes, share, totalmem() / 2 ** 20).length > 0);
			}
			// Only the rules that found something are in the line: the rest are counts of zero.
			const would = Object.fromEntries(Object.entries(rules).filter(([, r]) => r.candidates > 0).map(([name, r]) => [name, { candidates: r.candidates, goes: r.goes.length }]));
			if (Object.keys(would).length) appendHistory(dir, { loop: "fast", rules: would });
			relief.observe({ processes });
			// The listeners are read in the background while CPU is hot, and once at start to undo what an earlier run left on
			// one: a slow read never holds this pass, and no process is picked as bulk work before the first read ends.
			if ((engine.state.cpuHot || !released) && Array.isArray(processes) && !reading && Date.now() - listeningAt > 20_000) {
				reading = true;
				const byPid = new Map(processes.map((p) => [p.pid, p]));
				listenerPids()
					.then(async (pids) => {
						listening = pids;
						listeningAt = Date.now();
						known = true;
						if (released) return;
						released = true;
						await relief.release((held) => {
							const p = byPid.get(held.pid);
							return Boolean(p && p.startKey === held.startKey && serves(p, byPid, listening));
						});
					})
					.catch((e) => log({ relief: "listeners", error: String(e?.message ?? e), class: errorClass("relief", e) }))
					.finally(() => { reading = false; });
			}
			const relieved = await relief.run([...Object.values(rules).flatMap((r) => r.goes)], { pressed: memMark.pressed });
			// A spell past its pause mark that this pass could not relieve names its biggest holders kept and why, and past
			// its end mark the alert says so (report.mjs).
			memLeft = look.memLong && relieved.acted === 0 && relieved.left.length === 0;
			if (memLeft) relieved.named.push(...biggestHeld(seen));
			// What this pass of the spell tried, for the spell's line: its candidates, acts and the reasons it kept holders.
			const candidates = Object.values(would).reduce((n, r) => n + r.candidates, 0);
			memSpells.tried({ processes: processes?.length ?? 0, candidates, acted: relieved.acted, named: relieved.named.length, kept: seen.kept.map((h) => h.why).filter(Boolean) });
			// A memory spell also clears the rebuildable folders at once, largest first, beside the next process list.
			// (A slow walk held for the hot memory only waits: the two never act at once, since this one is short and ends by its time.)
			if (look.memSpell && !memWalk && !stopped && !canary.halted()) {
				memWalk = walk({ budgetMs: marks.memWalkMs ?? MARKS.memWalkMs, endMs: marks.memWalkMs ?? MARKS.memWalkMs, memory: true })
					.then((out) => memSpells.tried({ folders: out.relief?.acted ?? 0, folderCandidates: out.candidates ?? 0, folderRest: out.rest ?? null }))
					.catch((e) => log({ relief: "memory-walk", error: String(e?.message ?? e), class: errorClass("relief", e) }))
					.finally(() => {
						memWalk = null;
						packHeap?.();
					});
			}
			return { processes: processes?.length ?? null, rules: would, unmatched: unmatched(processes, rules), relief: relieved };
		},
		onSlow: async ({ reason } = {}) => {
			// A memory spell's walk ends first: two walks never share the cache.
			if (memWalk) await memWalk;
			// A session end's walk reads only the folders of sessions (the rules whose owner is a session) and the cached
			// verdicts it has, never the whole list of tens of thousands: the 15-minute walk reads that. It hands over to no
			// clearing; what it leaves is the next walk's. Under low space it is a whole walk.
			if (reason === "session-end" && !diskMark.pressed()) {
				const out = await guarded(() => walk({ budgetMs: marks.passMs ?? MARKS.passMs, endMs: marks.passEndMs ?? MARKS.passEndMs, scope: true, paced: true }));
				return { scope: "sessions", ...out };
			}
			// A pass has passMs for judging and removing, and ends at passEndMs or when memory is hot. A walk that is not
			// whole then hands over to the clearing: the pass's line says how far it came, and the same walk goes on from
			// there with no such limit, so no candidate is read twice. The engine logs the clearing apart, after the pass's
			// line, with what it did since (src/engine.mjs).
			let handed;
			let since = null;
			const pass = new Promise((r) => (handed = r));
			const onPass = (sofar) => {
				since = performance.now();
				handed({ pass: sofar });
			};
			const whole = guarded(() => walk({ budgetMs: marks.passMs ?? MARKS.passMs, endMs: marks.passEndMs ?? MARKS.passEndMs, onPass, paced: reason === "every-15min" || reason === RUN_REASON }), () => since);
			const first = await Promise.race([whole.then((out) => ({ out })), pass]);
			return first.pass ? { ...first.pass, after: () => whole } : first.out;
		},
		onVerdict: (verdict) => {
			writeVerdict(dir, verdict);
			runNow.verdict(verdict);
			const { memHot, cpuHot, reading } = engine.state;
			hooks.observe?.({ memHot, cpuHot, cpuPct: reading?.cpuPct, pressure: reading?.pressure });
		},
		stopped: () => stopped,
		marks,
		log,
	});
	// The API's one action: a pass started now, held while the Mac is hot (src/run-now.mjs).
	const runNow = createRunNow({ engine });
	// One walk as the engine runs it: on record while it runs, and what it held let go at its end.
	// `since()`: when the walk handed over to the clearing (null: it did not): its stages are then the clearing's.
	async function guarded(run, since = () => null) {
		const t0 = performance.now();
		record({ walkSince: engine.state.slowSince });
		let out;
		try {
			out = await run();
		} finally {
			if (!stopped) record();
			// What the walk held is let go at once, in full, and the heap packed: macOS counts every page the heap grew to,
			// and every page left with one live object, as resident.
			packHeap?.();
		}
		// What no stage timed (the engine's record, that collection, the walk's own bookkeeping), so the stages add up
		// to the line's `ms` and the slow part of any walk can be named from its line.
		if (out.stages) out.stages.other = Math.max(0, Math.round(performance.now() - (since() ?? t0)) - stageSum(out.stages));
		return out;
	}
	// One slow-loop walk: what onSlow runs. `budgetMs`: the time it has to ask candidates and remove waste (none: no limit).
	// `endMs`: the time after which it ends, whatever it does then (its look, its walk over cached verdicts); such a walk
	// (a pass) also ends when memory is hot, and never waits. With `onPass` it does not end there: `onPass` gets what the
	// pass did (its line, with why in `rest`), the limits are lifted, and the walk goes on as the clearing. What it gives
	// at its end is then what the clearing did: the counts, removals and stages since the hand-over.
	// `scope`: the walk asks only the rules whose owner is a session, and keeps every other cached verdict.
	// `memory`: the walk of a memory spell: only the rebuildable-folder rules (rebuildable: true) are asked, space counts
	// as low for them, and memory being hot does not end it (its time does).
	async function walk({ budgetMs = Number.POSITIVE_INFINITY, endMs = Number.POSITIVE_INFINITY, onPass = null, scope = false, memory = false, paced = false } = {}) {
		const began = performance.now();
		const mine = epoch;
		const ended = () => stopped || epoch !== mine;
		Object.assign(at, { stage: null, rule: null });
		// A paced walk rests after each slice of work (`walkRestMs`); the rest is no part of its time, which counts work.
		let rested = 0;
		const restMs = marks.walkRestMs ?? MARKS.walkRestMs;
		const pause = paced && restMs > 0 ? async () => {
			const t = performance.now();
			await sleep(restMs, undefined, { ref: false });
			rested += performance.now() - t;
		} : null;
		const worked = () => performance.now() - began - rested;
		// What the pass had done when it handed over to the clearing (null: no hand-over).
		let handed = null;
		const limited = () => endMs !== Number.POSITIVE_INFINITY && handed === null;
		const over = () => limited() && (engine.state.memHot && !memory ? "memory hot" : worked() >= endMs && "time");
		// Only a canary planted before this walk began is judged by it: one planted during the walk waits for the next
		// walk (the engine's canary run), so its open file is never missed by an open-file list read before it was open.
		const judging = !memory && canary.planted().length > 0;
		// Where the walk's time goes, in ms, for its log line (`stages`): a slow walk names its slow stage.
		const stages = { look: 0, roots: 0, save: 0, relief: 0, canary: 0, status: 0 };
		const timed = async (stage, work) => {
			const t0 = performance.now();
			if (epoch === mine) Object.assign(at, { stage, stageAt: Date.now() });
			try {
				return await work();
			} finally {
				if (epoch === mine) at.stage = null;
				stages[stage] += Math.round(performance.now() - t0);
			}
		};
		// Each rule's finds are removed as soon as it is judged, and within a rule a batch at a time (the canary's few
		// folders are never a whole batch), after the canary, which is judged first: a lost canary ends the walk before
		// anything is removed.
		const relieved = { acted: 0, named: [], left: [] };
		const byRule = {};
		// Each rule's candidates over the whole walk, for the history line.
		const asked = {};
		let gone = 0;
		// The pass hands over to the clearing, once: true when the walk goes on. `sofar`: the walk's counts and its own
		// stages (slowPass's `carry`); none before its first candidate.
		const carry = ({ stages: walk = { rules: {}, open: 0, wait: 0 }, ...sofar } = { candidates: 0, cached: 0, checked: 0 }) => {
			if (!onPass || !limited()) return false;
			const rest = over() || "time";
			const staged = { ...stages, rules: walk.rules, open: walk.open, wait: walk.wait };
			handed = { ...sofar, goes: gone, rules: { ...byRule }, acted: relieved.acted, named: relieved.named.length, left: relieved.left.length, stages: staged };
			const relief = { acted: relieved.acted, named: [...relieved.named], left: [...relieved.left] };
			onPass({ ...sofar, rest, goes: gone, rules: { ...byRule }, relief, stages: { ...staged, other: Math.max(0, Math.round(performance.now() - began) - stageSum(staged)) } });
			return true;
		};
		// A halt pauses the walk, but for the self-test on new code, which may lift it.
		if (canary.halted() && !judging) return { paused: "canary lost; run swarmjanitor resume" };
		// Deletes pause while fseventsd is over its mark: every delete is a file event it must hold.
		if (guards.deletesPaused()) return { paused: "fseventsd", mb: guards.fseventsd().mb };
		// Where the walk's time goes, in ms, for its log line (`stages`): a slow walk names its slow stage.
		// While memory is hot the walk waits: its reads and removals would only add to the pressure. A pass ends instead.
		let heldMs = 0;
		const holdForMemory = () => (engine.state.memHot && !ended() && !limited() ? untilCool() : undefined);
		const untilCool = async () => {
			const from = Date.now();
			log({ loop: "slow", held: "memory hot" });
			while (engine.state.memHot && !ended()) await new Promise((r) => setTimeout(r, marks.holdEveryMs ?? MARKS.holdEveryMs));
			heldMs += Date.now() - from;
		};
		if (over() && !carry()) return { candidates: 0, rest: over() };
		// The look is read once memory is cool, so the walk judges against the processes and owners of that time.
		const cooling = holdForMemory();
		if (cooling) await cooling;
		// A pass waits for its look only until its end: a look that is still read then is let go.
		const looking = look({ processes: listProcesses, dir, cache, settings, log });
		let late;
		let looked = await timed("look", () => (limited() ? Promise.race([looking, new Promise((r) => (late = setTimeout(r, endMs - (performance.now() - began))))]) : looking));
		clearTimeout(late);
		if (!looked) {
			// The clearing waits for the same look.
			if (carry()) looked = await timed("look", () => looking);
			else {
				looking.catch(() => {});
				return { candidates: 0, rest: "time", stages };
			}
		}
		// Low space is read once for the walk: it shortens the backstop, so the walk asks again the keeps it can lift.
		const seen = { ...looked, lowSpace: memory || diskMark.pressed() };
		// A canary walk judges the canaries alone, against a cache of its own: after each restart on new code, a full walk for
		// them cost 6 to 11 minutes at 30 to 60 percent of a core. The real folders wait for the next real walk, whose verdicts
		// stay cached. An engine with no walk on record (a first start) has no next real walk soon: its canary walk is a
		// full walk, the canaries first, as the engine counts it (src/engine.mjs). A halted engine's walk is always the
		// canaries alone.
		const alone = judging && (cache.data.walkedAt != null || canary.halted());
		// The canary's verdicts are handed over at the end of its own rule, before any other rule is judged.
		const canaryFinder = Object.assign(() => canary.finder(), { rule: "canary", alone: true });
		// The git answers the finders read are kept in the cache with the files git reads them from (src/worktrees-find.mjs);
		// the walk's process list tells a finder which processes to ask (src/rules/uv-cache-entries.mjs).
		const realFinders = async () =>
			folderFinders(registry.current(), { ctx: { backstopRoots: scope || memory ? [] : await timed("roots", walkRoots), boards: settings.current().boards, gitMemo: (cache.data.git ??= {}), processes: seen.procs }, look: () => seen, log, only: scope ? (rule) => rule.owner === "session" : memory ? (rule) => rule.rebuildable === true : null });
		const finders = alone ? [canaryFinder] : [...(judging ? [canaryFinder] : []), ...(await realFinders())];
		const status = statusRows({ store: folders, sizes: keptSizes, boardRoots: settings.current().boards.flatMap((b) => [b.worktrees, b.work].filter(Boolean)) });
		const held = { kept: [], unmatched: [] };
		// The report's holders are the first REPORT_MARKS.heldMax of each list, never every folder the walk saw.
		const hold = (list, o) => list.length < REPORT_MARKS.heldMax && list.push(typeof o === "function" ? o() : o);
		// Only what may go is held past its verdict, and only until its batch was acted on, so a walk of 70,000 kept
		// folders holds none of them and one of 43,000 idle folders holds 1,000.
		const verdicts = new Map();
		const prints = new Map();
		const onSeen = (item, v) => {  
			if (!v.keep) {
				verdicts.set(item, v);
				// The folder as it was judged: it is removed only while it is still this folder.
				prints.set(item, folderPrint(item.path));
			}
			status.seen(item, v);
			if (item.rule && epoch === mine) Object.assign(at, { rule: item.rule, ruleAt: Date.now() });
			if (!item.rule) return;
			asked[item.rule] = (asked[item.rule] ?? 0) + 1;
			if (item.rule === "no-rule-folder") hold(held.unmatched, { path: item.path, rule: item.rule });
			if (v.keep) hold(held.kept, () => ({ path: item.path, rule: item.rule, why: v.keep, maker: makerOf({ subject: "folder", path: item.path, rule: item.rule, agent: v.agent, session: v.session }) }));
		};
		// Waste the walk's time ran out on before it was removed.
		let waiting = 0;
		let lost = false;
		let savedAt = Date.now();
		relief.observe();
		const save = () => timed("save", () => cache.save());
		// How many candidates the walk had asked when the cache was last saved.
		let savedChecked = 0;
		const onRule = async (batch, n, { checked }, goesOn) => {
			if (judging && n === 0) {
				await timed("canary", async () => {
					await canary.afterRun(batch);
					gone += batch.length;
					cache.data.testedOn = tested;
					cache.save();
				});
				lost = canary.halted();
				return !lost;
			}
			// A lost canary halts every removal: nothing goes through relief.
			if (canary.halted()) return !(lost = true);
			// Saved as it goes, once a minute at most: a walk cut short does not start from nothing next time. A save writes
			// every verdict (11 MB for 90,000), so one for each rule churned through more memory than the walk itself. A rule
			// that asked no candidate changed no verdict, and the whole file is not written again for it.
			if (checked !== savedChecked && Date.now() - savedAt >= (marks.saveEveryMs ?? MARKS.saveEveryMs)) {
				await save();
				savedAt = Date.now();
				savedChecked = checked;
			}
			if (!batch.length) return true;
			gone += batch.length;
			for (const g of batch) if (g.rule) byRule[g.rule] = (byRule[g.rule] ?? 0) + 1;
			const items = batch.map((g) => ({ path: g.path, rule: g.rule, verdict: verdicts.get(g), item: g, judged: prints.get(g) }));
			// A batch's verdicts are let go before relief acts on it: a walk that frees 40,000 folders holds 1,000 at most.
			verdicts.clear();
			prints.clear();
			// A removal that meets the pass's time hands over too, and the removals go on.
			const done = await timed("relief", () => relief.run(items, { pressed: memory ? () => true : diskMark.pressed, spent: () => spent() && !goesOn() }));
			waiting += done.waiting ?? 0;
			relieved.acted += done.acted ?? 0;
			relieved.named.push(...(done.named ?? []));
			relieved.left.push(...(done.left ?? []));
			return true;
		};
		// The walk's time for asking and removing is up, or the pass is over.
		const spent = () => limited() && (worked() >= budgetMs || Boolean(over()));
		const lookRules = [rulesPrint(registry.current()), bootMinute()];
		const { goes: _, stopped: cut, stages: walk, ...walked } = await slowPass({ finders, cache: alone ? { data: { verdicts: {} } } : cache, onSeen, onRule, hold: holdForMemory, stopped: ended, look: lookPrint(seen, lookRules), lowSpace: seen.lowSpace, lowLook: lookPrint(seen, lookRules, true), spent, over, carry, part: scope || memory, pause });
		// What this walk left for the clearing: candidates it did not ask, and waste it did not remove.
		const left = (walked.left ?? 0) + waiting;
		// After a hand-over the line is the clearing's: what the walk did since, the pass's part taken off.
		const since = (n, was = 0) => (handed ? Math.max(0, n - was) : n);
		const sinceEach = (all, was = {}) => (handed ? Object.fromEntries(Object.entries(all).map(([k, n]) => [k, n - (was[k] ?? 0)]).filter(([, n]) => n > 0)) : all);
		for (const k of ["candidates", "cached", "checked"]) walked[k] = since(walked[k], handed?.[k]);
		const counts = { ...walked, ...(left ? { left } : {}), ...(heldMs ? { heldMs } : {}) };
		// The walk's own stages: each rule's finding and judging, the open-file reads, and what it gave to the event loop
		// and to the memory hold (`wait`). Its `act` is the relief and saves above, and the canary's run.
		const staged = () => {
			const all = { ...stages, rules: walk.rules, open: walk.open, wait: walk.wait };
			if (!handed) return all;
			const { rules, ...rest } = all;
			return { ...Object.fromEntries(Object.entries(rest).map(([k, ms]) => [k, since(ms, handed.stages[k])])), rules: sinceEach(rules, handed.stages.rules) };
		};
		const cleared = () => (handed ? { acted: since(relieved.acted, handed.acted), named: relieved.named.slice(handed.named), left: relieved.left.slice(handed.left) } : relieved);
		if (lost) return { ...counts, paused: "canary lost", relief: cleared(), stages: staged() };
		// A walk's verdicts are merged by path into the last status, so a partial walk refreshes what it saw and keeps the rest.
		const writeSt = (full) => timed("status", () => {
			writeStatus(dir, status.rows({ full }));
			saveStore(dir, folders);
		});
		// A canary walk saw no real folder: the status file and the report keep the last real walk's.
		if (alone) return { ...counts, ...(cut && { stopped: true }), stages: staged() };
		// A memory spell's walk saw some of the folders: it moves no clock, and its status is merged into the last.
		if (memory) {
			await writeSt(false);
			return { ...counts, ...(cut && { stopped: true }), relief: cleared(), stages: staged() };
		}
		cache.data.walkedAt = engine.state.lastSlowAt;
		// A pass that ended before its last rule is followed at once by the clearing, which saves.
		if (!walked.rest) await save();
		// A stop ends the walk at once: its status is merged too. What earlier rules removed stays removed.
		if (cut) {
			await writeSt(false);
			return { ...counts, stopped: true, relief: cleared(), stages: staged() };
		}
		// A pass that left candidates unasked saw only part of the folders: it merges them, and the clearing writes the rest.
		const whole = !walked.left && !walked.rest && !scope;
		if (whole) report.sawSlow(held);
		await writeSt(whole);
		// What the walk left alone and never measured is sized a little each pass, at low priority, and not while hot.
		// It runs beside the walk, never inside it: the walk's time and its stages stay what they were, and one sizing runs at a time.
		if (whole && !sizing && Date.now() - sizedAt >= SIZER_MARKS.gapMs) {
			const wanted = new Set(status.leftPaths());
			sizing = sizePass({ dir, sizes: keptSizes, unsized: status.unsized(), keep: (p) => wanted.has(p), hot: () => engine.state.verdict === "hot" })
				.catch(() => 0)
				.finally(() => {
					sizing = null;
					sizedAt = Date.now();
				});
		}
		// One history line for the pass: counts and rule names only, over the whole walk, hand-over or not.
		appendHistory(dir, { loop: "slow", rules: Object.fromEntries(Object.entries(asked).map(([name, candidates]) => [name, { candidates, goes: byRule[name] ?? 0 }])) });
		return { ...counts, goes: since(gone, handed?.goes), rules: sinceEach(byRule, handed?.rules), owners: seen.answers?.readers, relief: cleared(), stages: staged() };
	}
	const hour = selfMeter(() => (probe ? probe.cpuMs() : ownCpuMs()));
	const disk = diskMeter({ marks });
	await hour();
	// `cpuMs`: what the start cost, the engine's own CPU time from the process's first instruction to this line.
	// The read-only API for the dashboard (api.mjs): a socket in the settings folder, only this user can open it.
	const startedAt = new Date().toISOString();
	const api = createApi({ dir, run: () => runNow.ask(), state: () => ({ version: VERSION, commit: tested, startedAt, verdict: engine.state.verdict, reading: engine.state.reading, diskLow: engine.state.diskLow, self: lastSelf }) });
	if (!(await api.listen())) log({ warn: "api socket not opened" });
	log({ start: process.pid, commit, probe: probe?.pid ?? null, node: process.execArgv, cpuMs: Math.round(ownCpuMs()) });
	rotateLog(join(dir, "engine.log"));
	updateJob({ home: dirname(dir), dir })
		.then((r) => r.error ? log({ updateJob: "not refreshed", error: r.error, class: "update:NotLoaded" }) : r.changed && log({ updateJob: "refreshed" }))
		.catch((e) => log({ updateJob: "not refreshed", error: String(e?.message ?? e), class: errorClass("update", e) }));
	checkTickets();
	let codeAt = Date.now();
	// The peak since the last hour line, kept beside the lock so a restart cannot hide it.
	const peakFile = join(dir, "self-peak.json");
	const held = { load: () => JSON.parse(readFileSync(peakFile, "utf8")), save: (o) => writeFileSync(peakFile, `${JSON.stringify(o)}\n`) };
	// The self line reads the system's CPU time of the engine, its programs and the probe, as the hour line does.
	const sysCpu = systemCpu(() => probe?.cpuMs() ?? null);
	await sysCpu.fresh();
	const self = selfWatch({ line: selfSampler({ cpuUsage: sysCpu.usage }), fresh: sysCpu.fresh, marks, log, commit, held, helperMb: () => probe?.helperMb() ?? 0, onOver: (rssMb) => stop(OVER_CODE, `memory ${rssMb} MB is over ${marks.selfMaxMb} MB`) });
	// The probe tells its memory with each self reply; each ask walks the process table, so ask once a minute.
	const helperTimer = setInterval(() => sampleNode().catch(() => {}), marks.probeAskEveryMs ?? MARKS.probeAskEveryMs);
	helperTimer.unref();
	// The compare line: the engine's process and the programs it started (the probe's CPU time beyond the engine's own), read each tick.
	const compare = compareMeter();
	const starts = countStarts();
	const sampleNode = async () => {
		const total = (await probe?.cpuMs()) ?? null;
		const own = ownCpuMs();
		compare.sample("node", nodeSample({ footprint: probe?.footprint?.() ?? null, rssMb: process.memoryUsage.rss() / 1048576, ownCpuMs: own, totalCpuMs: total, started: starts.started() }));
		const preview = readRustReport(dir);
		if (preview) compare.sample("rust", rustSample(preview), preview);
	};
	self.tick();
	if (!stopped)
		timer = setInterval(() => {
			if (!holdsLock(dir)) return stop(1, "lock lost");
			self.tick();
			if (stopped) return;
			if (commit && Date.now() - codeAt >= (marks.codeEveryMs ?? MARKS.codeEveryMs)) {
				codeAt = Date.now();
				const now = codeCommit();
				// A running walk ends first, up to the 15-minute walk mark: a restart would cut it, and the walks after it with it.
				const walking = engine.state.slowSince !== null && Date.now() - engine.state.slowSince < (marks.slowEveryMs ?? MARKS.slowEveryMs);
				if (now && now !== commit && !walking) return stop(OVER_CODE, `code moved from ${commit} to ${now}`);
			}
			engine.tick();
			spells.tick({ hot: engine.state.cpuHot, since: engine.state.cpuOverSince });
			memSpells.update(engine.state.reading?.pressure ?? null);
			memMark.update(engine.state.memHot || engine.state.cpuHot);
			diskMark.update(engine.state.diskLow);
			disk.tick(engine.state.reading?.freePct);
			relief.resume(memMark.pressed, { cpuHot: engine.state.cpuHot }).catch((e) => log({ relief: "resume", error: String(e?.message ?? e), class: errorClass("relief", e) }));
			guards.tick(engine.state.reading);
			report.tick({ diskLow: engine.state.diskLow, hot: engine.state.verdict === "hot", freeBytes: engine.state.reading?.freeBytes, memStays: memLeft && memSpells.longerThan(SPELL.endWithinMs) });
			metrics.tick();
			if (!canary.halted() && heavyTrial.tick()) {
				cache.data.heavyAt = Date.now();
				job("heavy", () => heavyTrial.run()).catch(() => {});
			}
			if (canary.tick()) {
				cache.data.canaryAt = Date.now();
				job("canary", () => engine.runSlow("canary")).catch(() => {});
			}
		}, marks.tickMs);
	// When the last hour line was due is kept in the cache (`hourAt`), so an engine that restarts more often than hourly
	// still writes it: a restart waits only for what is left of the hour, and never starts a new one.
	const hourMs = marks.selfHourMs;
	if (!(Number.isFinite(cache.data.hourAt) && cache.data.hourAt <= Date.now())) cache.data.hourAt = Date.now();
	const hourJob = () =>
		job("hour", async () => {
			cache.data.hourAt = Date.now();
			const line = await hour();
			if (line && !stopped) log({ selfHour: line });
			self.hour();
			await sampleNode().catch(() => {});
			const hourCompare = compare.line({ floorMb: EMPTY_PROGRAM_MB });
			if (!stopped) log({ compare: hourCompare.compare.compare, ...hourCompare.parts });
			const free = disk.line();
			if (free && !stopped) log({ diskHour: free });
			const claimed = claims.line();
			if (claimed && !stopped) log({ claimHour: claimed });
			rotateLog(join(dir, "engine.log"));
			if (!stopped) await checkTickets();
		});
	const hourNext = () => {
		if (stopped) return;
		hourTimer = setTimeout(async () => {
			await hourJob();
			hourNext();
		}, Math.max(0, cache.data.hourAt + hourMs - Date.now()));
	};
	if (!stopped) hourNext();

	function stop(c, why) {
		if (stopped) return;
		stopped = true;
		code = c;
		log({ stop: why });
		clearInterval(timer);
		clearInterval(hourTimer);
		clearInterval(helperTimer);
		starts.stop();
		probe?.stop();
		done();
	}
	const onSignal = () => stop(0, "signal");
	process.once("SIGTERM", onSignal);
	process.once("SIGINT", onSignal);
	await finished;
	process.off("SIGTERM", onSignal);
	process.off("SIGINT", onSignal);
	// Nothing that still runs holds up the exit: until this process has gone no other engine starts, and the verdict goes stale.
	let late;
	const deadline = new Promise((r) => {
		late = setTimeout(r, marks.stopWaitMs, "late");
	});
	const settle = async (what, p) => {
		if ((await Promise.race([p, deadline])) === "late") log({ stop: "not waited for", what });
	};
	const reported = report.stop?.() ?? report.settled();
	await settle("loops", Promise.all([engine.settled(), guards.settled()]).then(() => {}));
	// What a walk still running has judged is kept, and when it began: the next engine reuses its verdicts and does not
	// walk again at once.
	if (engine.state.slowSince !== null) cache.data.walkedAt = engine.state.slowSince;
	cache.save();
	// Everything the services guard paused or switched off comes back at a stop (services.mjs).
	await guards.stop?.();
	await settle("report", reported.then(() => {}));
	canary.stop();
	heavyTrial.stop();
	await api.close();
	await settle("metrics", metrics.flush().then(() => {}));
	clearTimeout(late);
	memSpells.stop();
	if (holdsLock(dir)) rmSync(lockFile(dir), { force: true });
	return code;
}
