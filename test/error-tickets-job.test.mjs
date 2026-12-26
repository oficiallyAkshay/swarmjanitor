// The error-ticket job on the maintainer's Mac: setup installs it, the engine keeps it loaded and names a failed or
// missing pass as an error class. launchctl is a fake against a made-up home folder; nothing reaches the Mac.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { LINEAR_URL, marker, pass } from "../ops/error-tickets.mjs";
import { ERROR_TICKETS_LABEL, STALE_MS, createErrorTicketsWatch, errorTicketsConfig, logFileOf } from "../src/error-tickets-job.mjs";
import { isClass } from "../src/metrics.mjs";
import { setup } from "../src/setup.mjs";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const SCRIPT = join(ROOT, "bin", "swarmjanitor.mjs");
const NODE = "/opt/made-up/bin/node";
const CONFIG = { parent: "P-1", posthogKeyRef: "op://made-up-vault/made-up-item/read key", linearKeyFile: "/opt/made-up/linear.token", env: "MADE_UP_FLAG=1" };

/** No real build: setup here runs on the real repo, which holds rust/, and CI has cargo. */
const noCargo = () => {
	throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
};
const notRust = (problems) => problems.filter((p) => !p.startsWith("rust engine not built"));

function home(settings) {
	const h = mkdtempSync(join(tmpdir(), "home-"));
	const dir = join(h, ".swarmjanitor");
	mkdirSync(dir, { recursive: true });
	if (settings) writeFileSync(join(dir, "settings.json"), JSON.stringify(settings));
	return { h, dir, plist: join(h, "Library", "LaunchAgents", `${ERROR_TICKETS_LABEL}.plist`) };
}

function fakeLaunchctl(loaded = new Set()) {
	const calls = [];
	const launchctl = (args) => {
		calls.push(args.join(" "));
		const [verb, target] = args;
		const label = verb === "bootstrap" ? basename(args[2], ".plist") : target.split("/").pop();
		if (verb === "print" || verb === "bootout") {
			if (!loaded.has(label)) throw new Error("not loaded");
			if (verb === "bootout") loaded.delete(label);
		} else if (verb === "bootstrap") loaded.add(label);
	};
	return { launchctl, loaded, calls, uid: 501 };
}

test("setup loads the hourly error-ticket job on a Mac whose settings hold errorTickets; a second run changes nothing", async () => {
	const { h, plist } = home({ autoUpdate: true, errorTickets: CONFIG });
	const lc = fakeLaunchctl();
	const first = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	assert.deepEqual(notRust(first.problems), []);
	assert.ok(first.changes.includes(`loaded the job ${ERROR_TICKETS_LABEL}`), first.changes.join("\n"));
	assert.ok(lc.loaded.has(ERROR_TICKETS_LABEL));
	const text = readFileSync(plist, "utf8");
	assert.match(text, /<key>StartInterval<\/key><integer>3600<\/integer>/);
	assert.match(text, /<key>RunAtLoad<\/key><true\/>/);
	assert.ok(text.includes(join(ROOT, "ops", "error-tickets.mjs")), "runs the installed copy's loop");
	assert.ok(text.includes(CONFIG.posthogKeyRef) && text.includes(CONFIG.linearKeyFile), "both keys are read at run time");
	assert.ok(text.includes(join(h, ".swarmjanitor", "error-tickets.log")));
	const second = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	assert.deepEqual(second.changes, []);
	assert.deepEqual(notRust(second.problems), []);
});

test("setup on a Mac without errorTickets installs no error-ticket job", async () => {
	const { h, plist } = home({ autoUpdate: true });
	const lc = fakeLaunchctl();
	const r = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	assert.ok(!r.changes.some((c) => c.includes(ERROR_TICKETS_LABEL)));
	assert.ok(!lc.loaded.has(ERROR_TICKETS_LABEL));
	assert.throws(() => readFileSync(plist));
});

test("a broken errorTickets setting is a setup problem, never a half-written job", async () => {
	const { h, dir, plist } = home({ errorTickets: { parent: "P-1", posthogKeyRef: "x", linearKeyFile: "relative/path" } });
	assert.ok(errorTicketsConfig(dir).error);
	const r = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...fakeLaunchctl() });
	assert.ok(r.problems.some((p) => p.startsWith("errorTickets:")), r.problems.join("\n"));
	assert.throws(() => readFileSync(plist));
});

function watched(settings = { errorTickets: CONFIG }) {
	const w = home(settings);
	const lines = [];
	let t = Date.parse("2026-01-10T12:00:00Z");
	const lc = fakeLaunchctl();
	const watch = createErrorTicketsWatch({ dir: w.dir, root: ROOT, log: (o) => lines.push(o), nodePath: NODE, now: () => t, ...lc });
	return { ...w, lines, lc, watch, later: (ms) => (t += ms), at: () => t, classes: () => lines.map((l) => l.class).filter(Boolean) };
}
const passLine = (at, extra = {}) => `${JSON.stringify({ at: new Date(at).toISOString(), classes: 1, ticketed: 1, filed: [], failed: 0, unticketedOverHour: 0, ...extra })}\n`;

