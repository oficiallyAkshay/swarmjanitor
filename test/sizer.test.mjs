// The sizing of what the walk left alone (src/sizer.mjs, src/status.mjs): every left-alone folder gets a size over
// passes, a folder inside another is counted once, and the sizing stops when hot or out of time.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { loadSizes, sizePass, sizesFile } from "../src/sizer.mjs";
import { statusRows } from "../src/status.mjs";

const kept = { keep: "in use", question: 3 };
const feed = (status, paths, verdict = kept) => paths.forEach((path) => status.seen({ path, rule: "r", id: "s" }, { ...verdict, agent: "a", session: "s" }));

test("status counts a left-alone folder's size once the sizer has it, and counts a nested one once", () => {
	const sizes = new Map([["/x/a", 1000], ["/x/a/inner", 400], ["/x/b", 50]]);
	const status = statusRows({ sizes });
	feed(status, ["/x/a", "/x/a/inner", "/x/b", "/x/c"]);
	feed(status, ["/x/n"], { keep: "never", question: 5 });
	assert.deepEqual(status.unsized(), ["/x/c", "/x/n"]);
	const [row] = status.rows();
	assert.equal(row.bytes.kept, 1050);
	assert.equal(row.sized.kept, 3);
	assert.equal(row.counts.kept, 4);
	assert.equal(row.sized.never, 0);
	status.rows(); // asking twice changes nothing
	assert.equal(status.rows()[0].bytes.kept, 1050);
});

test("a size the walk listed beats the kept one, and an ancestor listed later still hides its inner folder", () => {
	const status = statusRows({ sizes: new Map([["/x/a/in", 9]]) });
	feed(status, ["/x/a/in"]);
	status.seen({ path: "/x/a", rule: "r", id: "s" }, { ...kept, bytes: 700, agent: "a", session: "s" });
	assert.equal(status.rows()[0].bytes.kept, 700);
	assert.equal(status.rows()[0].sized.kept, 2);
});

test("sizePass sizes the unsized over passes until all have one, and keeps them across a restart", async () => {
	const dir = mkdtempSync(join(tmpdir(), "sizer-"));
	const all = ["/x/a", "/x/b", "/x/c"];
	const sizes = loadSizes(dir);
	let clock = 0;
	const measure = async (p) => { clock += 10; return p.charCodeAt(3) * 1000; };
	const opts = { dir, sizes, keep: () => true, now: () => clock, marks: { budgetMs: 15 }, measure };
	assert.equal(await sizePass({ ...opts, unsized: all }), 2);
	clock = 0;
	assert.equal(await sizePass({ ...opts, unsized: all.filter((p) => !sizes.has(p)) }), 1);
	assert.equal(loadSizes(dir).size, 3);
	assert.ok(readFileSync(sizesFile(dir), "utf8").includes("/x/c"));
});

test("sizePass does nothing while hot, ignores a failed read, and forgets a folder no longer wanted", async () => {
	const dir = mkdtempSync(join(tmpdir(), "sizer-"));
	const sizes = new Map([["/x/gone", 5]]);
	const calls = [];
	const measure = async (p) => { calls.push(p); return 0; };
	assert.equal(await sizePass({ dir, sizes, unsized: ["/x/a"], keep: (p) => p !== "/x/gone", hot: () => true, measure }), 0);
	assert.deepEqual(calls, []);
	assert.equal(sizes.size, 0);
	assert.equal(await sizePass({ dir, sizes, unsized: ["/x/a"], keep: () => true, measure }), 0);
	assert.deepEqual(calls, ["/x/a"]);
	assert.equal(sizes.size, 0);
});

test("sizePass sizes the many children of one parent with one listing, keyed as the status keys them", async () => {
	const dir = mkdtempSync(join(tmpdir(), "sizer-"));
	const sizes = new Map();
	const kids = Array.from({ length: 30 }, (_, i) => `/var/folders/zz/T/k${i}`);
	const calls = { one: [], parent: [] };
	const measure = async (p) => { calls.one.push(p); return 7; };
	const childSizes = async (parent) => { calls.parent.push(parent); return [{ path: parent, bytes: 1 }, ...kids.map((path) => ({ path, bytes: 4096 }))]; };
	const unsized = [...kids, "/x/lone"];
	assert.equal(await sizePass({ dir, sizes, unsized, keep: () => true, measure, childSizes }), 31);
	assert.deepEqual(calls.parent, ["/var/folders/zz/T"]);
	assert.deepEqual(calls.one, ["/x/lone"]);
	assert.equal(sizes.get("/var/folders/zz/T/k3"), 4096);
	assert.equal(sizes.has("/var/folders/zz/T"), false);
});

test("a bulk listing stops while hot and at the time budget", async () => {
	const dir = mkdtempSync(join(tmpdir(), "sizer-"));
	const kids = Array.from({ length: 30 }, (_, i) => `/t/k${i}`);
	let asked = 0;
	const childSizes = async () => { asked++; return []; };
	assert.equal(await sizePass({ dir, sizes: new Map(), unsized: kids, keep: () => true, hot: () => true, measure: async () => 0, childSizes }), 0);
	assert.equal(asked, 0);
	assert.equal(await sizePass({ dir, sizes: new Map(), unsized: kids, keep: () => true, now: (() => { let t = 0; return () => (t += 100); })(), marks: { budgetMs: 50 }, measure: async () => 0, childSizes }), 0);
	assert.equal(asked, 0);
});

test("childSizes lists loose files under the parent as well as folders, and keeps the lines of a cut listing", async () => {
	const { childSizes } = await import("../src/platform/darwin.mjs");
	let argv = [];
	const execImpl = async (bin, args) => { argv = args; return { stdout: "8\t/t/f1\n16\t/t/d1\n24\t/t\n" }; };
	const out = await childSizes("/t", { execImpl, lowPriority: true });
	assert.ok(argv.includes("-a"), "du must list files at depth 1 too, or loose files are never sized");
	assert.deepEqual(out.map((o) => o.path), ["/t/f1", "/t/d1", "/t"]);
	const cut = async () => { const e = new Error("cut"); e.stdout = "8\t/t/f1\n"; throw e; };
	assert.deepEqual((await childSizes("/t", { execImpl: cut })).map((o) => o.path), ["/t/f1"]);
});
