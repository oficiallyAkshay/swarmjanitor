/**
 * src/walk.mjs — the one place that reads a folder's entries. Every rule and finder lists folders through it.
 * An unreadable or missing folder has no entries: it gives [] and never throws.
 */

import { readdirSync } from "node:fs";

/** The names in `dir`, or with `{ types: true }` its Dirent entries; [] when the folder cannot be read. */
export function listDir(dir, { types = false } = {}) {
	try {
		return types ? readdirSync(dir, { withFileTypes: true }) : readdirSync(dir);
	} catch {
		return [];
	}
}
