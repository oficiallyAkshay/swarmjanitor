import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fill, makeRepo, realLook } from "../rebuildables-fixtures.mjs";

// A checkout unchanged since the (pretended) restart loses node_modules even with unsaved work in it; one with no
// lockfile keeps it.
let repo;

export default {
	ctx: () => repo.ctx({ bootMs: Date.now() + 60_000 }),
	look: () => realLook(),
	plant(root) {
		repo = makeRepo({ root });
		const finished = repo.addWt("finished");
		const keep = repo.addWt("keep");
		fill(join(finished, "node_modules"));
		fill(join(keep, "node_modules"));
		writeFileSync(join(finished, "draft.txt"), "unsaved\n");
		rmSync(join(keep, "package-lock.json"));
		return { finished: { path: join(finished, "node_modules") }, keep: { path: join(keep, "node_modules") } };
	},
};
