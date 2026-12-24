/**
 * src/rules/test-folders.mjs — a `<pid>-<name>` folder directly inside a listed test folder, once that process is gone
 * and no file is open inside. Nothing is listed by default, so nothing is read. A link is never followed.
 */

import { readdirSync } from "node:fs";
import { join } from "node:path";
import { JUDGE_CHECKS } from "../judge.mjs";
import { isAlive } from "../proc.mjs";
import { fromLook, listed, notPlainFolder, realListed } from "../rebuildables.mjs";
import { ruleFacts } from "../facts.mjs";

// The judge's check reads `pid`; the candidate keeps it as `testPid` so it is not taken for a process.
const asPid = (it) => {
	it.pid = it.testPid;
	return null;
};

export default {
	...ruleFacts("test-folders"),
	find(ctx, { testDirs }) {
		const alive = ctx.alive ?? isAlive;
		const out = [];
		for (const dir of realListed(listed(testDirs))) {
			for (const ent of readdirSync(dir, { withFileTypes: true })) {
				const m = /^(\d+)-./.exec(ent.name);
				if (m) out.push({ path: join(dir, ent.name), testPid: Number(m[1]), alive });
			}
		}
		return out;
	},
	checks: [fromLook, notPlainFolder, asPid, ...JUDGE_CHECKS.testFolder],
	idle: () => null,
};
