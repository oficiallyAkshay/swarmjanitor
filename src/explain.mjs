/**
 * src/explain.mjs — why an item is kept, and what a run would do. Both ask the same rules and the same judge the
 * loops ask, with the same look, and act on nothing.
 *
 *   explain <folder>    the rule that finds it (or no-rule-folder), its owner, its verdict and why
 *   explain <pid>       the same for a process (or no-rule-process)
 *   preview             every act one run of both loops would make: what, the act, the rule and why
 *
 * A verdict is one of the status file's states (src/status.mjs): clearable, backstop, never or kept.
 */

import { resolve } from "node:path";
import { label } from "./names.mjs";
import { neverReached } from "./protected.mjs";
import { folderFinders, processPass } from "./rules.mjs";
import { readJobPids } from "./launchd.mjs";
import { platform } from "./platform/index.mjs";
import { slowPass } from "./slow.mjs";
import { stateOf } from "./status.mjs";

/** A cache that remembers nothing: explain and preview judge every item afresh. */
const noCache = () => ({ data: { verdicts: {} }, save() {} });

/** The owner a verdict names, or what the process list says, or null. */
function ownerOf(verdict, proc) {
	if (verdict.agent || verdict.session) return [verdict.agent, verdict.session].filter(Boolean).join(" ");
	if (proc) return `parent process ${proc.ppid}`;
	return null;
}

/**
 * A process verdict as a state: protected (question 5), a system process or another user's (question 6) is never
 * touched; a live owner (asked as question 6, busy) keeps it for now.
 */
function processState(v) {
	if (v.keep === undefined) return "clearable";
	if (v.question === 5 || (v.question === 6 && !v.keep.startsWith("its owner is alive"))) return "never";
	return "kept";
}

const why = (verdict) => verdict.keep ?? verdict.pause ?? verdict.remove ?? null;

/**
 * Explains the folder at `path`: `{ subject, target, rule, owner, verdict, why, question? }`. `view` is the rule
 * registry's current view, `ctx` and `look` what the slow loop gives its finders (src/daemon.mjs).
 */
export async function explainFolder(path, { view, ctx = {}, look = () => ({}), openFiles, log = () => {} }) {
	const target = resolve(path);
	let item = null;
	for (const find of folderFinders(view, { ctx, look, log })) {
		for (const i of await find()) if (i.path === target) item = i;
		if (item) break;
	}
	if (!item) {
		const never = neverReached(target);
		return { subject: "folder", target, rule: null, owner: null, verdict: never ? "never" : "not a candidate", why: never ? `no rule reaches ${never}` : "no rule finds it, and it is not right inside the temp, scratch or code folders" };
	}
	let verdict = {};
	await slowPass({ finders: [async () => [item]], cache: noCache(), openFiles, onSeen: (_, v) => (verdict = v) });
	return { subject: "folder", target, rule: item.rule, owner: ownerOf(verdict), verdict: stateOf(verdict), why: why(verdict), ...(verdict.question ? { question: verdict.question } : {}) };
}

/** Explains the process `pid` in `processes` (one process list), judged as the fast loop judges it with `look`. */
export async function explainProcess(pid, { view, processes, ctx = {}, look = {}, log = () => {} }) {
	look = { launchdJobs: () => readJobPids(platform.launchctlList), ...look };
	const target = String(pid);
	const proc = Array.isArray(processes) ? processes.find((p) => p.pid === pid) : null;
	if (!proc) return { subject: "process", target, rule: null, owner: null, verdict: "not a candidate", why: processes ? "no such process" : "the process list could not be read" };
	let seen = null;
	await processPass(view, { processes, ctx, look, log, onSeen: (p, v, kind) => p.pid === pid && !seen && (seen = { v, kind }) });
	const name = `${target} (${label(proc.command)})`;
	if (!seen) return { subject: "process", target: name, rule: null, owner: ownerOf({}, proc), verdict: "never", why: "a process of another user, and no rule finds it" };
	const { v, kind } = seen;
	const verdict = v.pause ? "pause" : processState(v);
	return { subject: "process", target: name, rule: kind, owner: ownerOf(v, proc), verdict, why: why(v), ...(v.question ? { question: v.question } : {}) };
}

