import { mkdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { folderWith, holdOpen, lookNow } from "../caches-plant.mjs";

const bundle = (root, app) => join(realpathSync(root), app, "vm_bundles", "claudevm.bundle");

export default {
	ctx: (root) => ({ vmRoots: ["Claude", "Claude-3p"].map((a) => join(realpathSync(root), a, "vm_bundles")) }),
	look: () => lookNow(),
	async plant(root) {
		for (const app of ["Claude", "Claude-3p"]) mkdirSync(join(realpathSync(root), app, "vm_bundles"), { recursive: true });
		const finished = folderWith(bundle(root, "Claude"));
		const keep = folderWith(bundle(root, "Claude-3p"));
		await holdOpen(join(keep, "sub", "f"));
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
