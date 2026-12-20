// The Spotlight folder finder (src/spotlight.mjs): the code folders the Spotlight helper keeps out of the index.

import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { codeFolders, excludeList, findApp } from "../src/spotlight.mjs";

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
