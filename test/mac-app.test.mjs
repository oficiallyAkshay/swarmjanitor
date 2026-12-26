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
const front = [...appFiles, "Sources/SwarmJanitorCore/Dashboard.swift", "Sources/SwarmJanitorCore/Distribution.swift", "Sources/SwarmJanitorCore/ItemGroups.swift"].map((f) => [f, read(f)]);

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

// What a scanner of its own would call: opening files, walking folders, listing processes, starting programs.
const SCANNER_CALLS = [
	["opens a file", /\b(FileManager|FileHandle|fopen|fdopen|NSData\(contentsOf|Data\(contentsOf|String\(contentsOf|contentsOfFile|InputStream)\b|(?<![.\w])open\(/],
	["walks folders", /\b(contentsOfDirectory|enumerator|subpathsOfDirectory|opendir|readdir|fts_open|ftw|nftw|scandir|glob)\b/],
	["lists processes", /\b(sysctl|proc_listpids|proc_pidinfo|proc_pidpath|runningApplications|kinfo_proc|task_info|libproc)\b/],
	["starts a program", /(?<![.\w])(NSTask|posix_spawn|popen|execv\w*|system)\(|\bProcess\(\)/],
];
export function scannerCalls(text) {
	const code = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
	return SCANNER_CALLS.filter(([, re]) => re.test(code)).map(([what]) => what);
}

test("the scan of the app source tells a scanner from a front end", () => {
	assert.deepEqual(scannerCalls("let d = try Data(contentsOf: url)"), ["opens a file"]);
	assert.deepEqual(scannerCalls("FileManager.default.contentsOfDirectory(atPath: p)"), ["opens a file", "walks folders"]);
	assert.deepEqual(scannerCalls("sysctl(&mib, 4, &buf, &n, nil, 0)"), ["lists processes"]);
	assert.deepEqual(scannerCalls("let p = Process()"), ["starts a program"]);
	assert.deepEqual(scannerCalls("system(\"ls\")"), ["starts a program"]);
	assert.deepEqual(scannerCalls("Text(a).font(.system(size: 11))"), []);
	assert.deepEqual(scannerCalls("// FileManager is never used\nlet fd = socket(AF_UNIX, SOCK_STREAM, 0)"), []);
});

test("the app source opens no file, walks no folder, lists no process and starts no program", () => {
	for (const [file, text] of front) assert.deepEqual(scannerCalls(text), [], file);
});

test("the app's own Swift tests run on the stand-in of the contract, with no engine", () => {
	const dir = new URL("../mac/Tests/SwarmJanitorCoreTests/", import.meta.url);
	const dash = readFileSync(new URL("DashboardTests.swift", dir), "utf8");
	assert.ok(dash.includes("Dashboard.madeUpState"), "the dashboard tests read the made-up state");
	assert.ok(!/Dashboard\.get\(/.test(dash), "no dashboard test reads a real socket");
	for (const f of readdirSync(dir)) {
		const t = readFileSync(new URL(f, dir), "utf8");
		if (!t.includes("Dashboard")) continue;
		assert.ok(!/swarmjanitor\b.*engine|bin\/swarmjanitor|api\.sock|Process\(\)/.test(t), `${f} starts or reaches an engine`);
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

test("the window reads and starts only routes the API contract holds", () => {
	const api = JSON.parse(readFileSync(new URL("../docs/api/openapi.json", import.meta.url), "utf8"));
	const dash = read("Sources/SwarmJanitorCore/Dashboard.swift");
	for (const [path, method] of [["/v1/state", "get"], ["/v1/counts", "get"], ["/v1/plan", "get"], ["/v1/scorecard", "get"], ["/v1/run", "post"]]) {
		assert.ok(api.paths[path]?.[method], `${method} ${path} is in the contract`);
		assert.ok(dash.includes(`"${path}"`), `the window uses ${path}`);
	}
	assert.match(dash, /not measured/);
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
