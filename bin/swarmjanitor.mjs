#!/usr/bin/env node
// The swarmjanitor command. The engine is not built yet: the command prints its version, and on a system with no
// platform part it prints the refusal and exits 78, as every later command will.

import { readFileSync } from "node:fs";
import { refusal } from "../src/platform/index.mjs";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const no = refusal();
if (no) {
	process.stderr.write(`${no.line}\n`);
	process.exitCode = no.code;
} else {
	process.stdout.write(`swarmjanitor ${version}\n`);
}
