/**
 * src/facts.mjs — the facts of the rules that are data, read from src/facts.json: the one file both the Node and the
 * Rust engine read, so the two never drift apart. It holds, for each rule, its name (the key), about, subject, owner,
 * judge, act, on, marks (and rebuildable, inSessions, ownChecks), and the shipped protected list. A rule file adds only
 * its finding code: `{ ...ruleFacts("name"), find, idle, checks }`.
 */

import { readFileSync } from "node:fs";

export const FACTS = JSON.parse(readFileSync(new URL("./facts.json", import.meta.url), "utf8"));

/** The facts of the rule `name`, as a new object (marks copied, so a rule's marks are its own). */
export function ruleFacts(name) {
	const facts = FACTS.rules[name];
	if (!facts) throw new Error(`src/facts.json holds no rule ${name}`);
	return { name, ...facts, marks: { ...facts.marks } };
}
