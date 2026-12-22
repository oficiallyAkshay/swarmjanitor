import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { ctxOf, lookOf, scene } from "../worktrees-scene.mjs";

// A folder with no .git beside the repository whose files match a pushed commit goes after the (pretended) restart;
// one with a changed file stays.
let fx;

export default {
	// The search looks in the repository's parent folder only when it sits inside the home folder and is not it.
	ctx: () => ctxOf(fx, { home: dirname(fx.root), bootMs: Date.now() + 60_000 }),
	look: () => lookOf(fx),
	plant() {
		fx = scene("planted-copies-");
		fx.writeRegistry();
		const copy = (name, text) => {
			const dir = join(fx.root, name);
			mkdirSync(dir);
			writeFileSync(join(dir, ".gitignore"), "node_modules/\n*.log\n");
			writeFileSync(join(dir, "a.txt"), text);
			return dir;
		};
		return { finished: { path: copy("same-copy", "a\n") }, keep: { path: copy("changed-copy", "a, changed\n") } };
	},
};
