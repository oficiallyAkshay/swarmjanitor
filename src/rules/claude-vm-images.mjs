/**
 * src/rules/claude-vm-images.mjs — the `claudevm.bundle` image in each Claude desktop app's `vm_bundles` folder. The
 * app downloads it again, so it goes once no process is inside it, has a file open in it or names it.
 */

import { existsSync, lstatSync, readdirSync, realpathSync, statSync } from "node:fs";
import { join } from "node:path";
import { platform } from "../platform/index.mjs";
import { ruleFacts } from "../facts.mjs";

const CLAUDE_APP_DIR_RE = /^Claude(-.+)?$/;
const VM_BUNDLE = "claudevm.bundle";

/** The `vm_bundles` folder of each Claude desktop app data folder under `dir`, or [] when it cannot be read. */
export function vmBundleRoots(dir = platform.appSupportDir) {
	try {
		return readdirSync(dir)
			.filter((n) => CLAUDE_APP_DIR_RE.test(n))
			.map((n) => join(dir, n, "vm_bundles"));
	} catch {
		return [];
	}
}

// A link is never removed, whatever it points at.
const notALink = ({ path }) => (lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink() ? "not a plain directory" : null);

export default {
	...ruleFacts("claude-vm-images"),
	checks: [notALink],
	find({ vmRoots = vmBundleRoots(), uid = platform.userId?.() } = {}) {
		const found = [];
		for (const root of vmRoots) {
			const path = join(root, VM_BUNDLE);
			try {
				if (!existsSync(path) || statSync(realpathSync(root)).uid !== uid) continue;
				found.push({ path });
			} catch {
				// a root that cannot be read has no image to find
			}
		}
		return found;
	},
	idle: () => null,
};
