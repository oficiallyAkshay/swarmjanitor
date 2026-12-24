// The playwright-browsers rule: a browser build no installed playwright names, with nothing open in it, goes; a build
// one names, one with a file open, one of another family, and everything when no playwright can be read, stay.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import rule from "../src/rules/playwright-browsers.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";

await useRegistry();

const NO_REPOS = { repos: [] };

function scene({ browsers = [{ name: "chromium", revision: "1200" }], builds = ["chromium-1100", "chromium-1200"], unreadable = false } = {}) {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "rules-playwright-")));
	const pw = join(root, "ms-playwright");
	const core = join(root, "core");
	mkdirSync(core);
	if (browsers) writeFileSync(join(core, "browsers.json"), unreadable ? "{not json" : JSON.stringify({ browsers }));
	mkdirSync(join(pw, ".links"), { recursive: true });
	if (browsers) writeFileSync(join(pw, ".links", "x"), core);
	for (const n of builds) {
		mkdirSync(join(pw, n));
		writeFileSync(join(pw, n, "f"), "x".repeat(1024));
	}
	return { pw, ctx: { playwrightRoot: pw, ...NO_REPOS } };
}
const run = async (s, look = quietLook()) => reasons(await sweep(rule, s.ctx, look));

test("playwright-browsers: a build no playwright names goes; the one it names stays", async () => {
	const s = scene();
	const v = await run(s);
	assert.equal(v[join(s.pw, "chromium-1100")], "remove");
	assert.equal(v[join(s.pw, "chromium-1200")], "needed by an installed playwright");
});

test("playwright-browsers: a build with a file open in it stays", async () => {
	const s = scene();
	const v = await run(s, quietLook({ openPaths: [join(s.pw, "chromium-1100", "f")] }));
	assert.equal(v[join(s.pw, "chromium-1100")], "in use");
});

test("playwright-browsers: with no open-file list read, nothing goes", async () => {
	const s = scene();
	const v = await run(s, quietLook({ openPaths: undefined }));
	assert.notEqual(v[join(s.pw, "chromium-1100")], "remove");
});

test("playwright-browsers: no installed playwright found, or one that cannot be read, removes nothing", async () => {
	assert.deepEqual(await rule.find(scene({ browsers: null }).ctx), []);
	assert.deepEqual(await rule.find(scene({ unreadable: true }).ctx), []);
	assert.deepEqual(await rule.find({ playwrightRoot: join(tmpdir(), "no-such-playwright-root"), ...NO_REPOS }), []);
});

test("playwright-browsers: a folder of another family or with another shape of name is never found", async () => {
	const s = scene({ builds: ["chromium-1100", "ffmpeg-1011", "notes", "chromium-x"] });
	const found = (await rule.find(s.ctx)).map((c) => c.name);
	assert.deepEqual(found, ["chromium-1100"]);
});

test("playwright-browsers: a build that is a link is never found", async () => {
	const s = scene({ builds: ["chromium-1100"] });
	const real = join(s.pw, "..", "elsewhere");
	mkdirSync(real);
	symlinkSync(real, join(s.pw, "chromium-1050"));
	const v = await run(s);
	assert.equal(v[join(s.pw, "chromium-1050")] ?? "not found", "not found");
});
