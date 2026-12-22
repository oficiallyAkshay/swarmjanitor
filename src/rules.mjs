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
 *   act         what to do with it: "remove", "end", "pause" or "name"
 *   marks       its default marks: numbers, true or false, or strings
 *   on          its default switch
 *   find(ctx, marks)    the candidates: `{ path, ... }` for a folder, a process record for a process
 *   checks      optional: more judge checks, run after the owner and before idle (src/judge.mjs)
 *
 * A file that does not load or breaks this contract is refused and named; the others still run. The user's file
 * `rules.json` in the settings folder sets a rule's switch and marks: `{ "<rule>": { "on": false, "marks": { ... } } }`.
 * It is read again whenever it changes; a part of it that does not fit is refused and named, and the rest holds.
 * Its `protected` part adds apps to the protected list (src/protected.mjs); a rule may not take that name.
 */

import { lstatSync, readFileSync, readdirSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { judge } from "./judge.mjs";
import { DEFAULT_PROTECTED, userProtected } from "./protected.mjs";

export const RULES_DIR = fileURLToPath(new URL("./rules/", import.meta.url));
export const SUBJECTS = ["folder", "process"];
export const OWNERS = ["session", "parent", "none"];
export const ACTS = ["remove", "end", "pause", "name"];
/** The key of the user's file that holds the apps the user adds to the protected list. */
export const PROTECTED_KEY = "protected";
/** The user's file of switches and marks, in the settings folder. */
export const rulesFile = (dir) => join(dir, "rules.json");

const isMark = (v) => (typeof v === "number" && Number.isFinite(v)) || typeof v === "boolean" || typeof v === "string";
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/** Why `rule` from `file` breaks the contract, or null. `taken` holds names already in use. */
export function ruleFault(rule, file, taken = new Set()) {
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
export function applySettings(rules, user = {}) {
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
 * The slow loop's finders, one per switched-on folder rule: each gives the items slowPass (src/slow.mjs) takes, and
 * an item's check is the judge's verdict on it. A finder that throws is named in the log and finds nothing; the
 * other rules still run. `look()` gives what the judge reads (owner readers, process lists) at the time of a check.
 */
export function folderFinders(view, { ctx = {}, look = () => ({}), log = () => {} } = {}) {
	return onRules(view, "folder").map(({ rule, marks }) => async () => {
		let found;
		try {
			found = await rule.find(ctx, marks);
		} catch (e) {
			log({ rule: rule.name, error: String(e?.message ?? e) });
			return [];
		}
		return (Array.isArray(found) ? found : []).map((c) => ({
			...c,
			rule: rule.name,
			print: () => folderPrint(c.path),
			check: async () => (await judge(rule.name, { ...c, look: look(), now: Date.now() })).keep ?? null,
		}));
	});
}

/**
 * The fast loop's pass over the process list: each switched-on process rule finds its candidates in `processes`, and
 * the judge decides each. Gives `{ [rule]: { candidates, goes: [{ ...proc, act, remove }] } }`; a rule whose find
 * throws is named in the log and left out.
 */
export async function processPass(view, { processes, ctx = {}, log = () => {} }) {
	const out = {};
	if (!Array.isArray(processes)) return out;
	for (const { rule, marks } of onRules(view, "process")) {
		let found;
		try {
			found = await rule.find({ ...ctx, processes }, marks);
		} catch (e) {
			log({ rule: rule.name, error: String(e?.message ?? e) });
			continue;
		}
		const goes = [];
		for (const p of Array.isArray(found) ? found : []) {
			const v = await judge(rule.name, { ...p, look: { procs: processes }, now: Date.now() });
			if (v.keep === undefined) goes.push({ ...p, act: v.act, remove: v.remove });
		}
		out[rule.name] = { candidates: found?.length ?? 0, goes };
	}
	return out;
}
