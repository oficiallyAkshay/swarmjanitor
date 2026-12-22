import { join } from "node:path";
import { board, headlessSession, orphan } from "../plant.mjs";

export default {
	marks: { quietMinutes: 0 },
	ctx: (root) => ({ sessionsDir: join(root, "sessions"), historyDir: join(root, "projects"), boards: [board(root, { "run-done": "done", "run-live": "running" })] }),
	plant(root) {
		const finished = orphan("agent-job -p planted");
		const keep = orphan("agent-job -p planted");
		headlessSession(root, finished.pid, join(root, "worktrees", "run-done"));
		headlessSession(root, keep.pid, join(root, "worktrees", "run-live"));
		return { finished, keep };
	},
};
