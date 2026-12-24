/**
 * src/rules/module-caches.mjs — a hash-named folder (with a `node_modules` inside) in a listed module cache folder
 * that no repository links to, no lockfile hash names and no process uses. Nothing is listed by default, so nothing is
 * read. A link is never followed. With no repository visited, nothing goes: any cache could still be in use.
 */

import { lstatSync } from "node:fs";
import { listDir } from "../walk.mjs";
import { join } from "node:path";
import { JUDGE_CHECKS } from "../judge.mjs";
import { fromLook, listed, notPlainFolder, realListed, visited } from "../rebuildables.mjs";

const HASH = /^[0-9a-f]{8,}$/i;

const hasNodeModules = (dir) => {
	try {
		return lstatSync(join(dir, "node_modules")).isDirectory();
	} catch {
		return false;
	}
};

export default {
	name: "module-caches",
	about: "a hash-named cache folder in a listed module cache folder that no repository links to, no lockfile hash names and nothing uses",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: { moduleCacheDirs: "" },
	async find(ctx, { moduleCacheDirs }) {
		const dirs = realListed(listed(moduleCacheDirs));
		if (!dirs.length) return [];
		const { repos } = await visited(ctx);
		if (!repos.length) return [];
		const repoPaths = [...new Set(repos.flatMap((r) => r.records.map((x) => x.path)))];
		const out = [];
		for (const dir of dirs) {
			for (const ent of listDir(dir, { types: true })) {
				if (!HASH.test(ent.name) || !(ent.isSymbolicLink() || hasNodeModules(join(dir, ent.name)))) continue;
				const path = join(dir, ent.name);
				out.push({ path, orig: path, name: ent.name, repoPaths });
			}
		}
		return out;
	},
	checks: [fromLook, notPlainFolder, ...JUDGE_CHECKS.moduleCache],
	idle: () => null,
};
