import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { git } from "../git.mjs";
import { tempLook } from "./temp-entries.mjs";

export default {
	ctx: (root) => ({ sharedTempRoot: join(realpathSync(root), "shared"), sharedTempRe: /./, skip: [], bootMs: Date.now() + 3_600_000 }),
	look: () => tempLook(),
	plant(root) {
		const real = realpathSync(root);
		const shared = join(real, "shared");
		mkdirSync(shared);
		// Finished: a loose folder of this user, older than the last restart.
		mkdirSync(join(shared, "old-job"));
		writeFileSync(join(shared, "old-job", "out.log"), "x");
		// To keep: a clone holding a commit its remote lacks.
		git(real, "init", "--bare", "-b", "main", join(real, "remote.git"));
		git(real, "clone", join(real, "remote.git"), join(shared, "unpushed-work"));
		writeFileSync(join(shared, "unpushed-work", "a"), "a");
		git(join(shared, "unpushed-work"), "add", "a");
		git(join(shared, "unpushed-work"), "commit", "-m", "a");
		return { finished: { path: join(shared, "old-job") }, keep: { path: join(shared, "unpushed-work") } };
	},
};
