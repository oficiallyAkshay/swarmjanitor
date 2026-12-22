// The folders of the transcript history are kept in a list beside the cache (src/owners/transcripts.mjs), so a new
// engine reads only the folders that changed since the list was written, never all of them: each engine process is a
// fresh copy of the module here, and every folder it lists (node:fs readdirSync) is counted.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache } from "../src/cache.mjs";

let listed = null;
const realReaddir = fs.readdirSync;
fs.readdirSync = function (path, ...rest) {
	if (listed && typeof path === "string") listed.push(path);
	return realReaddir.call(this, path, ...rest);
};
syncBuiltinESMExports();

// A module copy of its own, as a new engine process has: it holds no folder yet.
let copies = 0;
const newEngine = async () => (await import(`../src/owners/transcripts.mjs?engine=${++copies}`)).shortScratchesOf;

const line = (id, n) => `${JSON.stringify({ sessionId: id, scratchpadDirectory: `/t/claude-501/s/${n}/scratchpad` })}\n`;

test("transcripts-kept: a new engine lists the history folder from the kept list and reads only the folders that changed", async () => {
	const root = fs.mkdtempSync(join(tmpdir(), "kept-"));
	const history = join(root, "projects");
	const PROJECTS = 40;
	// Each project folder holds a session's transcript and, below it, that session's helper transcripts.
	for (let p = 0; p < PROJECTS; p++) {
		const project = join(history, `-w-project-${p}`);
		fs.mkdirSync(join(project, `session-${p}`, "subagents"), { recursive: true });
		fs.writeFileSync(join(project, `session-${p}.jsonl`), line(`session-${p}`, 100 + p));
		fs.writeFileSync(join(project, `session-${p}`, "subagents", "agent-1.jsonl"), "{}\n");
	}
	const dir = join(root, "settings");
	const list = join(dir, "transcripts.list");
	// A session whose working directory names no folder of the history: its transcript is looked for in every folder.
	const ask = async (id) => {
		const short = await newEngine();
		listed = [];
		const said = short({ historyDir: history, cache: openCache(dir) }, id, ["/moved/away"]);
		const read = listed.filter((p) => p.startsWith(history));
		listed = null;
		return { said, read };
	};

	const first = await ask("session-7");
	assert.deepEqual(first.said, { own: "107", all: ["107"] });
	assert.equal(first.read.length, 1 + PROJECTS * 3, "the first engine lists every folder");
	const kept = fs.readFileSync(list, "utf8");
	assert.equal(kept.split("\n").filter(Boolean).length, 1 + 1 + PROJECTS * 3, "one line for the list and one for each folder");

	const second = await ask("session-7");
	assert.deepEqual(second.said, first.said);
	assert.deepEqual(second.read, [], "a new engine reads no folder that did not change");

	// A session writes its transcript into one project folder: only that folder is read again, and the transcript is found.
	fs.writeFileSync(join(history, "-w-project-3", "session-new.jsonl"), line("session-new", 555));
	const third = await ask("session-new");
	assert.deepEqual(third.said, { own: "555", all: ["555"] });
	assert.deepEqual(third.read, [join(history, "-w-project-3")]);
	assert.equal(fs.readFileSync(list, "utf8"), kept, "the list is not written again within the hour");

	// A list that cannot be read is made again from a full listing.
	fs.writeFileSync(list, "not a list\n");
	const fourth = await ask("session-new");
	assert.deepEqual(fourth.said, third.said);
	assert.equal(fourth.read.length, 1 + PROJECTS * 3);
	assert.ok(fs.readFileSync(list, "utf8").startsWith('{"format":1,'));
});
