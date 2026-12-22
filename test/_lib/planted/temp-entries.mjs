import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { platform } from "../../../src/platform/index.mjs";
import { git } from "../git.mjs";

const LATER = () => Date.now() + 3_600_000;

/** The look the slow loop gives: the real process list, no open files, no session records. */
export const tempLook = async () => ({ procs: await platform.processList(), openPaths: [], owners: [] });

/** A folder `temp` under `root` to stand for the temp folder, and a remote outside it. */
export function plantTemp(root) {
	const real = realpathSync(root);
	const temp = join(real, "temp");
	mkdirSync(temp);
	return { real, temp };
}

export default {
	ctx: (root) => ({ tempRoot: join(realpathSync(root), "temp"), tempRootRe: /./, skip: [], bootMs: LATER() }),
	look: () => tempLook(),
	plant(root) {
		const { real, temp } = plantTemp(root);
		// Finished: a plain folder, older than the last restart (the pair says the restart is ahead).
		mkdirSync(join(temp, "old-build"));
		writeFileSync(join(temp, "old-build", "out.log"), "x");
		// To keep: a clone holding a commit its remote lacks.
		git(real, "init", "--bare", "-b", "main", join(real, "remote.git"));
		git(real, "clone", join(real, "remote.git"), join(temp, "unpushed-work"));
		writeFileSync(join(temp, "unpushed-work", "a"), "a");
		git(join(temp, "unpushed-work"), "add", "a");
		git(join(temp, "unpushed-work"), "commit", "-m", "a");
		return { finished: { path: join(temp, "old-build") }, keep: { path: join(temp, "unpushed-work") } };
	},
};
