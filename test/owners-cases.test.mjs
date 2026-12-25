// The owner cases (test/owner-cases/owners.json): what each owner reader answers for an item, as data the Rust engine reads
// too. Each reader answers `yes` (its session is over), `no` with why, or `not mine`.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { boardOwner } from "../src/owners/board.mjs";
import { desktopOwner } from "../src/owners/desktop.mjs";
import { headlessOwner } from "../src/owners/headless.mjs";
import { processOwner } from "../src/owners/process.mjs";
import { board, workBoard } from "./_lib/plant.mjs";

const cases = JSON.parse(readFileSync(new URL("./owner-cases/owners.json", import.meta.url), "utf8"));
const fill = (v, root) => JSON.parse(JSON.stringify(v).replaceAll("$ROOT", root.replaceAll("\\", "\\\\")));

function plantFiles(root, c) {
	for (const d of c.dirs ?? []) mkdirSync(join(root, d), { recursive: true });
	for (const [rel, body] of Object.entries(c.files ?? {})) {
		mkdirSync(dirname(join(root, rel)), { recursive: true });
		writeFileSync(join(root, rel), typeof body === "string" ? body.replaceAll("$ROOT", root) : JSON.stringify(fill(body, root)));
	}
}

function readerOf(c, root) {
	const cache = { data: { records: {}, short: {}, mentions: {}, seen: {} } };
	const once = {};
	if (c.reader === "process") return processOwner({ procs: c.procs });
	if (c.reader === "board") return boardOwner({ boards: [c.tickets ? workBoard(root, c.tickets) : board(root, c.runs)] });
	if (c.reader === "desktop") return desktopOwner({ sessionsDir: join(root, "sessions"), registryPath: join(root, "registry.json"), historyDir: join(root, "history"), cache, once });
	return headlessOwner({ headlessDir: join(root, "sessions"), historyDir: join(root, "history"), cache, once, alive: (pid) => c.alive.includes(pid) });
}

for (const c of cases) {
	test(`owner case: ${c.id}`, () => {
		const root = mkdtempSync(join(tmpdir(), "owners-"));
		try {
			plantFiles(root, c);
			const ask = readerOf(c, root);
			for (const { item, answer, why } of c.items) {
				const [got, gotWhy] = [ask(fill(item, root))].flat();
				assert.deepEqual({ answer: got, ...(gotWhy ? { why: gotWhy } : {}) }, { answer, ...(why ? { why } : {}) }, JSON.stringify(item));
			}
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});
}

test("owner cases: every reader has a case", () => {
	assert.deepEqual([...new Set(cases.map((c) => c.reader))].sort(), ["board", "desktop", "headless", "process"]);
});
