import { spawnSync } from "node:child_process";
import { mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { realLook } from "../rebuildables-fixtures.mjs";

// The listed folder is a mark, set before the pair's root exists: a fixed folder in the (hermetic) temp folder.
// The real path: the rule reads it through its links (/var is a link to /private/var).
const LISTED = join(realpathSync(tmpdir()), "planted-test-folders-listed");

// A folder named for a process that is gone goes; one named for a running process (this one) stays.
export default {
	marks: { testDirs: LISTED },
	look: () => realLook(),
	plant() {
		rmSync(LISTED, { recursive: true, force: true });
		mkdirSync(LISTED);
		const gone = spawnSync("true").pid;
		const finished = join(LISTED, `${gone}-finished`);
		const keep = join(LISTED, `${process.pid}-keep`);
		for (const p of [finished, keep]) {
			mkdirSync(p);
			writeFileSync(join(p, "f"), "x");
		}
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
