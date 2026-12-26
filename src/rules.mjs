/**
 * src/rules.mjs — the registry of rules. Each rule is one file in src/rules/ that describes a kind by its shape and
 * ownership, never by a list of names, and exports it as default:
 *
 *   name        the file's name without `.mjs`; the judge knows the kind by it
 *   about       one line: the shape it finds (a folder that holds a git checkout, a process whose parent is gone)
 *   subject     "folder" (the slow loop finds it) or "process" (the fast loop finds it)
 *   owner       how its owner is read: "session" (the owner readers, src/owners/), "parent" (its parent process, from
 *               the process list alone) or "none" (no owner: only idle decides)
 *   idle(item, marks)   null when it counts as idle, else the reason it stays
 *   rebuildable true when it can be made again (it then goes only under pressure)
 *   inSessions  optional, true: its finds are an open session's spare parts, so while memory is hot it reaches under
 *               a session the protected list guards (never the session itself), and what it finds there is rebuildable
 *   act         what to do with it: "remove", "end", "pause", "lower", "resume" or "name"
 *   marks       its default marks: numbers, true or false, or strings
 *   on          its default switch
 *   find(ctx, marks)    the candidates: `{ path, ... }` for a folder, a process record for a process
 *   checks      optional: more judge checks, run after "is it safe to touch?" and before idle (src/judge.mjs); one
 *               marked `early: true` (cheap, and never lifted by time) runs right after the owner questions
 *   judge       optional: a kind the judge holds (its checks, which read the owner themselves); with it, or with
 *   ownChecks   true (a rule with no owner whose own checks hold them), a rule carried over from an older tool runs
 *               its proven checks in place of the questions below
 *
 * The one judge (src/judge.mjs) asks every candidate the same questions in order, and the first keep wins: can its
 * owner be read, is its owner alive, is it in use, does it hold work saved nowhere else, is it protected, is it safe
 * to touch, is it idle past its mark, can it be rebuilt. Waste goes on every run; a rebuildable thing only under
 * pressure; a process with a live owner is paused when CPU is hot or a memory spell lasts 2 minutes, and never ended.
 *
 * A file that does not load or breaks this contract is refused and named; the others still run. The user's file
 * `rules.json` in the settings folder sets a rule's switch and marks: `{ "<rule>": { "on": false, "marks": { ... } } }`.
 * It is read again whenever it changes; a part of it that does not fit is refused and named, and the rest holds.
 * Its `protected` part adds apps to the protected list (src/protected.mjs); a rule may not take that name.
 */

