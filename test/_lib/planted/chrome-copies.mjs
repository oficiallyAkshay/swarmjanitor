import { mkdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { folderWith, holdOpen, lookNow } from "../caches-plant.mjs";

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const rootOf = (root) => join(realpathSync(root), "X", "com.google.Chrome.code_sign_clone");

export default {
	// The real Chrome copy roots are never touched: the root is planted, with a pattern for it.
	ctx: (root) => ({ chromeRoots: [rootOf(root)], chromeRootRe: new RegExp(`^${escapeRe(rootOf(root))}$`) }),
	// No Chrome is listed, so a Chrome running on this Mac cannot keep the finished copy.
	look: (root) => lookNow({ procs: [] }),
	async plant(root) {
		mkdirSync(rootOf(root), { recursive: true });
		const finished = folderWith(join(rootOf(root), "code_sign_clone.FINISHED"));
		const keep = folderWith(join(rootOf(root), "code_sign_clone.KEPT"));
		await holdOpen(join(keep, "sub", "f"));
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
