/**
 * src/walk.mjs — the one place that reads a folder's entries. Every rule and finder lists folders through it.
 * An unreadable or missing folder has no entries: it gives [] and never throws.
 */

import { readdirSync } from "node:fs";
import { join } from "node:path";

/** The names in `dir`, or with `{ types: true }` its Dirent entries; [] when the folder cannot be read. */
export function listDir(dir, { types = false } = {}) {
	try {
		return types ? readdirSync(dir, { withFileTypes: true }) : readdirSync(dir);
	} catch {
		return [];
	}
}

/**
 * The strict read: the Dirent entries of `dir`, throwing when the folder cannot be read. A caller that must not act
 * on a half-read folder (a rule that would miss what keeps an item) uses this and gives no candidates on the throw.
 */
export function listDirStrict(dir) {
	return readdirSync(dir, { withFileTypes: true });
}

/**
 * The one recursive walk: the folders under `root` down to `maxDepth` levels (1 = the folders right inside `root`),
 * skipping a folder `skip(name)` names. `visit(path, entry, depth)` is called for each folder; a return of `false`
 * stops the walk going into it. An unreadable folder is skipped, or with `failClosed` it throws.
 */
export function walkDirs(root, { maxDepth = 1, skip = () => false, failClosed = false, visit = () => true } = {}) {
	const walk = (dir, depth) => {
		for (const ent of failClosed ? listDirStrict(dir) : listDir(dir, { types: true })) {
			if (!ent.isDirectory() || skip(ent.name)) continue;
			const path = join(dir, ent.name);
			if (visit(path, ent, depth) !== false && depth < maxDepth) walk(path, depth + 1);
		}
	};
	walk(root, 1);
}
