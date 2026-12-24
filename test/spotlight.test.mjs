// The Spotlight folder finder (src/spotlight.mjs): the code folders the Spotlight helper keeps out of the index.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";
import { appProgram, codeFolders, excludeList, findApp, HELPER_FLAG, HELPER_OFF, SPOTLIGHT_REST_MS, spotlightCheck } from "../src/spotlight.mjs";

const scratch = () => realpathSync(mkdtempSync(join(tmpdir(), "swarmjanitor-spot-")));
const dirs = (home, ...paths) => paths.map((p) => (mkdirSync(join(home, p), { recursive: true }), join(home, p)));

/** A home with code folders of each kind, and look-alikes that must not be listed. */
function fixture() {
	const home = scratch();
	dirs(home, "code/app/.git", "code/app/.claude/worktrees", "code/notes", "work/deep/lib/.git", "work/deep/lib/.claude/worktrees", ".claude/worktrees", ".npm", ".cache");
	// A worktree root: every folder in it is a checkout (a linked worktree's .git is a file).
	dirs(home, "wt/app/one", "wt/app/two/.git", "Desktop/repo/.git", "Desktop/photos", "dotfiles/.git");
	writeFileSync(join(home, "wt/app/one/.git"), "gitdir: /elsewhere\n");
	dirs(home, "code/no-git/.claude/worktrees", "code/node_modules/pkg/.git", "code/node_modules/pkg/.claude/worktrees", "wt.noindex/r/.git", "wt.noindex/r/.claude/worktrees");
	const want = [".cache", ".claude", ".npm", "code/app", "Desktop/repo", "dotfiles", "work/deep", "wt/app"].map((p) => join(home, p));
	return { home, want: want.sort() };
}

test("by default: each folder of only git checkouts, else each checkout, then ~/.claude, ~/.npm and ~/.cache, all under the home folder", async () => {
	const { home, want } = fixture();
	// A folder macOS will not list (privacy protection, permissions) is passed over.
	chmodSync(dirs(home, "locked")[0], 0);
	const list = await excludeList({ homeDir: home });
	assert.deepEqual(list, want);
	// The helper takes only folders under the home folder: no temp folder, no system folder.
	assert.ok(list.every((p) => p.startsWith(`${home}/`)));
	// A new checkout beside other folders is listed on the next check.
	dirs(home, "Desktop/new-repo/.git");
	assert.ok((await excludeList({ homeDir: home })).includes(join(home, "Desktop/new-repo")));
	// A home folder that holds only checkouts lists each one, never itself.
	const bare = scratch();
	dirs(bare, "repo/.git");
	assert.deepEqual(await codeFolders(bare), [join(bare, "repo")]);
});

test("a folder inside a .noindex folder needs no exclusion: Spotlight skips it with no admin rights", async () => {
	const home = scratch();
	dirs(home, "builds.noindex/app", "builds", "x.noindex");
	const cfg = { homeDir: home, spotlightExclude: ["~/builds.noindex/app", "~/x.noindex", "~/builds"] };
	assert.deepEqual(await excludeList(cfg), [join(home, "builds")]);
});

test("spotlightExclude replaces the default list; a folder is listed once it appears", async () => {
	const home = scratch();
	const cfg = { homeDir: home, spotlightExclude: ["~/builds", "~/later", "~/a-file"] };
	dirs(home, "builds");
	writeFileSync(join(home, "a-file"), "");
	assert.deepEqual(await excludeList(cfg), [join(home, "builds")]);
	dirs(home, "later");
	assert.deepEqual(await excludeList(cfg), [join(home, "builds"), join(home, "later")]);
});


test("the Mac app is found in the person's own Applications folder first, else the shared one", () => {
	const exe = "Contents/MacOS/Swarm Janitor";
	const has = (...apps) => (p) => apps.some((a) => p === join(a, exe));
	assert.equal(findApp({ home: "/Users/me", exists: has("/Users/me/Applications/Swarm Janitor.app", "/Applications/Swarm Janitor.app") }), "/Users/me/Applications/Swarm Janitor.app");
	assert.equal(findApp({ home: "/Users/me", exists: has("/Applications/Swarm Janitor.app") }), "/Applications/Swarm Janitor.app");
	assert.equal(findApp({ home: "/Users/me", exists: () => false }), null);
});

