import { join } from "node:path";
import { ctxOf, lookOf, scene, scratchDirs } from "../worktrees-scene.mjs";

// A scratch folder whose session is over goes; one whose session is still open stays. The owners are the
// production readers, over session records written into the scene.
let fx;

export default {
	ctx: () => ctxOf(fx),
	look: () => lookOf(fx),
	plant() {
		fx = scene("planted-scratch-");
		const dirs = scratchDirs(fx, ["finished", "keep"]);
		fx.session(join(fx.root, "work-finished"), true, "finished");
		fx.session(join(fx.root, "work-keep"), false, "keep");
		fx.writeRegistry();
		return { finished: { path: dirs.finished.dir }, keep: { path: dirs.keep.dir } };
	},
};
