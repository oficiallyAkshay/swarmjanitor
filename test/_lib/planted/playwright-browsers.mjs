import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { realLook } from "../rebuildables-fixtures.mjs";

// A build no installed playwright names goes; the build one names stays.
let playwrightRoot;

export default {
	ctx: () => ({ playwrightRoot }),
	look: () => realLook(),
	plant(root) {
		// The real path: the rule reads it through its links (/var is a link to /private/var).
		playwrightRoot = join(realpathSync(root), "ms-playwright");
		const core = join(root, "core");
		mkdirSync(core);
		writeFileSync(join(core, "browsers.json"), JSON.stringify({ browsers: [{ name: "chromium", revision: "1200" }] }));
		mkdirSync(join(playwrightRoot, ".links"), { recursive: true });
		writeFileSync(join(playwrightRoot, ".links", "x"), core);
		for (const n of ["chromium-1100", "chromium-1200"]) {
			mkdirSync(join(playwrightRoot, n));
			writeFileSync(join(playwrightRoot, n, "f"), "x".repeat(1024));
		}
		return { finished: { path: join(playwrightRoot, "chromium-1100") }, keep: { path: join(playwrightRoot, "chromium-1200") } };
	},
};
