import { appendFileSync } from "node:fs";
import { join } from "node:path";
import { fill, makeRepo, realLook } from "../rebuildables-fixtures.mjs";

// A worktree the app owns, clean, with a committed lockfile, goes; one whose lockfile is changed stays.
let repo;

export default {
	ctx: () => repo.ctx(),
	look: () => realLook(),
	plant(root) {
		repo = makeRepo({ root });
		const finished = repo.addWt("finished");
		const keep = repo.addWt("keep");
		fill(join(finished, "node_modules"));
		fill(join(keep, "node_modules"));
		appendFileSync(join(keep, "package-lock.json"), "\n");
		return { finished: { path: join(finished, "node_modules") }, keep: { path: join(keep, "node_modules") } };
	},
};
