// The distribution dashboard's read, /v1/cleared (docs/api/openapi.json): the contract's example holds every split with an
// unknown part, the stand-in serves it, the engine answers it (empty until its history is kept), and the Swift model's
// made-up answer is that same example. The splits, periods, drill-down and the unknown part are tested in Swift
// (mac/Tests/SwarmJanitorCoreTests/DistributionTests.swift), which runs on macOS in CI.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createApi } from "../src/api.mjs";
import { createStandin, examplesOf } from "../src/api-standin.mjs";
import { check, get, spec } from "./_lib/openapi.mjs";

const SPLITS = ["app", "type", "source", "company", "agent", "session", "rule"];
const example = () => examplesOf(spec())["/v1/cleared"].ok;

test("the contract's cleared example has every split, both outcomes, each measure and an unknown part", () => {
	const doc = spec();
	const ok = doc.paths["/v1/cleared"].get.responses[200].content["application/json"];
	assert.deepEqual(check(ok.schema, ok.example, doc), []);
	const items = ok.example.items;
	for (const split of SPLITS) {
		assert.ok(items.some((i) => typeof i[split] === "string"), `${split} has a value`);
		assert.ok(items.some((i) => i[split] === null), `${split} has an unknown line`);
	}
	assert.deepEqual([...new Set(items.map((i) => i.outcome))].sort(), ["cleared", "left"]);
	assert.ok(items.some((i) => i.bytes > 0) && items.some((i) => i.memoryMb > 0));
	assert.ok(items.filter((i) => i.outcome === "left").every((i) => i.reason), "what it left alone has its reason");
	assert.ok(ok.example.disk.length >= 2, "a free-disk line");
});

test("the stand-in serves the cleared example and pages it", async () => {
	const file = join(mkdtempSync(join(tmpdir(), "sj-dist-")), "s.sock");
	const standin = createStandin({ file });
	await standin.listen();
	try {
		const first = (await get(file, "/v1/cleared?limit=4")).body;
		assert.equal(first.items.length, 4);
		assert.equal(first.next, "4");
		const rest = (await get(file, "/v1/cleared?limit=4&after=4")).body;
		assert.deepEqual([...first.items, ...rest.items], example().items);
		assert.equal(rest.next, null);
	} finally {
		await standin.close();
	}
});

test("the engine answers cleared: empty until its history is kept, and refuses a period it does not know", () => {
	const api = createApi({ dir: mkdtempSync(join(tmpdir(), "sj-dist-")), state: () => ({}) });
	const ok = api.answer("/v1/cleared", new URLSearchParams("period=today"));
	assert.equal(ok.status, 200);
	assert.deepEqual([ok.body.items, ok.body.disk, ok.body.period, ok.body.total], [[], [], "today", 0]);
	assert.equal(api.answer("/v1/cleared").body.period, "7d");
	assert.equal(api.answer("/v1/cleared", new URLSearchParams("period=year")).status, 400);
});

test("the Swift model's made-up answer is the contract's example, and the view reads only the API", () => {
	const swift = readFileSync(new URL("../mac/Sources/SwarmJanitorCore/Distribution.swift", import.meta.url), "utf8");
	const block = swift.split('madeUpCleared = Data("""')[1].split('"""')[0];
	assert.deepEqual(JSON.parse(block), example());
	for (const split of SPLITS) assert.ok(swift.includes(`case ${SPLITS.join(", ")}`) && swift.includes(`case .${split}:`), split);
	const view = readFileSync(new URL("../mac/Sources/App/DistributionView.swift", import.meta.url), "utf8");
	assert.ok(view.includes("Distribution."));
});
