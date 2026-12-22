// Every kind is tested as it arrives: for each registered rule, one planted finished item is removed or ended and one
// planted item to keep stays, on this Mac's real processes and folders. A rule with no planted pair fails here.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS } from "../src/judge.mjs";
import { RULES_DIR, loadRules } from "../src/rules.mjs";
import { checkRule, unplanted } from "./_lib/planted.mjs";

const { rules } = await loadRules(RULES_DIR, JUDGE_KINDS);

for (const rule of rules) {
	test(`every-kind: ${rule.name} removes or ends its planted finished item and keeps its planted item to keep`, async () => {
		const r = await checkRule(rule, { dir: RULES_DIR });
		assert.ok(["remove", "end"].includes(r.act), `act ${r.act}`);
		assert.equal(r.finishedGone, true, "the finished item is gone");
		assert.equal(r.keepStays, true, "the item to keep stays");
	});
}

// A rule as a pull request would add it, to show the harness on a folder rule and on a rule with no pair.
const IDLE_FOLDER = `
import { lstatSync, readdirSync } from "node:fs";
import { join } from "node:path";
export default {
	name: "idle-folder",
	about: "a folder under the root, unchanged for the idle minutes",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: { idleMinutes: 60 },
	find({ root }) {
		return readdirSync(root).filter((n) => n !== "settings").map((n) => ({ path: join(root, n) }));
	},
	idle({ path, now }, { idleMinutes }) {
		return now - lstatSync(path).mtimeMs >= idleMinutes * 60000 ? null : "changed within the idle minutes";
	},
};
`;

async function idleFolderRule() {
	const dir = mkdtempSync(join(tmpdir(), "rules-"));
	writeFileSync(join(dir, "idle-folder.mjs"), IDLE_FOLDER);
	const { rules: loaded } = await loadRules(dir, JUDGE_KINDS);
	return { dir, rule: loaded[0] };
}

test("every-kind-unplanted: a registered rule with no planted pair fails the harness, and is named", async () => {
	const { dir, rule } = await idleFolderRule();
	assert.deepEqual(unplanted([...rules, rule]), ["idle-folder"]);
	await assert.rejects(checkRule(rule, { dir }), /rule idle-folder has no planted pair/);
	assert.deepEqual(unplanted(rules), []);
});

test("every-kind-folder: a folder rule's planted finished folder is removed and its folder to keep stays", async () => {
	const { dir, rule } = await idleFolderRule();
	const old = new Date(Date.now() - 120 * 60_000);
	const pairs = {
		"idle-folder": {
			ctx: (root) => ({ root }),
			plant(root) {
				const finished = join(root, "finished");
				const keep = join(root, "keep");
				for (const p of [finished, keep]) mkdirSync(p);
				utimesSync(finished, old, old);
				return { finished: { path: finished }, keep: { path: keep } };
			},
		},
	};
	const r = await checkRule(rule, { dir, pairs });
	assert.deepEqual(r, { act: "remove", finishedGone: true, keepStays: true });
});
