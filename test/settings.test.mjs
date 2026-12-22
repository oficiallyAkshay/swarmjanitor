// settings.json: its boards are read, read again on a change, a bad entry is refused and named, and a file that is
// not JSON keeps the last good settings.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createSettings, settingsFile } from "../src/settings.mjs";

test("settings: boards are read and read again; bad entries are refused; bad JSON keeps the last good", () => {
	const dir = mkdtempSync(join(tmpdir(), "settings-"));
	const lines = [];
	const s = createSettings(dir, { log: (o) => lines.push(o) });
	assert.deepEqual(s.current(), { boards: [] });
	const board = { db: "/srv/board/board.db", worktrees: "/srv/board/wt" };
	writeFileSync(settingsFile(dir), JSON.stringify({ boards: [board, { db: "board.db", worktrees: "/srv/wt" }] }));
	assert.deepEqual(s.current(), { boards: [board] });
	assert.deepEqual(lines, [{ settings: "settings.json", refused: "boards[1]: not { db, worktrees } as absolute paths" }]);
	writeFileSync(settingsFile(dir), "{ not json");
	assert.deepEqual(s.current(), { boards: [board] });
	assert.match(lines.at(-1).refused, /^not read, the last good settings hold/);
	writeFileSync(settingsFile(dir), JSON.stringify({ boards: "x" }));
	assert.deepEqual(s.current(), { boards: [] });
	rmSync(settingsFile(dir));
	assert.deepEqual(s.current(), { boards: [] });
});

test("settings-owner-commands: each owner command is a list of strings with an absolute program first; others are refused and named", () => {
	const dir = mkdtempSync(join(tmpdir(), "settings-"));
	const lines = [];
	const s = createSettings(dir, { log: (o) => lines.push(o) });
	const good = ["/opt/demo/bin/owner", "--quiet"];
	writeFileSync(settingsFile(dir), JSON.stringify({ ownerCommands: [good, ["owner"], "x"] }));
	assert.deepEqual(s.current(), { boards: [], ownerCommands: [good] });
	assert.deepEqual(lines.map((l) => l.refused), ["ownerCommands[1]: not a list of strings with an absolute program path first", "ownerCommands[2]: not a list of strings with an absolute program path first"]);
	writeFileSync(settingsFile(dir), JSON.stringify({ ownerCommands: {} }));
	assert.deepEqual(s.current(), { boards: [] });
	assert.equal(lines.at(-1).refused, "ownerCommands: not a list");
});
