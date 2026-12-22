import { mkdirSync, realpathSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import { orphan } from "../plant.mjs";
import { folderWith, lookNow } from "../caches-plant.mjs";

const cacheOf = (root) => join(realpathSync(root), "uv-cache");

export default {
	// A uv that holds the cache lock is made up: its binary answers `cache dir`, and the lock has a holder.
	ctx: (root) => ({
		uvBin: "/planted/uv",
		execImpl: async () => ({ stdout: `${cacheOf(root)}\n` }),
		fileHolders: async () => [{ pid: "1", command: "uv" }],
	}),
	look: () => lookNow({ lowSpace: true }),
	plant(root) {
		const archive = join(cacheOf(root), "archive-v0");
		const finished = folderWith(join(archive, "finished"), { daysOld: 2 });
		const keep = folderWith(join(archive, "kept"), { daysOld: 2 });
		mkdirSync(join(cacheOf(root), "environments-v2"));
		const link = join(cacheOf(root), "environments-v2", "env");
		symlinkSync(keep, link);
		// A real process runs from the environment that links to the kept entry (it ends by itself).
		orphan(`${link}/bin/python`, ["30"]);
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