/** The hourly check on the fixture home: Spotlight still indexes `indexedNow`; the app exits with `code`. */
async function check({ app = "/Applications/Swarm Janitor.app", code = 0, indexedNow, start = true } = {}) {
	const { home } = fixture();
	const lines = [];
	const runs = [];
	const indexed = async (f) => (indexedNow ?? [join(home, "dotfiles")]).includes(f);
	const run = (argv, { onExit }) => {
		runs.push(argv);
		if (start) setImmediate(() => onExit(code));
		return start;
	};
	await spotlightCheck({ home, app, indexed, run, log: (l) => lines.push(l) });
	return { home, lines, runs };
}

test("each hour the folders Spotlight still indexes go to the app's helper, and the log names them", async () => {
	const { home, lines, runs } = await check();
	assert.deepEqual(runs, [[appProgram("/Applications/Swarm Janitor.app"), HELPER_FLAG, join(home, "dotfiles")]]);
	assert.deepEqual(lines, [{ guard: "spotlight", folders: 8, added: [join(home, "dotfiles")], result: "added" }]);
	const failed = await check({ code: 1 });
	assert.equal(failed.lines[0].result, "failed: 1");
	const notStarted = await check({ start: false });
	assert.equal(notStarted.lines[0].result, "failed to start");
});

test("with no app, or its helper off, the check only names the indexed folders and asks for nothing", async () => {
	for (const c of [await check({ app: null }), await check({ code: HELPER_OFF })]) {
		assert.deepEqual(c.lines, [{ guard: "spotlight", folders: 8, indexed: [join(c.home, "dotfiles")], helper: "not installed" }]);
	}
	assert.deepEqual((await check({ app: null })).runs, [], "no app: nothing runs");
	// Every folder already out of Spotlight: the helper is not called.
	const none = await check({ indexedNow: [] });
	assert.deepEqual([none.runs, none.lines], [[], [{ guard: "spotlight", folders: 8, indexed: [] }]]);
});

// A home folder as a swarm leaves it: 40,000 folders on one level, 5 levels down, none a checkout but the last one made.
// The search must not hold that level: before, each path on it took about 800 bytes and the search took 59 MB on the dev Mac.
const SEARCH_BUDGET_MB = 32;

test("spotlight-memory: a search of a home folder with 40,000 folders on one level stays within its memory budget", { timeout: 150_000 }, (t) => {
	const home = scratch();
	for (let a = 0; a < 40; a++) for (let b = 0; b < 40; b++) for (let c = 0; c < 25; c++) mkdirSync(join(home, "runs", `job-${a}`, `tree-${b}`, "work", `part-${c}`), { recursive: true });
	const [repo] = dirs(home, "runs/job-39/tree-39/work/part-24/.git").map((p) => join(p, ".."));
	const out = execFileSync(process.execPath, [...ENGINE_NODE_FLAGS, new URL("./_lib/code-folders-child.mjs", import.meta.url).pathname, home], { encoding: "utf8" });
	const { found, beforeMb, peakMb } = JSON.parse(out);
	assert.deepEqual(found, [repo]);
	t.diagnostic(`the search took ${Math.round(peakMb - beforeMb)} MB of resident memory on top of ${Math.round(beforeMb)} MB`);
	assert.ok(peakMb - beforeMb <= SEARCH_BUDGET_MB, `the search took ${Math.round(peakMb - beforeMb)} MB of resident memory, over the budget of ${SEARCH_BUDGET_MB} MB`);
});

test("the hourly search rests between its slices, so its CPU is spread over minutes, and finds the same folders", async () => {
	const { home, want } = fixture();
	const rests = [];
	const plain = await codeFolders(home);
	const paced = await codeFolders(home, { restMs: 7, sliceMs: 0, pause: async (ms) => void rests.push(ms) });
	assert.deepEqual(paced, plain);
	assert.ok(rests.length > 5 && rests.every((ms) => ms === 7), `${rests.length} rests`);
	assert.deepEqual(await excludeList({ homeDir: home, restMs: 1 }), want);
	assert.ok(SPOTLIGHT_REST_MS >= 2000, "the check's default rest keeps its duty under 2 percent of one core");
});