import { lstatSync, opendirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { JUDGE_CHECKS, judge } from "./judge.mjs";
import { askOnce, jobKeep } from "./launchd.mjs";
import { realMb } from "./memreader.mjs";
import { commandName } from "./names.mjs";
import { under } from "./probes.mjs";
import { pidMap } from "./proc.mjs";
import { DEFAULT_PROTECTED, userProtected } from "./protected.mjs";

export const RULES_DIR = fileURLToPath(new URL("./rules/", import.meta.url));
const SUBJECTS = ["folder", "process"];
const OWNERS = ["session", "parent", "none"];
export const ACTS = ["remove", "end", "pause", "lower", "resume", "name"];
/** The key of the user's file that holds the apps the user adds to the protected list. */
const PROTECTED_KEY = "protected";
/** The user's file of switches and marks, in the settings folder. */
export const rulesFile = (dir) => join(dir, "rules.json");

const isMark = (v) => (typeof v === "number" && Number.isFinite(v)) || typeof v === "boolean" || typeof v === "string";
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/** Why `rule` from `file` breaks the contract, or null. `taken` holds names already in use. */
function ruleFault(rule, file, taken = new Set()) {
	if (!isObject(rule)) return "exports no rule as default";
	const name = basename(file, ".mjs");
	if (rule.name !== name) return `its name is not ${name}`;
	if (taken.has(name)) return "a kind the judge already has";
	if (name === PROTECTED_KEY) return "the rules config keeps this name for the protected list";
	if (typeof rule.about !== "string" || !rule.about.trim()) return "no about line";
	if ("names" in rule) return "a rule describes a kind by its shape, never by a list of names";
	if (!SUBJECTS.includes(rule.subject)) return `subject is not one of ${SUBJECTS.join(", ")}`;
	if (!OWNERS.includes(rule.owner)) return `owner is not one of ${OWNERS.join(", ")}`;
	if (!ACTS.includes(rule.act)) return `act is not one of ${ACTS.join(", ")}`;
	if (typeof rule.rebuildable !== "boolean") return "rebuildable is not true or false";
	if (typeof rule.on !== "boolean") return "on is not true or false";
	if (!isObject(rule.marks) || !Object.values(rule.marks).every(isMark)) return "marks are not numbers, true or false, or strings";
	if (typeof rule.find !== "function") return "no find";
	if (typeof rule.idle !== "function") return "no idle";
	if (rule.checks !== undefined && !(Array.isArray(rule.checks) && rule.checks.every((c) => typeof c === "function"))) return "checks are not functions";
	if (rule.judge !== undefined && !Object.hasOwn(JUDGE_CHECKS, rule.judge)) return `judge is not one of ${Object.keys(JUDGE_CHECKS).join(", ")}`;
	if (rule.ownChecks !== undefined && !(rule.ownChecks === true && rule.owner === "none")) return "ownChecks is set only to true, on a rule with no owner";
	if (rule.inSessions !== undefined && !(rule.inSessions === true && rule.subject === "process")) return "inSessions is set only to true, on a process rule";
	return null;
}

/** Every rule file in `dir`: `{ rules, refused: [{ file, why }] }`. `taken`: kind names a rule may not take. */
export async function loadRules(dir = RULES_DIR, taken = []) {
	const rules = [];
	const refused = [];
	const used = new Set(taken);
	let files;
	try {
		files = readdirSync(dir).filter((f) => f.endsWith(".mjs")).sort();
	} catch (e) {
		return { rules, refused: [{ file: dir, why: e.message }] };
	}
	for (const file of files) {
		let rule;
		try {
			rule = (await import(pathToFileURL(join(dir, file)).href)).default;
		} catch (e) {
			refused.push({ file, why: `does not load: ${e.message}` });
			continue;
		}
		const why = ruleFault(rule, file, used);
		if (why) refused.push({ file, why });
		else {
			used.add(rule.name);
			rules.push(rule);
		}
	}
	return { rules, refused };
}

/**
 * Each rule with its switch and marks: the rule's defaults, then what `user` (the parsed rules.json) sets. A part of
 * the user's file that fits no rule, mark or type is named in `refused` and left out. `protected` is the shipped
 * protected list with the user's apps added.
 */
function applySettings(rules, user = {}) {
	const added = userProtected(user[PROTECTED_KEY]);
	const refused = added.refused.map((why) => ({ file: "rules.json", why }));
	const byName = new Map(rules.map((r) => [r.name, r]));
	for (const name of Object.keys(user)) if (name !== PROTECTED_KEY && !byName.has(name)) refused.push({ file: "rules.json", why: `no rule named ${name}` });
	const active = rules.map((rule) => {
		const set = user[rule.name];
		const marks = { ...rule.marks };
		let on = rule.on;
		if (set === undefined) return { rule, on, marks };
		if (!isObject(set)) {
			refused.push({ file: "rules.json", why: `${rule.name} is not an object` });
			return { rule, on, marks };
		}
		if ("on" in set) {
			if (typeof set.on === "boolean") on = set.on;
			else refused.push({ file: "rules.json", why: `${rule.name}.on is not true or false` });
		}
		for (const [key, value] of Object.entries(isObject(set.marks) ? set.marks : {})) {
			if (!Object.hasOwn(rule.marks, key)) refused.push({ file: "rules.json", why: `${rule.name} has no mark ${key}` });
			else if (typeof value !== typeof rule.marks[key] || !isMark(value)) refused.push({ file: "rules.json", why: `${rule.name}.marks.${key} is not a ${typeof rule.marks[key]}` });
			else marks[key] = value;
		}
		if ("marks" in set && !isObject(set.marks)) refused.push({ file: "rules.json", why: `${rule.name}.marks is not an object` });
		return { rule, on, marks };
	});
	return { active, refused, protected: [...DEFAULT_PROTECTED, ...added.entries] };
}

/**
 * The registry the engine runs. `load()` reads the rule files once; `current()` gives
 * `{ rules: Map(name -> { rule, on, marks }), protected, refused }` and reads the user's file again when it changed (one stat).
 * A user file that cannot be read as JSON is refused and named, and the last good settings hold.
 */
export function createRegistry({ dir = RULES_DIR, settings, taken = [], log = () => {} } = {}) {
	let loaded = { rules: [], refused: [] };
	let user = {};
	let userFault = null;
	let stamp;
	let view = null;

	const readUser = () => {
		let st = null;
		try {
			st = statSync(settings);
		} catch {}
		const now = st ? `${st.mtimeMs}:${st.size}:${st.ino}` : "none";
		if (now === stamp && view) return false;
		stamp = now;
		if (!st) {
			user = {};
			userFault = null;
			return true;
		}
		try {
			const parsed = JSON.parse(readFileSync(settings, "utf8"));
			if (!isObject(parsed)) throw new Error("not an object");
			user = parsed;
			userFault = null;
		} catch (e) {
			userFault = { file: "rules.json", why: `not read, the last good settings hold: ${e.message}` };
		}
		return true;
	};

	const build = () => {
		const { active, refused, protected: list } = applySettings(loaded.rules, user);
		view = { rules: new Map(active.map((a) => [a.rule.name, a])), protected: list, refused: [...loaded.refused, ...(userFault ? [userFault] : []), ...refused] };
		log({ rules: { on: active.filter((a) => a.on).map((a) => a.rule.name), off: active.filter((a) => !a.on).map((a) => a.rule.name), refused: view.refused } });
	};

	return {
		async load() {
			loaded = await loadRules(dir, taken);
			view = null;
			readUser();
			build();
			return view;
		},
		current() {
			if (settings && readUser()) build();
			else if (!view) build();
			return view;
		},
	};
}

/** The switched-on rules of `subject` in `view`. */
const onRules = (view, subject) => [...(view?.rules?.values() ?? [])].filter((a) => a.on && a.rule.subject === subject);

/** What changes when a folder changes, or null when it cannot be read (never cached). */
function folderPrint(path) {
	try {
		const st = lstatSync(path);
		return `${st.mtimeMs}:${st.ctimeMs}:${st.ino}`;
	} catch {
		return null;
	}
}

/**
 * The folders right inside each root, links left out, one at a time: a temp folder of 70,000 folders is never one list.
 * A root that cannot be read gives none.
 */
function* foldersIn(roots) {
	for (const root of roots) {
		const base = under(root);
		let dir;
		try {
			dir = opendirSync(root);
		} catch {
			continue;
		}
		try {
			for (let e; (e = dir.readSync()) !== null; ) if (e.isDirectory()) yield base + e.name;
		} catch {
		} finally {
			dir.closeSync();
		}
	}
}

/** A slow-loop item: its print, and its check, the judge's verdict. */
const folderItem = (c, kind, look) => ({
	...c,
	rule: kind,
	print: () => folderPrint(c.path),
	check: () => judge(kind, { ...c, look: look(), now: Date.now() }),
});

/**
 * The slow loop's finders, one per switched-on folder rule: each gives the items slowPass (src/slow.mjs) takes (an
 * array, or for the backstop roots one folder at a time), and
 * an item's check is the judge's verdict on it. A finder that throws is named in the log and finds nothing; the
 * other rules still run. `look()` gives what the judge reads (owner readers, process lists) at the time of a check.
 * Last, every folder right inside `ctx.backstopRoots` (the temp, scratch and code folders) that no rule found is
 * judged as `no-rule-folder`: by the owner questions and the backstop alone.
 */
export function folderFinders(view, { ctx = {}, look = () => ({}), log = () => {}, only = null } = {}) {
	const found = new Set();
	// Each finder carries its rule's name, for the walk's stage times.
	const named = (rule, find) => Object.assign(find, { rule });
	// `only(rule)`: the rules this walk asks (a session end's walk: the rules whose owner is a session), and no backstop.
	const finders = onRules(view, "folder").filter(({ rule }) => !only || only(rule)).map(({ rule, marks }) => named(rule.name, async () => {
		let items;
		try {
			items = await rule.find(ctx, marks);
		} catch (e) {
			log({ rule: rule.name, error: String(e?.message ?? e) });
			return [];
		}
		items = Array.isArray(items) ? items : [];
		for (const c of items) found.add(c.path);
		// One item at a time, as the walk reads them: the walk never holds a made item for every candidate at once.
		return (function* () {
			for (const c of items) yield folderItem(c, rule.name, look);
		})();
	}));
	const roots = only ? [] : (ctx.backstopRoots ?? []);
	function* unruled() {
		for (const path of foldersIn(roots)) if (!found.has(path) && !roots.includes(path)) yield folderItem({ path }, "no-rule-folder", look);
	}
	if (roots.length) finders.push(named("no-rule-folder", async () => unruled()));
	return finders;
}

/**
 * The fast loop's pass over the process list: each switched-on process rule finds its candidates in `processes`, and
 * the judge decides each. `look` (and `ctx.look`) adds what the judge and the rules' checks read beside the list
 * (`cpuHot`, `memHot`, `protected`, `tcpOf`). Gives `{ [rule]: { candidates, pids, goes: [{ ...proc, act, remove |
 * pause }] } }` (`pids`: every candidate's); a rule whose find throws is named in the log and left out. The processes
 * of this user that no rule found are judged as `no-rule-process`: one whose owner is gone is only named (`act`
 * "name"), never ended. `onSeen(proc, verdict, kind)` gets every candidate's verdict.
 */
export async function processPass(view, { processes, ctx = {}, look = {}, log = () => {}, onSeen = () => {} }) {
	const out = {};
	if (!Array.isArray(processes)) return out;
	const seen = { ...ctx.look, ...look, procs: processes };
	const found = new Set();
	const byPid = pidMap(processes);
	const memo = verdictMemo(view, seen);
	// Asked once a pass, and only when something would go: a job launchd runs is kept by every rule.
	const jobs = askOnce(seen.launchdJobs);
	const decide = async (kind, list) => {
		const goes = [];
		for (const p of list) {
			let v = kind === "no-rule-process" ? await settled(memo, kind, p, byPid, seen) : await judge(kind, { ...p, look: seen, now: Date.now() });
			if (v.keep === undefined && v.act !== "name") {
				const why = jobKeep(p, processes, await jobs());
				if (why) v = { keep: why };
			}
			onSeen(p, v, kind);
			if (v.keep === undefined) goes.push({ ...p, rule: kind, act: v.act, waste: v.waste, ...(v.pause ? { pause: v.pause } : { remove: v.remove }) });
		}
		return { candidates: list.length, pids: list.map((p) => p.pid), goes };
	};
	for (const { rule, marks } of onRules(view, "process")) {
		let list;
		try {
			list = await rule.find({ ...ctx, processes }, marks);
		} catch (e) {
			log({ rule: rule.name, error: String(e?.message ?? e) });
			continue;
		}
		list = Array.isArray(list) ? list : [];
		for (const p of list) found.add(p.pid);
		out[rule.name] = await decide(rule.name, list);
	}
	const uid = ctx.uid ?? process.getuid?.();
	out["no-rule-process"] = await decide("no-rule-process", processes.filter((p) => !found.has(p.pid) && p.uid === uid));
	memo.sweep();
	return out;
}

/**
 * The verdicts of the processes no rule matches, kept from one fast pass to the next: nearly every process of the list is
 * one of these, and each pass judged all of them again, though the verdict is a function of the process (its id, start,
 * parent, user and command), whether its parent is in the list, the rules' view and the protected list. A changed view
 * (a rule switched, a mark moved) starts the memo empty. A verdict that carries an error is never kept.
 */
const memos = new WeakMap();
function verdictMemo(view, seen) {
	let m = view && typeof view === "object" ? memos.get(view) : null;
	if (!m) {
		m = { kept: new Map(), pass: 0 };
		if (view && typeof view === "object") memos.set(view, m);
	}
	const pass = ++m.pass;
	return {
		get: (key, sig) => {
			const hit = m.kept.get(key);
			if (!hit || hit.sig !== sig || hit.protectedList !== seen.protected) return null;
			hit.pass = pass;
			return hit.v;
		},
		set: (key, sig, v) => m.kept.set(key, { sig, v, protectedList: seen.protected, pass }),
		// What this pass did not ask for is no longer in the list, and is let go: the memo holds one pass's processes at most.
		sweep: () => {
			for (const [k, e] of m.kept) if (e.pass !== pass) m.kept.delete(k);
		},
	};
}

async function settled(memo, kind, p, byPid, seen) {
	const key = `${p.pid}@${p.startKey ?? p.started}`;
	const sig = `${p.ppid}|${byPid.has(p.ppid) ? 1 : 0}|${p.uid}|${p.command}|${seen.cpuHot ? 1 : 0}${seen.memHot ? 1 : 0}${seen.memLong ? 1 : 0}`;
	const hit = memo.get(key, sig);
	if (hit) return hit;
	const v = await judge(kind, { ...p, look: seen, now: Date.now() });
	if (!v.error) memo.set(key, sig, v);
	return v;
}

/** How many processes no rule matched a pass names, largest first. */
const UNMATCHED_NAMED = 5;

/**
 * The largest processes no rule of `pass` (processPass's result) matched, each by a safe name and its memory in MB.
 * They are never ended, since ending an unknown process is unsafe: they are only named, so new rules get written.
 */
export function unmatched(processes, pass, { self = process.pid, count = UNMATCHED_NAMED } = {}) {
	if (!Array.isArray(processes)) return [];
	const matched = new Set(Object.entries(pass ?? {}).flatMap(([name, r]) => (name === "no-rule-process" ? [] : (r.pids ?? []))));
	return processes
		.filter((p) => !matched.has(p.pid) && p.pid !== self && typeof p.command === "string")
		.sort((a, b) => realMb(b) - realMb(a))
		.slice(0, count)
		.map((p) => ({ pid: p.pid, name: commandName(p.command), mb: Math.round(realMb(p)) }));
}
