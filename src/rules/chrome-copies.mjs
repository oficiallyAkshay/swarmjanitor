/**
 * src/rules/chrome-copies.mjs — the `code_sign_clone.*` folders Chrome leaves directly inside its copy roots, in this
 * user's temp area. The judge's chrome checks keep one a process has a file open in, one that is not a plain folder,
 * and every one while a Chrome older than it runs; any other copy is finished.
 */

import { existsSync, realpathSync, statSync } from "node:fs";
import { listDir } from "../walk.mjs";
import { join } from "node:path";
import { platform } from "../platform/index.mjs";

const COPY_PREFIX = "code_sign_clone.";

export default {
	name: "chrome-copies",
	about: "a code_sign_clone folder Chrome left inside its copy root, which no process has open and no older Chrome runs beside",
	subject: "folder",
	owner: "none",
	judge: "chrome",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find({ chromeRoots = platform.chromeCopyRoots?.() ?? [], chromeRootRe = platform.CHROME_ROOT_RE, uid = platform.userId?.() } = {}) {
		const found = [];
		for (const root of chromeRoots) {
			try {
				if (!existsSync(root)) continue;
				// The root must resolve to the shape macOS hands out, and be this user's: a link to anywhere else gives nothing.
				const realRoot = realpathSync(root);
				if (!chromeRootRe.test(realRoot) || statSync(realRoot).uid !== uid) continue;
				for (const ent of listDir(realRoot, { types: true })) if (ent.name.startsWith(COPY_PREFIX)) found.push({ path: join(realRoot, ent.name) });
			} catch {
				// a root that cannot be read has no copy to find
			}
		}
		return found;
	},
	idle: () => null,
};