/**
 * What one run of both loops would do, and nothing done: `[{ act, subject, target, rule, why }]`, processes first.
 * A process that is only named is left out: naming is no act.
 */
export async function preview(view, { processes, ctx = {}, look = () => ({}), processLook = {}, openFiles, log = () => {} }) {
	const out = [];
	await processPass(view, {
		processes,
		ctx,
		look: { launchdJobs: () => readJobPids(platform.launchctlList), ...processLook },
		log,
		onSeen: (p, v, kind) => {
			if (v.keep !== undefined || v.act === "name") return;
			out.push({ act: v.act, subject: "process", target: `${p.pid} (${label(p.command)})`, rule: kind, why: why(v) });
		},
	});
	const reasons = new Map();
	const { goes } = await slowPass({ finders: folderFinders(view, { ctx, look, log }), cache: noCache(), openFiles, onSeen: (item, v) => reasons.set(item.path, why(v)) });
	for (const item of goes) out.push({ act: "remove", subject: "folder", target: item.path, rule: item.rule, why: reasons.get(item.path) ?? null });
	return out;
}

/**
 * What the command line judges with, read as the engine reads it: the rules and the user's rules.json, the
 * backstop folders, one process list, whether free disk is under the low mark, and the engine's live verdict (a hot verdict file under 30 seconds old counts
 * as hot memory and CPU; else cool).
 */
export async function engineView(dir, { now = Date.now() } = {}) {
	const { readFileSync, statSync } = await import("node:fs");
	const { JUDGE_KINDS, useRules } = await import("./judge.mjs");
	const { createRegistry, rulesFile } = await import("./rules.mjs");
	const { backstopRoots, engineLook, verdictFile } = await import("./daemon.mjs");
	const { readProcesses } = await import("./proc.mjs");
	const { createSettings } = await import("./settings.mjs");
	const registry = createRegistry({ settings: rulesFile(dir), taken: JUDGE_KINDS });
	await registry.load();
	useRules(() => registry.current());
	let processes = null;
	try {
		processes = await readProcesses();
	} catch {}
	const { MARKS } = await import("./engine.mjs");
	// Low space as the engine's slow loop reads it: it shortens the backstop.
	const free = platform.diskSpace().freePct;
	const seen = { ...(await engineLook({ processes: async () => processes, dir })), lowSpace: free != null && free < MARKS.diskLowPct };
	let hot = false;
	try {
		hot = now - statSync(verdictFile(dir)).mtimeMs < 30_000 && readFileSync(verdictFile(dir), "utf8").trim() === "hot";
	} catch {}
	return { view: registry.current(), processes, ctx: { backstopRoots: await backstopRoots(), boards: createSettings(dir).current().boards }, look: () => seen, processLook: { cpuHot: hot, memHot: hot } };
}

/** An explanation as lines a person reads. */
export function formatExplain(e) {
	const q = e.question ? ` (question ${e.question})` : "";
	return [`${e.subject}: ${e.target}`, `rule: ${e.rule ?? "none"}`, `owner: ${e.owner ?? "unknown"}`, `verdict: ${e.verdict}`, `why: ${e.why ?? "unknown"}${q}`, ""].join("\n");
}

/** A preview as lines: one per act, or one line that says none. */
export function formatPreview(rows) {
	if (!rows.length) return "A run now would do nothing.\n";
	const lines = rows.map((r) => `${r.act} ${r.subject} ${r.target} [${r.rule}]${r.why ? `: ${r.why}` : ""}`);
	return `A run now would make ${rows.length} act${rows.length === 1 ? "" : "s"}; preview made none:\n${lines.join("\n")}\n`;
}
