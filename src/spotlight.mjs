// Spotlight indexes every change in the folders where agent sessions build and test, which costs CPU. The Swarm
// Janitor Mac app keeps those folders out of Spotlight through its named, signed helper (mac/Sources/SpotlightHelper,
// "Swarm Janitor: Exclude code folders from Spotlight"), or guides the person to add them in System Settings. This file finds the folders; the app asks.

import { existsSync } from "node:fs";
import { readdir, realpath, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

const DEPTH = 6; // how far below the home folder a checkout is looked for
// Never walked: no repositories there, or the folder is excluded whole.
const SKIP = new Set(["node_modules", "Library", "Pictures", "Music", "Movies", ".Trash", ".git", ".claude", ".npm", ".cache"]);

/**
 * The code folders under the home folder: a folder whose subfolders are all git checkouts (a worktree root, a
 * folder of repositories) whole, else each checkout in it. Never the home folder itself.
 */
export async function codeFolders(home) {
	const found = [];
	let level = [home];
	for (let depth = 0; depth <= DEPTH && level.length; depth++) {
		const next = [];
		for (const dir of level) {
			let entries;
			try {
				entries = await readdir(dir, { withFileTypes: true });
			} catch {
				continue;
			}
			const subs = entries.filter((e) => e.isDirectory()).map((e) => ({ e, path: join(dir, e.name) }));
			// A .git folder, or the .git file of a linked worktree.
			const checkouts = subs.filter((s) => existsSync(join(s.path, ".git"))).map((s) => s.path);
			if (checkouts.length && checkouts.length === subs.length && dir !== home) found.push(dir);
			else found.push(...checkouts);
			// A checkout is excluded whole; a .noindex folder is skipped by Spotlight already.
			for (const { e, path } of subs) if (!checkouts.includes(path) && !SKIP.has(e.name) && !e.name.endsWith(".noindex")) next.push(path);
		}
		level = next;
	}
	return found;
}

/**
 * The folders to exclude that exist now (the helper takes only folders under the home folder, so no temp folder), by real path, without any that sits inside another. A folder inside a
 * `.noindex` folder is left out: Spotlight skips it already, with no admin rights (macOS 27 honors that, and no
 * longer honors a `.metadata_never_index` file in a folder).
 */
export async function excludeList(cfg) {
	const home = cfg.homeDir;
	const wanted = cfg.spotlightExclude
		? cfg.spotlightExclude.map((p) => (p.startsWith("~/") ? join(home, p.slice(2)) : p))
		: [...(await codeFolders(home)), join(home, ".claude"), join(home, ".npm"), join(home, ".cache")];
	const real = new Set();
	for (const p of wanted) {
		try {
			const r = await realpath(p);
			if ((await stat(r)).isDirectory() && !/\.noindex(\/|$)/.test(r)) real.add(r);
		} catch {} // not there yet: it is added when it appears
	}
	return [...real].filter((p) => ![...real].some((o) => o !== p && p.startsWith(`${o}/`))).sort();
}

/** The Swarm Janitor Mac app, where it is installed (the person's own Applications folder first); null when there is none. */
export function findApp({ home = homedir(), exists = existsSync } = {}) {
	return [join(home, "Applications/Swarm Janitor.app"), "/Applications/Swarm Janitor.app"].find((a) => exists(join(a, "Contents/MacOS/Swarm Janitor"))) ?? null;
}
