import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { boardOwner } from "../../../src/owners/board.mjs";
import { workBoard } from "../plant.mjs";
import { tempLook } from "./temp-entries.mjs";

// A board with one closed ticket and one open one: the closed ticket's folder goes, the open one's stays.
let boards;

export default {
	ctx: () => ({ boards }),
	async look() {
		const owner = boardOwner({ boards });
		return { ...(await tempLook()), cwds: [], owners: [async (item) => owner(item)] };
	},
	plant(tmp) {
		const root = realpathSync(tmp);
		boards = [workBoard(root, { "ABC-1": "done", "ABC-2": "running" })];
		for (const f of ["abc-1-job", "abc2"]) {
			mkdirSync(join(root, "work", f), { recursive: true });
			writeFileSync(join(root, "work", f, "out.log"), "x");
		}
		return { finished: { path: join(root, "work", "abc-1-job") }, keep: { path: join(root, "work", "abc2") } };
	},
};
