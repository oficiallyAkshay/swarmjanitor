import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { ctxOf, lookOf, scene } from "../worktrees-scene.mjs";

// A clean worktree whose commits the remote holds goes once the (pretended) restart is past; one with an
// uncommitted change stays.
let fx;

export default {
	ctx: () => ctxOf(fx, { bootMs: Date.now() + 60_000 }),
	look: () => lookOf(fx),
	plant() {
		fx = scene("planted-worktrees-");
		const finished = fx.wt("finished");
		const keep = fx.wt("keep");
		writeFileSync(join(keep.path, "a.txt"), "changed\n");
		fx.writeRegistry();
		return { finished: { path: finished.path }, keep: { path: keep.path } };
	},
};