test("the engine's watch installs the job, and loads it again when it is found not loaded: error-tickets:NotLoaded", async () => {
	const w = watched();
	await w.watch.check();
	assert.deepEqual(w.lines, [{ errorTickets: "installed", label: ERROR_TICKETS_LABEL }]);
	assert.ok(w.lc.loaded.has(ERROR_TICKETS_LABEL));
	w.lc.loaded.delete(ERROR_TICKETS_LABEL);
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:NotLoaded"]);
	assert.ok(w.lc.loaded.has(ERROR_TICKETS_LABEL), "loaded again");
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:NotLoaded"], "a loaded job names nothing");
});

test("the watch does nothing on a Mac whose settings hold no errorTickets", async () => {
	const w = watched({ autoUpdate: true });
	await w.watch.check();
	assert.deepEqual(w.lines, []);
	assert.deepEqual(w.lc.calls, []);
});

test("a failed pass is named once as error-tickets:PassFailed; a good pass after it names nothing", async () => {
	const w = watched();
	writeFileSync(logFileOf(w.dir), `${passLine(w.at() - 60_000)}some shell noise\n${JSON.stringify({ at: new Date(w.at() - 1000).toISOString(), error: "Linear call failed: 401" })}\n`);
	await w.watch.check();
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:PassFailed"]);
	w.later(60 * 60_000);
	writeFileSync(logFileOf(w.dir), passLine(w.at(), { failed: 1 }), { flag: "a" });
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:PassFailed", "error-tickets:PassFailed"], "a pass that could not file a ticket fails too");
	w.later(60 * 60_000);
	writeFileSync(logFileOf(w.dir), passLine(w.at()), { flag: "a" });
	await w.watch.check();
	assert.equal(w.classes().length, 2);
});

test("no pass for over 2 hours: the job is started at once, and still none an hour later is error-tickets:Stale", async () => {
	const w = watched();
	await w.watch.check();
	w.later(STALE_MS + 1);
	await w.watch.check();
	assert.deepEqual(w.classes(), []);
	assert.ok(w.lc.calls.includes(`kickstart gui/501/${ERROR_TICKETS_LABEL}`));
	w.later(60 * 60_000);
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:Stale"]);
	writeFileSync(logFileOf(w.dir), passLine(w.at()));
	w.later(60_000);
	await w.watch.check();
	assert.deepEqual(w.classes(), ["error-tickets:Stale"], "a fresh pass ends it");
});

test("every class the watch logs is a class PostHog gets and the loop can file", () => {
	for (const c of ["error-tickets:NotLoaded", "error-tickets:PassFailed", "error-tickets:Stale", "error-tickets:EACCES"]) assert.ok(isClass(c), c);
});

test("live shape: a new class in PostHog gets its ticket in the next pass, and a ticketed class is not filed again", async () => {
	const live = JSON.parse(readFileSync(new URL("./_lib/posthog-classes.live.json", import.meta.url), "utf8"));
	const titles = [`Fix the Swarm Janitor error ${marker("probe:ESJPROOF")}`];
	const created = [];
	const fetchImpl = async (url, init) => {
		const body = JSON.parse(init.body);
		const json = (data) => ({ ok: true, status: 200, json: async () => data });
		if (url !== LINEAR_URL) return json({ columns: live.columns, results: live.results });
		if (body.query.includes("issueCreate")) {
			created.push(body.variables.i.title);
			titles.push(body.variables.i.title);
			return json({ data: { issueCreate: { success: true, issue: { identifier: `T-${created.length}` } } } });
		}
		if (body.query.includes("issue(id")) return json({ data: { issue: { id: "p", team: { id: "t", states: { nodes: [{ id: "s", position: 0 }] } }, labels: { nodes: [] } } } });
		return json({ data: { issues: { nodes: titles.map((title) => ({ title })), pageInfo: { hasNextPage: false } } } });
	};
	const now = () => Date.parse("2026-12-22T05:30:00Z");
	const r = await pass({ posthogKey: "ph-test", linearKey: "ln-test", parent: "P-1", fetchImpl, now });
	assert.deepEqual(created, [`Fix the Swarm Janitor error ${marker("relief:EACCES")}`, `Fix the Swarm Janitor error ${marker("relief:Error")}`]);
	assert.equal(r.unticketedOverHour, 0);
	const again = await pass({ posthogKey: "ph-test", linearKey: "ln-test", parent: "P-1", fetchImpl, now });
	assert.deepEqual(again.filed, []);
});

test("a failed pass names its cause in the line it logs, cut short and on one line", async () => {
	const w = watched();
	writeFileSync(logFileOf(w.dir), `${JSON.stringify({ at: new Date(w.at() - 1000).toISOString(), error: `Linear call failed: 401\n${"x".repeat(500)}` })}\n`);
	await w.watch.check();
	const line = w.lines.find((l) => l.class === "error-tickets:PassFailed");
	assert.ok(line.error.includes("Linear call failed: 401 xxx"), line.error);
	assert.ok(!line.error.includes("\n") && line.error.length < 300);
});
