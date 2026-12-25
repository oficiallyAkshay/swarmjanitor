// The Mac app's source (mac/Sources/App, mac/Sources/SwarmJanitorCore/AppFlags.swift, Dashboard.swift) agrees with the engine
// that starts it, and the app is a front end only. Swift tests of the same rules run in CI on macOS (`swift test`).

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { RESTART_FLAG } from "../src/fseventsd.mjs";
import { HELPER_FLAG, HELPER_OFF } from "../src/spotlight.mjs";

const read = (p) => readFileSync(new URL(`../mac/${p}`, import.meta.url), "utf8");
const flagsSwift = read("Sources/SwarmJanitorCore/AppFlags.swift");
const appFiles = readdirSync(new URL("../mac/Sources/App", import.meta.url)).map((f) => `Sources/App/${f}`);
const front = [...appFiles, "Sources/SwarmJanitorCore/Dashboard.swift", "Sources/SwarmJanitorCore/ItemGroups.swift"].map((f) => [f, read(f)]);

test("the app handles every flag the engine passes, with the engine's exit code", () => {
	for (const flag of [HELPER_FLAG, RESTART_FLAG, "--services-off", "--services-on"]) assert.ok(flagsSwift.includes(`"${flag}"`), flag);
	assert.match(flagsSwift, new RegExp(`helperOff: Int32 = ${HELPER_OFF}\\b`));
});

test("the engine's services guard passes the flags the app handles", () => {
	const services = readFileSync(new URL("../src/services.mjs", import.meta.url), "utf8");
	assert.ok(services.includes('"--services-off"') && services.includes('"--services-on"'));
});

test("the app is a front end: it reads the API socket and none of the engine's files or logs", () => {
	assert.ok(front.some(([, text]) => text.includes("api.sock")));
	for (const [file, text] of front) {
		for (const own of ["status.json", "report.json", "history.jsonl", "engine.log", "state.json", "settings.json"]) assert.ok(!text.includes(own), `${file} reads ${own}`);
	}
});

test("the app runs as a menu bar item with no Dock icon", () => {
	const main = read("Sources/App/main.swift");
	assert.match(main, /\.accessory/);
	assert.match(read("Sources/App/Window.swift"), /statusItem\(withLength/);
});

test("a flag run shows no window and no prompt", () => {
	const main = read("Sources/App/main.swift");
	assert.match(main, /AppFlags\.parse/);
	assert.ok(main.indexOf("exit(") < main.indexOf("NSApplication"), "a request exits before the window code starts");
});

test("the window shows the API's clearable, backstop and never groups, each item with its reason, in files of their own", async () => {
	const contract = JSON.parse(readFileSync(new URL("../docs/api/openapi.json", import.meta.url), "utf8"));
	const groups = read("Sources/SwarmJanitorCore/ItemGroups.swift");
	const names = contract.paths["/v1/items"].get.parameters.find((p) => p.name === "group").schema.enum;
	for (const g of ["clearable", "backstop", "never"]) assert.ok(names.includes(g) && groups.includes(`("${g}",`), g);
	assert.ok(groups.includes("/v1/items?group="));
	assert.ok(read("Sources/App/ItemGroupsView.swift").includes("ItemGroups.lines"), "its view is its own file and shows every item's reason line");
	assert.ok(read("Sources/App/Window.swift").includes("ItemGroupsView(model: groups)"));
	// the made-up answers hold every field the contract requires of an item, and every field the app decodes
	const required = contract.components.schemas.Items.properties.items.items.required;
	for (const text of groups.match(/Data\(#"(.*)"#\.utf8\)/g)) {
		const body = JSON.parse(text.slice(7, -8));
		for (const item of body.items) for (const f of required) assert.ok(f in item, f);
		for (const f of contract.components.schemas.Items.required) assert.ok(f in body, f);
	}
});
