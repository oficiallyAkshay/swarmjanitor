// The caches rules that find a folder by its shape: chrome-copies, claude-vm-images and dev-caches. Each test runs the
// rule's `find` and the judge on real folders under the test's own temp root; the look (open files, processes, working
// folders) is made up to say what a Mac in that state would answer.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { platform } from "../src/platform/index.mjs";
import { RULES_DIR, createRegistry, rulesFile } from "../src/rules.mjs";
import chromeCopies from "../src/rules/chrome-copies.mjs";
import claudeVmImages, { vmBundleRoots } from "../src/rules/claude-vm-images.mjs";
import devCaches from "../src/rules/dev-caches.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";

await useRegistry();

const HOUR = 3_600_000;
const base = () => realpathSync(mkdtempSync(join(tmpdir(), "rules-caches-")));
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const OLD_CHROME = { started: Date.now() - 10 * 24 * HOUR, command: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" };

// ── chrome-copies ───────────────────────────────────────────────────────────

/** The old fixture: a Chrome copy root with an old, a young, an open and a not-a-clone folder, a link out and a stray root. */
function chromeFixture() {
	const root = base();
	const x = join(root, "X");
	const chromeRoot = join(x, "com.google.Chrome.code_sign_clone");
	mkdirSync(chromeRoot, { recursive: true });
	const copy = (name) => {
		const p = join(chromeRoot, name);
		mkdirSync(join(p, "Google Chrome.app.bundle"), { recursive: true });
		writeFileSync(join(p, "Google Chrome.app.bundle", "binary"), "x".repeat(4096));
		return p;
	};
	const outside = join(root, "outside-keep");
	mkdirSync(outside);
	writeFileSync(join(outside, "precious"), "keep");
	const fx = {
		chromeRoot,
		old: copy("code_sign_clone.OLD111"),
		young: copy("code_sign_clone.YOUNG1"),
		open: copy("code_sign_clone.OPEN11"),
		other: copy("not_a_clone.ZZZ"),
		link: join(chromeRoot, "code_sign_clone.LINK11"),
		outside,
		strayRoot: join(x, "org.chromium.Chromium.code_sign_clone"),
	};
	const hourAgo = new Date(Date.now() - HOUR);
	utimesSync(fx.young, hourAgo, hourAgo);
	symlinkSync(outside, fx.link);
	// A second root whose real path is not the Chrome-copy shape.
	const strayTarget = join(root, "elsewhere");
	mkdirSync(join(strayTarget, "code_sign_clone.STRAY1"), { recursive: true });
	symlinkSync(strayTarget, fx.strayRoot);
	fx.stray = join(strayTarget, "code_sign_clone.STRAY1");
	fx.ctx = { chromeRoots: [chromeRoot, fx.strayRoot], chromeRootRe: new RegExp(`^${escapeRe(x)}[\\\\/](com\\.google\\.Chrome|org\\.chromium\\.Chromium)\\.code_sign_clone$`) };
	fx.look = (over = {}) => quietLook({ openPaths: [join(fx.open, "Google Chrome.app.bundle", "binary"), "/usr/lib/dyld"], ...over });
	return fx;
}

test("Chrome: a copy with nothing open inside and no older Chrome running is removed, however young", async () => {
	const fx = chromeFixture();
	const v = await sweep(chromeCopies, fx.ctx, fx.look());
	assert.equal(v.get(fx.old).act, "remove");
	assert.equal(v.get(fx.young).act, "remove");
	assert.equal([...v.values()].filter((x) => x.keep === undefined).length, 2);
	assert.ok(v.get(fx.old).remove, "a remove verdict says why");
});

test("Chrome: keeps open, other, stray, link", async () => {
	const fx = chromeFixture();
	const v = await sweep(chromeCopies, fx.ctx, fx.look());
	assert.equal(v.get(fx.open).keep, "a process has a file open inside");
	// A folder that is not a clone copy and a copy under a root of the wrong shape are never found.
	for (const p of [fx.other, fx.stray]) assert.equal(v.has(p), false, `${p} was found`);
	assert.equal(v.get(fx.link).keep, "not a plain directory");
	assert.equal(readFileSync(join(fx.outside, "precious"), "utf8"), "keep", "the link's target is untouched");
});

test("Chrome: the root itself is never a candidate", async () => {
	const fx = chromeFixture();
	const v = await sweep(chromeCopies, fx.ctx, fx.look());
	assert.equal(v.has(fx.chromeRoot), false);
	assert.ok([...v.keys()].every((p) => p.startsWith(`${fx.chromeRoot}/`)));
});

test("Chrome: a process that only names Chromium in its arguments does not keep a copy", async () => {
	const fx = chromeFixture();
	const helper = { started: Date.now() - 4 * 24 * HOUR, command: "/Applications/Some App.app/Contents/Frameworks/Some Helper.app/Contents/MacOS/Some Helper --type=renderer --product=Chromium --flag=/x/Google Chrome" };
	const v = await sweep(chromeCopies, fx.ctx, fx.look({ procs: [helper] }));
	assert.equal(v.get(fx.old).act, "remove", "old copy kept for a non-Chrome process");
});

test("Chrome: a Chrome or Chromium executable started before a copy keeps it", async () => {
	for (const exe of ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium --user-data-dir=/tmp/p"]) {
		const fx = chromeFixture();
		const v = await sweep(chromeCopies, fx.ctx, fx.look({ procs: [{ started: Date.now() - 4 * 24 * HOUR, command: exe }] }));
		assert.equal(v.get(fx.old).keep, "a Chrome started before it is running", `old copy removed while ${exe} runs`);
	}
});

test("Chrome: the real pattern accepts a macOS temp root and refuses others", () => {
	const re = platform.CHROME_ROOT_RE;
	assert.ok(re.test("/private/var/folders/rf/2sz7hr2d381c_qf09hpd4rrw0000gn/X/com.google.Chrome.code_sign_clone"), "real root refused");
	assert.ok(re.test("/private/var/folders/rf/abc/X/org.chromium.Chromium.code_sign_clone"), "chromium root refused");
	for (const bad of ["/var/folders/rf/abc/X/com.google.Chrome.code_sign_clone", "/private/var/folders/rf/abc/T/com.google.Chrome.code_sign_clone", "/private/var/folders/rf/abc/X/com.google.Chrome.code_sign_clone/code_sign_clone.A", "/home/x/X/com.google.Chrome.code_sign_clone"]) {
		assert.equal(re.test(bad), false, `accepted ${bad}`);
	}
});

test("Chrome: with no test pattern given, a planted root outside the macOS shape finds nothing", async () => {
	const fx = chromeFixture();
	assert.deepEqual(await chromeCopies.find({ chromeRoots: [fx.chromeRoot] }), []);
});

test("Chrome: a root another user owns finds nothing", async () => {
	const fx = chromeFixture();
	assert.deepEqual(await chromeCopies.find({ ...fx.ctx, uid: platform.userId() + 1 }), []);
});

test("Chrome: the roots come from the user temp folder's parent", () => {
	const roots = platform.chromeCopyRoots({ execFileSyncImpl: () => "/private/var/folders/ab/xyz/T/\n" });
	const x = join("/private/var/folders/ab/xyz", "X");
	assert.equal(roots.join("|"), `${join(x, "com.google.Chrome.code_sign_clone")}|${join(x, "org.chromium.Chromium.code_sign_clone")}`);
	assert.equal(
		platform.chromeCopyRoots({
			execFileSyncImpl: () => {
				throw new Error("no getconf");
			},
		}).length,
		0,
		"getconf failure must give no roots",
	);
});

test("chrome-keep-reasons: a copy with a file open inside stays, its twin goes", async () => {
	const fx = chromeFixture();
	const v = await sweep(chromeCopies, fx.ctx, fx.look());
	assert.match(v.get(fx.open).keep, /file open/);
	assert.equal(v.get(fx.old).act, "remove");
});

test("chrome-keep-reasons: a running Chrome that started before the copy was made keeps it, an old process that is not Chrome does not", async () => {
	const fx = chromeFixture();
	const v = await sweep(chromeCopies, fx.ctx, fx.look({ procs: [OLD_CHROME] }));
	assert.match(v.get(fx.old).keep, /Chrome started before/);
	const fx2 = chromeFixture();
	const v2 = await sweep(chromeCopies, fx2.ctx, fx2.look({ procs: [{ started: Date.now() - 10 * 24 * HOUR, command: "/usr/bin/vim" }] }));
	assert.equal(v2.get(fx2.old).act, "remove", "an old process that is not Chrome kept the copy");
});

test("chrome-keep-reasons: a process list that cannot be read keeps every copy, and so does a failed open-file list", async () => {
	const fx = chromeFixture();
	const noProcs = await sweep(chromeCopies, fx.ctx, fx.look({ procs: null }));
	assert.ok([...noProcs.values()].every((x) => x.keep !== undefined));
	assert.equal(noProcs.get(fx.old).keep, platform.PROCESSES_FAILED);
	const noOpen = await sweep(chromeCopies, fx.ctx, fx.look({ openPaths: null }));
	assert.ok([...noOpen.values()].every((x) => x.keep !== undefined));
	assert.equal(noOpen.get(fx.old).keep, platform.OPEN_FILES_FAILED);
	assert.ok(existsSync(fx.old));
});

test("Chrome: a copy gone since it was listed is kept, not removed", async () => {
	const fx = chromeFixture();
	const [candidate] = await chromeCopies.find(fx.ctx);
	rmSync(candidate.path, { recursive: true });
	const v = await judge("chrome-copies", { ...candidate, look: fx.look(), now: Date.now() });
	assert.notEqual(v.keep, undefined);
});

// ── claude-vm-images ────────────────────────────────────────────────────────

function vmFixture() {
	const support = base();
	const bundle = (app) => {
		const b = join(support, app, "vm_bundles", "claudevm.bundle");
		mkdirSync(b, { recursive: true });
		writeFileSync(join(b, "rootfs.img"), "x".repeat(8192));
		return b;
	};
	const fx = { support, unused: bundle("Claude"), open: bundle("Claude-3p"), other: bundle("NotClaude") };
	mkdirSync(join(support, "Claude", "vm_bundles", "warm"));
	fx.ctx = { vmRoots: vmBundleRoots(support) };
	return fx;
}

test("claude-vm-images: an image no process uses goes; an open one, a non-Claude folder and the rest of vm_bundles stay", async () => {
	const fx = vmFixture();
	assert.deepEqual(vmBundleRoots(fx.support).sort(), [join(fx.support, "Claude", "vm_bundles"), join(fx.support, "Claude-3p", "vm_bundles")].sort());
	assert.deepEqual(vmBundleRoots(join(fx.support, "missing")), [], "an Application Support folder that cannot be read gives no roots");
	const v = await sweep(claudeVmImages, fx.ctx, quietLook({ openPaths: [join(fx.open, "rootfs.img")] }));
	assert.deepEqual(reasons(v), { [fx.unused]: "remove", [fx.open]: "a process has a file open inside" });
	assert.equal(v.get(fx.unused).act, "remove");
	assert.equal(existsSync(join(fx.support, "Claude", "vm_bundles", "warm")), true, "the rest of vm_bundles is not a candidate");
	assert.equal(v.has(fx.other), false, "a folder of another app is not a candidate");
});

test("claude-vm-images: no answer for the open files or processes keeps every image", async () => {
	const fx = vmFixture();
	const blind = await sweep(claudeVmImages, fx.ctx, quietLook({ openPaths: null }));
	assert.ok([...blind.values()].every((x) => x.keep !== undefined));
	const noProcs = await sweep(claudeVmImages, fx.ctx, quietLook({ procs: null }));
	assert.ok([...noProcs.values()].every((x) => x.keep !== undefined));
	assert.ok(existsSync(fx.unused));
});

test("claude-vm-images: a process inside, or naming the image, keeps it", async () => {
	const fx = vmFixture();
	const inside = await sweep(claudeVmImages, fx.ctx, quietLook({ cwds: [join(fx.unused, "x")] }));
	assert.equal(inside.get(fx.unused).keep, "a process is inside, or that could not be checked");
	const named = await sweep(claudeVmImages, fx.ctx, quietLook({ procs: [{ started: 0, command: `qemu -drive file=${fx.unused}/rootfs.img` }] }));
	assert.equal(named.get(fx.unused).keep, "a live process names it");
});

test("claude-vm-images: an image that is a link stays, and a root another user owns finds nothing", async () => {
	const fx = vmFixture();
	const target = join(base(), "moved");
	mkdirSync(target);
	rmSync(fx.unused, { recursive: true });
	symlinkSync(target, fx.unused);
	const v = await sweep(claudeVmImages, fx.ctx, quietLook());
	assert.equal(v.get(fx.unused).keep, "not a plain directory");
	assert.ok(existsSync(target));
	assert.deepEqual(await claudeVmImages.find({ ...fx.ctx, uid: platform.userId() + 1 }), []);
});

// ── dev-caches ──────────────────────────────────────────────────────────────

const dirs = platform.devCacheDirs;
const [npm, npx, preCommit, gh, goBuild, goMod, swiftpm, derived, chromeCache, hfCache] = dirs;
const GO = "/fake/go";

/** Fill every cache again, under the test's HOME only. */
function fill() {
	for (const d of dirs) {
		assert.ok(d.startsWith(process.env.HOME), `${d} is outside the test home`);
		rmSync(d, { recursive: true, force: true });
		mkdirSync(join(d, "sub"), { recursive: true });
		writeFileSync(join(d, "sub", "f"), "x".repeat(1_500_000));
		// Idle: nothing in it changed for a day, so only the other checks decide.
		const old = new Date(Date.now() - 86_400_000);
		for (const p of [join(d, "sub", "f"), join(d, "sub"), d]) utimesSync(p, old, old);
	}
}

const devCtx = { goBin: GO };

test("dev-caches: the macOS list is the ten caches", () => {
	const at = (p) => join(process.env.HOME, p);
	const want = [".npm/_cacache", ".npm/_npx", ".cache/pre-commit", ".cache/gh", "Library/Caches/go-build", "go/pkg/mod", "Library/Caches/org.swift.swiftpm", "Library/Developer/Xcode/DerivedData", "Library/Caches/Google/Chrome", ".cache/huggingface"];
	assert.deepEqual(dirs, want.map(at));
	assert.equal(platform.goModCacheDir({ GOMODCACHE: "/m" }), "/m");
	assert.equal(platform.goModCacheDir({ GOPATH: "/g:/h" }), join("/g", "pkg", "mod"));
	assert.equal(platform.findGo({ existsSyncImpl: (p) => p === "/usr/local/go/bin/go" }), "/usr/local/go/bin/go");
	assert.equal(platform.findGo({ existsSyncImpl: () => false }), null);
});

test("dev-caches: under the low mark unused caches go, and nothing beside them", async () => {
	fill();
	const beside = join(process.env.HOME, "Library/Developer/Xcode/Archives");
	mkdirSync(beside, { recursive: true });
	const v = await sweep(devCaches, devCtx, quietLook());
	assert.deepEqual([...v.keys()], dirs);
	assert.ok([...v.values()].every((x) => x.act === "remove" && x.rebuildable === true));
	assert.equal(v.has(beside), false);
	assert.ok(existsSync(beside) && existsSync(join(process.env.HOME, ".npm")));
	// Only the Go module cache is marked, since only `go clean -modcache` may clear it, and it names the go to run.
	const found = await devCaches.find(devCtx);
	assert.deepEqual(
		found.map((c) => c.path),
		dirs,
	);
	assert.deepEqual(found.filter((c) => c.goModCache), [{ path: goMod, goModCache: true, goBin: GO }]);
});

test("dev-caches: a cache under 1 MB is kept", async () => {
	fill();
	writeFileSync(join(npm, "sub", "f"), "x".repeat(4096));
	const v = await sweep(devCaches, devCtx, quietLook());
	assert.equal(v.get(npm).keep, "it is under 1 MB, too small to free anything");
	assert.equal(v.get(npx).act, "remove");
});

test("dev-caches: space not low keeps every cache", async () => {
	fill();
	const v = await sweep(devCaches, devCtx, quietLook({ lowSpace: false }));
	assert.deepEqual(reasons(v), Object.fromEntries(dirs.map((d) => [d, "space is not low"])));
});

test("dev-caches: the rule's switch off keeps every cache", async () => {
	fill();
	const settings = join(base(), "settings");
	mkdirSync(settings);
	writeFileSync(rulesFile(settings), JSON.stringify({ "dev-caches": { on: false } }));
	await useRegistry({ settings: rulesFile(settings) });
	try {
		const v = await sweep(devCaches, devCtx, quietLook());
		assert.deepEqual(reasons(v), Object.fromEntries(dirs.map((d) => [d, "its rule is off"])));
	} finally {
		await useRegistry();
	}
});

test("dev-caches: a process inside, with a file open inside or naming it keeps that cache", async () => {
	fill();
	const look = quietLook({ cwds: [join(npm, "sub")], openPaths: [join(goBuild, "sub", "f")], procs: [{ started: 0, command: `swift build --cache-path ${swiftpm}` }] });
	const v = await sweep(devCaches, devCtx, look);
	assert.deepEqual(
		[...v].filter(([, x]) => x.keep !== undefined).map(([p]) => p),
		[npm, goBuild, swiftpm],
	);
	assert.equal(v.get(npm).keep, "a process is inside, or that could not be checked");
	assert.equal(v.get(goBuild).keep, "a process has a file open inside");
	assert.equal(v.get(swiftpm).keep, "a live process names it");
	assert.equal(v.get(derived).act, "remove");
});

test("dev-caches: npx, pre-commit, gh, the Go module cache, the Chrome cache and the Hugging Face cache each stay while a process has a file open in it", async () => {
	for (const dir of [npx, preCommit, gh, goMod, chromeCache, hfCache]) {
		fill();
		const v = await sweep(devCaches, devCtx, quietLook({ openPaths: [join(dir, "sub", "f")] }));
		assert.ok(existsSync(join(dir, "sub", "f")), dir);
		assert.deepEqual(
			[...v].filter(([, x]) => x.keep !== undefined).map(([p, x]) => [p, x.keep]),
			[[dir, "a process has a file open inside"]],
		);
		assert.equal([...v.values()].filter((x) => x.keep === undefined).length, dirs.length - 1);
	}
});

test("dev-caches: with no go the Go module cache stays", async () => {
	fill();
	const v = await sweep(devCaches, { goBin: null }, quietLook());
	assert.deepEqual(
		[...v].filter(([, x]) => x.keep !== undefined).map(([p, x]) => [p, x.keep]),
		[[goMod, "go not found"]],
	);
});

test("dev-caches: a failed open-file list keeps every cache", async () => {
	fill();
	const v = await sweep(devCaches, devCtx, quietLook({ openPaths: null }));
	assert.ok([...v.values()].every((x) => x.keep !== undefined));
	assert.ok(dirs.every((d) => existsSync(d)));
});

test("dev-caches: a cache that is a link stays, and so does its target", async () => {
	fill();
	const target = join(process.env.HOME, "moved");
	mkdirSync(target, { recursive: true });
	writeFileSync(join(target, "f"), "x");
	rmSync(derived, { recursive: true });
	symlinkSync(target, derived);
	const v = await sweep(devCaches, devCtx, quietLook());
	assert.ok(existsSync(join(target, "f")));
	assert.equal(v.get(derived).keep, "not a plain directory");
});

test("dev-caches: a cache another user owns, or one that is missing, is not found", async () => {
	fill();
	assert.deepEqual(await devCaches.find({ ...devCtx, uid: platform.userId() + 1 }), []);
	rmSync(npm, { recursive: true });
	assert.equal((await devCaches.find(devCtx)).some((c) => c.path === npm), false);
});

test("caches rules load with none refused and the judge kinds they run", async () => {
	const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
	const view = await registry.load();
	for (const name of ["chrome-copies", "claude-vm-images", "dev-caches", "uv-cache-entries"]) assert.ok(view.rules.has(name), `${name} not loaded`);
	assert.deepEqual(view.refused.filter((r) => /chrome-copies|claude-vm-images|dev-caches|uv-cache-entries/.test(r.file)), []);
	assert.deepEqual([chromeCopies, claudeVmImages, devCaches].map((r) => r.judge), ["chrome", "vm", "devCache"]);
	useRules(null);
	await useRegistry();
});

test("dev-caches: a cache whose newest file changed within the last hour is kept, an idle one still goes", async () => {
	fill();
	const soon = new Date(Date.now() - 10 * 60_000);
	utimesSync(join(gh, "sub", "f"), soon, soon);
	const v = await sweep(devCaches, devCtx, quietLook());
	assert.equal(v.get(gh).keep, "a file in it changed within the last hour, or that could not be checked");
	assert.ok(existsSync(join(gh, "sub", "f")));
	assert.deepEqual([...v].filter(([, x]) => x.keep === undefined).map(([p]) => p), dirs.filter((d) => d !== gh));
	// Idle for more than an hour: it goes.
	const idle = new Date(Date.now() - 2 * 3_600_000);
	utimesSync(join(gh, "sub", "f"), idle, idle);
	utimesSync(join(gh, "sub"), idle, idle);
	utimesSync(gh, idle, idle);
	const again = await sweep(devCaches, devCtx, quietLook());
	assert.equal(again.get(gh).act, "remove");
});
