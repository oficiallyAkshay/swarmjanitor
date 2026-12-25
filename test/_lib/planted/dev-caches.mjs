import { realpathSync } from "node:fs";
import { join } from "node:path";
import { folderWith, holdOpen, lookNow } from "../caches-plant.mjs";

const at = (root, name) => join(realpathSync(root), name);

export default {
	// Two planted caches stand for the platform's list, and the Go module cache is a third place that does not exist.
	ctx: (root) => ({ devCacheDirs: [at(root, "finished-cache"), at(root, "kept-cache")], goModCacheDir: at(root, "no-go-mod"), goBin: null }),
	look: () => lookNow({ lowSpace: true }),
	async plant(root) {
		const finished = folderWith(at(root, "finished-cache"), { bytes: 1_500_000 });
		const keep = folderWith(at(root, "kept-cache"), { bytes: 1_500_000 });
		await holdOpen(join(keep, "sub", "f"));
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
