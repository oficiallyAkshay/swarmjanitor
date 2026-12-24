import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { git } from "../git.mjs";
import { tempLook } from "./temp-entries.mjs";

export default {
	ctx: (root) => ({ runRoots: [join(realpathSync(root), "tool", "runs")], skip: [], bootMs: Date.now() + 3_600_000 }),
	look: () => tempLook(),
	plant(root) {
		const real = realpathSync(root);
		const runs = join(real, "tool", "runs");
		mkdirSync(runs, { recursive: true });
		// Finished: a run folder older than the last restart.
		mkdirSync(join(runs, "run-1-build"));
		writeFileSync(join(runs, "run-1-build", "out.log"), "x");
		// To keep: a run folder holding a clone with a commit its remote lacks.
		git(real, "init", "--bare", "-b", "main", join(real, "remote.git"));
		mkdirSync(join(runs, "run-2-build"));
		git(real, "clone", join(real, "remote.git"), join(runs, "run-2-build", "repo"));
		writeFileSync(join(runs, "run-2-build", "repo", "a"), "a");
		git(join(runs, "run-2-build", "repo"), "add", "a");
		git(join(runs, "run-2-build", "repo"), "commit", "-m", "a");
		return { finished: { path: join(runs, "run-1-build") }, keep: { path: join(runs, "run-2-build") } };
	},
};
