/**
 * src/temp-rules.mjs — what the two temp rules (src/rules/temp-entries.mjs, src/rules/private-tmp-folders.mjs) share:
 * listing a temp folder's entries as candidates, and reading the slow loop's look into the fields the judge's `temp`
 * checks were written to read. The checks themselves are the judge's (src/judge.mjs); a rule only finds and bridges.
 */

import { execFile } from "node:child_process";
import { uptime } from "node:os";
import { existsSync, lstatSync, realpathSync } from "node:fs";
import { listDir } from "./walk.mjs";
import { resolve } from "node:path";
import { promisify } from "node:util";
import { under } from "./probes.mjs";
import { isAlive } from "./proc.mjs";
import { isInside, platform, within } from "./platform/index.mjs";

const execFileP = promisify(execFile);

/** The names a person lists as prefixes: a string split on ":", with an empty one or one that leaves the folder dropped. */
export const prefixList = (text) => String(text ?? "").split(":").filter((p) => p && !/[\\/]/.test(p));

/** The names directly inside `root` (in any of its spellings) that an open file is in. */
function namesInUse(openPaths, roots) {
	const names = new Set();
	for (const p of openPaths) for (const root of roots) if (isInside(p, root)) names.add(p.slice(root.length + 1).split(/[\\/]/)[0]);
	return names;
}

/**
 * The first check of both rules: gives the judge's temp checks what Trash Panda read before judging. `it.look` is the
 * slow loop's look; an open-file list that could not be read keeps the entry.
 */
export function fromLook(it) {
	const { look } = it;
	if (!Array.isArray(look?.openPaths)) return "open files could not be checked";
	it.used = namesInUse(look.openPaths, it.rootForms);
	it.procs = look.procs;
	it.owners = look.owners;
	return null;
}

/**
 * The entries of `root` as candidates, or [] when `root` is not the folder it must be: it must resolve to `rootRe`'s
 * shape, and (`own`) belong to this user. `listed(name)` is the prefix a name starts with, or undefined; `take(name,
 * path)` says whether an entry is a candidate. An entry that is or holds one of `skip` is left out. `window(names)`
 * gives the unlisted names this pass takes, before any candidate is made (a folder may hold 60,000 of them).
 */
export function listEntries({ root, rootRe, own, prefixes = [], unlisted, folders = false, skip = [], uid, execImpl, alive, bootMs, idleDays, window = (names) => names }) {
	if (!root || (!prefixes.length && !unlisted)) return [];
	let realRoot;
	let names;
	try {
		realRoot = realpathSync(root);
		if (!rootRe.test(realRoot)) return [];
		if (own && lstatSync(realRoot).uid !== uid) return [];
		names = listDir(realRoot);
	} catch {
		return [];
	}
	// The spellings a process may name the folder by: macOS links /var to /private/var.
	const rootForms = [...new Set([realRoot, realRoot.replace(/^\/private(?=\/(?:var|tmp)(?:\/|$))/, ""), root])];
	// The skipped paths as the listing spells them: /tmp is a link on macOS.
	const skipped = skip.filter(Boolean).map((p) => (existsSync(p) ? realpathSync(p) : resolve(p)));
	const isListed = (name) => prefixes.some((p) => name.startsWith(p));
	const listedNames = names.filter(isListed);
	const base = under(realRoot);
	const found = [];
	for (const name of [...listedNames, ...(unlisted ? window(names.filter((n) => !isListed(n))) : [])]) {
		const path = base + name;
		if (skipped.some((p) => within(p, path))) continue;
		const listed = isListed(name);
		if (folders) {
			try {
				const st = lstatSync(path);
				if (!st.isDirectory() || st.isSymbolicLink() || st.uid !== uid) continue;
			} catch {
				continue;
			}
		}
		found.push({ path, name, listed, uid, rootForms, realRoot, alive, execImpl, idleDays, bootMs });
	}
	// Listed entries first.
	return found.sort((a, b) => Number(b.listed) - Number(a.listed));
}

/** The test seams of ctx, with the production defaults. */
export function tempSeams(ctx) {
	return {
		uid: ctx.uid ?? platform.userId(),
		execImpl: ctx.execImpl ?? execFileP,
		alive: ctx.alive ?? isAlive,
		bootMs: ctx.bootMs ?? Date.now() - uptime() * 1000,
		skip: ctx.skip ?? [platform.scratchRoot(), platform.userTempDir()],
	};
}
