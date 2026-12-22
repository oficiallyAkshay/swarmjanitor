/**
 * src/rules/dev-caches.mjs — the developer caches that download or build again (npm, npx, pre-commit, gh, Go build
 * and module, SwiftPM, Xcode DerivedData). They go only when space is low and no process is inside, has a file open
 * in or names one. Go makes its module cache read-only, so only `go clean -modcache` may clear that one: its item
 * says so (`goModCache`) and names the go to run (`goBin`).
 */

import { existsSync, lstatSync } from "node:fs";
import { platform } from "../platform/index.mjs";

// Without a go to run, the module cache cannot be cleared the one way it may be.
const goIsThere = ({ goModCache, goBin }) => (goModCache && !goBin ? "go not found" : null);

export default {
	name: "dev-caches",
	about: "a developer cache (npm, npx, pre-commit, gh, Go, SwiftPM, Xcode) that is made again when needed, unused while space is low",
	subject: "folder",
	owner: "none",
	judge: "devCache",
	checks: [goIsThere],
	rebuildable: true,
	act: "remove",
	on: true,
	marks: {},
	find({ devCacheDirs = platform.devCacheDirs ?? [], goModCacheDir = platform.goModCacheDir?.(), goBin = platform.findGo?.() ?? null, uid = platform.userId?.() } = {}) {
		const found = [];
		for (const path of devCacheDirs) {
			try {
				if (!existsSync(path) || lstatSync(path).uid !== uid) continue;
				found.push(path === goModCacheDir ? { path, goModCache: true, goBin } : { path });
			} catch {
				// a cache that cannot be read is not found
			}
		}
		return found;
	},
	idle: () => null,
};
