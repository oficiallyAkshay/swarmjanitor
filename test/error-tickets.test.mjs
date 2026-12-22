import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { LINEAR_URL, marker, pass, plist } from "../ops/error-tickets.mjs";
import { PLACES, errorClass } from "../src/metrics.mjs";

const NOW = Date.parse("2026-01-10T12:00:00Z");
const ago = (min) => new Date(NOW - min * 60_000).toISOString();

/** A fake PostHog and Linear: `rows` is what the HogQL query returns, `titles` the tickets that exist. */
function fakes({ rows, titles = [], failCreate = false }) {
	const created = [];
	const calls = [];
	const fetchImpl = async (url, init) => {
		const body = JSON.parse(init.body);
		calls.push({ url, auth: init.headers.authorization, body });
		const json = (data, status = 200) => ({ ok: status < 400, status, json: async () => data });
		if (url !== LINEAR_URL) return json({ columns: ["c", "first"], results: rows });
		const q = body.query;
		if (q.includes("issueCreate")) {
			if (failCreate) return json({ errors: [{ message: "no" }] });
			created.push(body.variables.i);
			titles.push(body.variables.i.title);
			return json({ data: { issueCreate: { success: true, issue: { identifier: `T-${created.length}` } } } });
		}
		if (q.includes("issue(id")) {
			return json({
				data: {
					issue: {
						id: "parent-id",
						team: { id: "team-id", states: { nodes: [{ id: "later", position: 2 }, { id: "todo", position: 1 }] } },
						labels: { nodes: [{ id: "repo-label" }, { id: "stream-label" }] },
					},
				},
			});
		}
		return json({ data: { issues: { nodes: titles.map((title) => ({ title })), pageInfo: { hasNextPage: false, endCursor: null } } } });
	};
	return { fetchImpl, created, calls, titles };
}

const run = (f, extra = {}) => pass({ posthogKey: "ph-test", linearKey: "ln-test", parent: "P-1", fetchImpl: f.fetchImpl, now: () => NOW, ...extra });

test("each new class opens one ticket under the parent, with its team, labels and first not-started state", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)], ["slow-loop:TypeError", ago(5)]] });
	const r = await run(f);
	assert.deepEqual(r, { classes: 2, ticketed: 0, filed: ["T-1", "T-2"], failed: 0, unticketedOverHour: 0 });
	assert.deepEqual(
		f.created.map((i) => i.title),
		[`Fix the Swarm Janitor error ${marker("probe:ENOENT")}`, `Fix the Swarm Janitor error ${marker("slow-loop:TypeError")}`],
	);
	for (const i of f.created) {
		assert.equal(i.parentId, "parent-id");
		assert.equal(i.teamId, "team-id");
		assert.equal(i.stateId, "todo");
		assert.deepEqual(i.labelIds, ["repo-label", "stream-label"]);
	}
});

test("a class already ticketed, in any state, is not filed again; a second pass files nothing", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)], ["verdict:Error", ago(90)]], titles: [`Fix the Swarm Janitor error ${marker("probe:ENOENT")}`] });
	const first = await run(f);
	assert.deepEqual(first.filed, ["T-1"]);
	assert.equal(first.ticketed, 1);
	const second = await run(f);
	assert.deepEqual(second, { classes: 2, ticketed: 2, filed: [], failed: 0, unticketedOverHour: 0 });
	assert.equal(f.created.length, 1);
});

test("only the <place>:<kind> shape is filed: a path, a message or another product's value never reaches a ticket", async () => {
	const rows = [["/Users/alice/code/secret", ago(200)], ["probe", ago(200)], [null, ago(200)], ["web:ENOENT", ago(200)], ["probe:EN OENT", ago(200)]];
	const f = fakes({ rows });
	const r = await run(f);
	assert.deepEqual(r, { classes: 0, ticketed: 0, filed: [], failed: 0, unticketedOverHour: 0 });
	assert.equal(f.created.length, 0);
});

test("every class errorClass can make is filed", async () => {
	const rows = [];
	for (const place of [...PLACES, "nowhere"]) for (const e of [{ code: "ENOENT" }, { code: "ERR_INVALID_ARG_TYPE" }, new TypeError("x"), {}]) rows.push([errorClass(place, e), ago(10)]);
	const unique = [...new Map(rows.map((r) => [r[0], r])).values()];
	const r = await run(fakes({ rows: unique }));
	assert.equal(r.filed.length, unique.length);
});

test("the proof's count: a class over an hour old with no ticket after the pass", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(61)], ["probe:EPERM", ago(30)]], failCreate: true });
	const r = await run(f);
	assert.equal(r.failed, 2);
	assert.equal(r.unticketedOverHour, 1);
	const dry = await run(fakes({ rows: [["probe:ENOENT", ago(61)]] }), { dryRun: true });
	assert.deepEqual(dry, { classes: 1, ticketed: 0, filed: [], failed: 0, unticketedOverHour: 1 });
});

test("each key goes only to its own host, and the ticket text holds neither", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)]] });
	await run(f);
	for (const c of f.calls) assert.equal(c.auth, c.url === LINEAR_URL ? "ln-test" : "Bearer ph-test");
	assert.doesNotMatch(JSON.stringify(f.created), /ph-test|ln-test/);
});

test("the launchd agent runs a pass at load and every hour, and holds no key", () => {
	const p = plist({ checkout: "/opt/sj", node: "/usr/bin/node", parent: "P-1", posthogKeyRef: "op://Vault/Item/read key", linearKeyFile: "/opt/keys/linear", logFile: "/tmp/sj.log" });
	assert.match(p, /<key>StartInterval<\/key><integer>3600<\/integer>/);
	assert.match(p, /<key>RunAtLoad<\/key><true\/>/);
	assert.match(p, /run --parent 'P-1' --posthog-key-ref 'op:\/\/Vault\/Item\/read key' --linear-key-file '\/opt\/keys\/linear'/);
	assert.doesNotMatch(p, /lin_api_|phx_|ph-test|ln-test/);
});

test("the PostHog query asks for fresh results: a cached answer can be an hour old and miss a new class", async () => {
	const f = fakes({ rows: [] });
	await run(f);
	const [q] = f.calls.filter((c) => c.url !== LINEAR_URL);
	assert.equal(q.body.refresh, "force_blocking");
});

test("install --env gives the agent one variable its login shell needs to reach the key store; it is left out when not given", () => {
	const base = { checkout: "/opt/sj", node: "/usr/bin/node", parent: "P-1", posthogKeyRef: "op://V/I/k", linearKeyFile: "/opt/keys/linear", logFile: "/tmp/sj.log" };
	const p = plist({ ...base, env: "KEYS_UNLOCK=1" });
	assert.match(p, /<key>EnvironmentVariables<\/key><dict><key>KEYS_UNLOCK<\/key><string>1<\/string><\/dict>/);
	assert.doesNotMatch(plist(base), /EnvironmentVariables/);
	assert.throws(() => plist({ ...base, env: "no equals" }), /NAME=value/);
});
