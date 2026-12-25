/**
 * src/history.mjs — the history log and what `swarmjanitor stats` reads from it, kept from Trash Panda.
 * `history.jsonl` in the settings folder holds one line per slow loop pass and one per fast loop pass in which a rule
 * had something to act on: the time, the loop, and for each rule its candidates and what would go. It holds counts
 * and rule names only, never a path. At 5 MB it moves to `history.jsonl.1`, so two files at most are kept.
 */

import { appendFileSync, copyFileSync, mkdirSync, readFileSync, renameSync, statSync, truncateSync } from "node:fs";
import { join } from "node:path";

export const historyFile = (dir) => join(dir, "history.jsonl");
const MAX_BYTES = 5 * 1024 * 1024;
const DAY_MS = 86_400_000;

/** Appends one line `{ at, loop, rules: { [rule]: { candidates, goes } } }`. A line that cannot be written is lost, never an error. */
export function appendHistory(dir, { loop, rules }, { now = Date.now(), maxBytes = MAX_BYTES } = {}) {
	const file = historyFile(dir);
	try {
		mkdirSync(dir, { recursive: true });
		try {
			if (statSync(file).size >= maxBytes) renameSync(file, `${file}.1`);
		} catch {}
		appendFileSync(file, `${JSON.stringify({ at: new Date(now).toISOString(), loop, rules })}\n`);
	} catch {}
}

/**
 * Keeps a log that launchd holds open (the engine's standard output) from growing for ever: past `maxBytes` it is
 * copied to `<file>.1` (the older copy goes) and emptied in place, so the writer goes on at its start and two files
 * at most are kept. True when it rotated; a missing or unreadable log is false, never an error.
 */
export function rotateLog(file, { maxBytes = MAX_BYTES } = {}) {
	try {
		if (statSync(file).size < maxBytes) return false;
		copyFileSync(file, `${file}.1`);
		truncateSync(file, 0);
		return true;
	} catch {
		return false;
	}
}

/** Every readable line of both files, oldest first; a broken line is skipped. */
export function readHistory(dir) {
	const lines = [];
	for (const file of [`${historyFile(dir)}.1`, historyFile(dir)]) {
		let text = "";
		try {
			text = readFileSync(file, "utf8");
		} catch {
			continue;
		}
		for (const raw of text.split("\n")) {
			try {
				const line = JSON.parse(raw);
				if (typeof line?.at === "string" && line.rules && typeof line.rules === "object") lines.push(line);
			} catch {}
		}
	}
	return lines;
}

/**
 * The numbers of the last `days` days: passes per loop, and per rule the passes it had candidates in, the most
 * candidates in one pass, what would go in total and the last time something would.
 */
export function historyStats(lines, { days = 7, now = Date.now() } = {}) {
	const from = now - days * DAY_MS;
	const passes = { fast: 0, slow: 0 };
	const rules = {};
	// What each rule acts on, from the loop that wrote its lines: the fast loop acts on processes, the slow one on folders.
	const kinds = {};
	let first = null;
	for (const line of lines) {
		const t = Date.parse(line.at);
		if (!(t >= from && t <= now)) continue;
		first ??= line.at;
		if (line.loop in passes) passes[line.loop] += 1;
		for (const [name, r] of Object.entries(line.rules)) {
			const s = (rules[name] ??= { passes: 0, mostCandidates: 0, goes: 0, lastGoes: null });
			const candidates = Number(r?.candidates) || 0;
			const goes = Number(r?.goes) || 0;
			// A slow line lists every rule it asked, with zeros; only a line with something in it says what the rule acts on.
			if (candidates || goes) kinds[name] = line.loop === "fast" ? "processes" : "folders";
			if (candidates) s.passes += 1;
			s.mostCandidates = Math.max(s.mostCandidates, candidates);
			s.goes += goes;
			if (goes) s.lastGoes = line.at;
		}
	}
	return { days, first, passes, rules, kinds };
}

/** The stats as the command prints them. */
export function formatStats({ days, first, passes, rules, kinds = {} }) {
	const out = [`Swarm Janitor, the last ${days} days: ${passes.slow} slow loop passes, ${passes.fast} fast loop passes with something to act on.`];
	if (!first) return `${out[0]}\nNo history yet.\n`;
	out.push(`History from ${first}.`);
	const names = Object.keys(rules).sort();
	if (!names.length) out.push("No rule had candidates.");
	for (const name of names) {
		const r = rules[name];
		out.push(`${name}: candidates found in ${r.passes} passes (at most ${r.mostCandidates} at once); ${kinds[name] === "processes" ? "processes it would act on" : "folders that would go"}, a separate total: ${r.goes}${r.lastGoes ? `, last at ${r.lastGoes}` : ""}`);
	}
	return `${out.join("\n")}\n`;
}
