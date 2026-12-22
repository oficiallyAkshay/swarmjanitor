import { join } from "node:path";
import { orphan, owned } from "../plant.mjs";

const browser = (root, profile) => `${join(root, "Chromium.app/Contents/MacOS/chrome-headless-shell")} --headless=new --user-data-dir=${join(root, profile)}`;

export default {
	marks: { graceMinutes: 0 },
	ctx: (root) => ({ tempRoots: [root] }),
	plant: (root) => ({ finished: orphan(browser(root, "finished-profile")), keep: owned(browser(root, "kept-profile")) }),
};
