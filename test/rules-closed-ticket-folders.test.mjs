// The closed-ticket-folders rule: a folder of a closed ticket goes, a folder of an open ticket stays, and a folder with
// no known ticket is kept and named. Real folders and a real records file under a made-up root.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { boardOwner, ticketOfFolder } from "../src/owners/board.mjs";
import { RULES_DIR, createRegistry } from "../src/rules.mjs";
import { workBoard } from "./_lib/plant.mjs";

const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());

const NAME = "closed-ticket-folders";
const DAY = 86_400_000;

async function sweep(boards) {
	const { rule, marks } = registry.current().rules.get(NAME);
	const owner = boardOwner({ boards });
	const out = {};
	for (const c of await rule.find({ boards }, marks)) {
		out[c.path.split("/").pop()] = await judge(NAME, { ...c, now: Date.now() + 20 * DAY, look: { cwds: [], procs: [], openPaths: [], owners: [async (i) => owner(i)] } });
	}
	return out;
}

const newRoot = () => realpathSync(mkdtempSync(join(tmpdir(), "closed-tickets-")));

test("closed-ticket-folders: names a folder's ticket however it is spelled", () => {
	assert.equal(ticketOfFolder("oss-4507-job"), "OSS-4507");
	assert.equal(ticketOfFolder("oss4507"), "OSS-4507");
	assert.equal(ticketOfFolder("scratch"), null);
});

test("closed-ticket-folders: a closed ticket's folder goes, an open one's stays, an unknown one is kept and named", async () => {
	const root = newRoot();
	const boards = [workBoard(root, { "ABC-1": "done", "ABC-2": "running", "ABC-3": "waiting" })];
	for (const f of ["abc-1-job", "abc1", "abc2", "abc-3-x", "notes", "abc9"]) mkdirSync(join(root, "work", f));
	const v = await sweep(boards);
	assert.equal(v["abc-1-job"].keep, undefined, "closed ticket: goes");
	assert.equal(v.abc1.keep, undefined);
	assert.ok(v.abc2.keep, "open ticket: stays");
	assert.ok(v["abc-3-x"].keep);
	assert.ok(v.notes.keep, "no ticket in the name: kept");
	assert.ok(v.abc9.keep, "a ticket the board does not know: kept");
	assert.match(JSON.stringify(v.abc9.keep), /no known ticket/);
});

test("closed-ticket-folders: finds nothing with no work folder, and keeps all with no tickets table", async () => {
	const { rule, marks } = registry.current().rules.get(NAME);
	assert.deepEqual(await rule.find({}, marks), []);
	const root = newRoot();
	const boards = [workBoard(root, {})];
	mkdirSync(join(root, "work", "abc1"));
	assert.ok((await sweep(boards)).abc1.keep);
});
