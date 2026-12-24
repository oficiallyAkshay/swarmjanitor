/**
 * src/rules/closed-ticket-folders.mjs — the folders a board keeps for its tickets (its `work` folder in `boards` of
 * settings.json, one folder per ticket, named by the ticket's id). A folder whose ticket is closed may go once the
 * judge's session questions say nothing uses it and no git work in it is saved only there. A folder of an open ticket
 * stays, and so does a folder whose ticket the board does not know: it is a candidate that the owner reader keeps,
 * so the report names it. With no `work` folder set the rule finds nothing.
 */

import { lstatSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { listDirStrict } from "../walk.mjs";

const isDir = (p) => {
	try {
		const st = lstatSync(p);
		return st.isDirectory() && !st.isSymbolicLink();
	} catch {
		return false;
	}
};

export default {
	name: "closed-ticket-folders",
	about: "a board's folder for a ticket that is closed, that nothing uses and no unsaved git work sits in",
	subject: "folder",
	owner: "session",
	rebuildable: false,
	act: "remove",
	on: true,
	marks: {},
	find(ctx) {
		const found = [];
		for (const { work } of ctx.boards ?? []) {
			if (!work) continue;
			let root;
			try {
				root = realpathSync(work);
			} catch {
				continue;
			}
			for (const { name } of listDirStrict(root)) if (isDir(join(root, name))) found.push({ path: join(root, name) });
		}
		return found;
	},
	idle: () => null,
};
