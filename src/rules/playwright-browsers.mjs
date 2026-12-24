/**
 * src/rules/playwright-browsers.mjs — a browser build (`<name>-<revision>`) in the Playwright browsers folder that no
 * installed playwright's browsers.json names, and that nothing has a file open in. With no installed playwright found,
 * or one that cannot be read, nothing goes: what is needed is not known.
 */

import { existsSync, readFileSync, realpathSync } from "node:fs";
import { listDir } from "../walk.mjs";
import { join } from "node:path";
import { JUDGE_CHECKS } from "../judge.mjs";
import { platform } from "../platform/index.mjs";
import { fromLook, notPlainFolder, visited } from "../rebuildables.mjs";

export default {
	name: "playwright-browsers",
	about: "a browser build in the Playwright browsers folder that no installed playwright names and nothing has open",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: {},
	async find(ctx) {
		const root = ctx.playwrightRoot === undefined ? platform.playwrightRoot : ctx.playwrightRoot;
		if (!root || !existsSync(root)) return [];
		const realRoot = realpathSync(root);
		const needed = new Set();
		const named = new Set();
		let found = 0;
		// false when the file exists but cannot be read
		const addBrowsers = (file) => {
			if (!existsSync(file)) return true;
			try {
				for (const b of JSON.parse(readFileSync(file, "utf8")).browsers) {
					const prefix = String(b.name).replace(/-/g, "_");
					named.add(prefix);
					needed.add(`${prefix}-${b.revision}`);
				}
			} catch {
				return false;
			}
			found += 1;
			return true;
		};
		let links = [];
		try {
			links = listDir(join(realRoot, ".links")).map((f) => readFileSync(join(realRoot, ".links", f), "utf8").trim());
		} catch {
			// a link file that cannot be read
		}
		const { repos } = await visited(ctx);
		const folders = [...links.filter((p) => existsSync(p)), ...repos.flatMap((r) => r.records.map((x) => join(x.path, "node_modules", "playwright-core")))];
		for (const folder of folders) if (!addBrowsers(join(folder, "browsers.json"))) return [];
		if (!found) return [];
		const out = [];
		for (const ent of listDir(realRoot, { types: true })) {
			const m = !ent.name.startsWith(".") && ent.isDirectory() ? /^([a-z_]+)-(\d+)$/.exec(ent.name) : null;
			if (m && named.has(m[1])) out.push({ path: join(realRoot, ent.name), name: ent.name, needed });
		}
		return out;
	},
	checks: [fromLook, notPlainFolder, ...JUDGE_CHECKS.playwright],
	idle: () => null,
};
