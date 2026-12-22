import { mkdirSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fill, makeRepo, realLook } from "../rebuildables-fixtures.mjs";

// The listed folder is a mark, set before the pair's root exists: a fixed folder in the (hermetic) temp folder.
// The real path: the rule reads it through its links (/var is a link to /private/var).
const LISTED = join(realpathSync(tmpdir()), "planted-module-caches-listed");

// An unused hash-named cache goes; one a worktree's node_modules links to stays.
let repo;

export default {
	marks: { moduleCacheDirs: LISTED },
	ctx: () => repo.ctx(),
	look: () => realLook(),
	plant(root) {
		repo = makeRepo({ root });
		rmSync(LISTED, { recursive: true, force: true });
		mkdirSync(LISTED);
		const finished = join(LISTED, "dddddddd33333333");
		const keep = join(LISTED, "abcdef0123456789");
		fill(join(finished, "node_modules"));
		fill(join(keep, "node_modules"));
		symlinkSync(join(keep, "node_modules"), join(repo.addWt("links"), "node_modules"));
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
