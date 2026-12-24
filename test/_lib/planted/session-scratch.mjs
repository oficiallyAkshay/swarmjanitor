import { ctxOf, scene, scratchDirs } from "../worktrees-scene.mjs";

// A scratch folder whose session is over goes; one whose session nobody can prove over stays.
let fx;

export default {
	ctx: () => ctxOf(fx),
	look: () => ({ owners: [(c) => (c.id === "finished" ? "yes" : "not mine")], cwds: [], openPaths: [], procs: [] }),
	plant() {
		fx = scene("planted-scratch-");
		const dirs = scratchDirs(fx, ["finished", "keep"]);
		return { finished: { path: dirs.finished.dir }, keep: { path: dirs.keep.dir } };
	},
};
