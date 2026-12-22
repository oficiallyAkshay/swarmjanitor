import { join } from "node:path";
import { board, orphan } from "../plant.mjs";

export default {
	marks: { graceMinutes: 0 },
	ctx: (root) => ({ boards: [board(root, { "run-done": "done", "run-live": "running" })] }),
	plant(root) {
		const app = (run) => join(root, "worktrees", run, ".proof", "Proof.app", "Contents", "MacOS", "Proof");
		return { finished: orphan(`${app("run-done")} --serve`), keep: orphan(`${app("run-live")} --serve`) };
	},
};
