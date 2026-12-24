import { realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { board } from "../plant.mjs";
import { boardOwner } from "../../../src/owners/board.mjs";
import { tempLook } from "./temp-entries.mjs";

// A board with one run over and one live: the finished run's folder goes, the live run's folder stays.
let boards;

export default {
	ctx: () => ({ boards }),
	async look() {
		const owner = boardOwner({ boards });
		return { ...(await tempLook()), cwds: [], owners: [async (item) => owner(item)] };
	},
	plant(tmp) {
		const root = realpathSync(tmp);
		boards = [board(root, { "run-done": "done", "run-live": "running" })];
		for (const run of ["run-done", "run-live"]) writeFileSync(join(root, "worktrees", run, "out.log"), "x");
		return { finished: { path: join(root, "worktrees", "run-done") }, keep: { path: join(root, "worktrees", "run-live") } };
	},
};
