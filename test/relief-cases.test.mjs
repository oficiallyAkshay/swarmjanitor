// The recorded relief cases (test/relief-cases/*.json): the order of acts, the names only named and the rebuildables
// left, as data a Rust engine reads too (rust/tests/relief_port.rs). The Node engine passes every case.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createRelief } from "../src/relief.mjs";

const NOW = 1_800_000_000_000;
const cases = JSON.parse(readFileSync(new URL("./relief-cases/relief.json", import.meta.url), "utf8"));
const FILES = { respawning: "respawning.json", denied: "denied.json", endedDay: "ended-day.json" };

for (const c of cases) {
	test(`relief case: ${c.id}`, async () => {
		const dir = mkdtempSync(join(tmpdir(), "relief-case-"));
		try {
			for (const [key, file] of Object.entries(FILES)) {
				writeFileSync(join(dir, file), JSON.stringify((c.state?.[key] ?? []).map(([name, ago]) => [name, NOW - ago])));
			}
			const acts = [];
			const relief = createRelief({
				now: () => NOW,
				dir,
				act: async (item) => {
					acts.push(item.path ?? item.command);
					return item.path ? { removed: true } : { ended: true };
				},
			});
			const goes = c.goes.map((g) => (g.path ? { path: g.path, verdict: { bytes: g.bytes, ...(g.waste === false ? { waste: false } : {}) } } : { ...g }));
			const got = await relief.run(goes, { pressed: () => c.pressed });
			assert.deepEqual({ acts, named: got.named, left: got.left }, c.expect);
		} finally {
			rmSync(dir, { recursive: true, force: true });
		}
	});
}
