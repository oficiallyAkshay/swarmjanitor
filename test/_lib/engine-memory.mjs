// Shared by the engine-memory tests: each of them runs the whole engine in a process of its own.
import { execFile, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { ENGINE_NODE_FLAGS } from "../../src/engine.mjs";

export const CHILD = new URL("./engine-child.mjs", import.meta.url).pathname;
// The engine with a 12 MB cache must start and walk well under its 150 MB mark: at the mark it stops itself.
export const BUDGET_MB = 120;
export const GOING = 3000;

/** Runs the engine on `folders` planted folders that all may go until `done(line)`, then stops it. Gives its log lines, the folders' root and its peak resident memory in MB. */
export async function goingWalk(folders, done) {
	const root = mkdtempSync(join(tmpdir(), "going-"));
	for (let i = 0; i < folders; i++) mkdirSync(join(root, `desk-test-${String(i).padStart(6, "0")}`));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, "", "gone"], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	let peak = 0;
	const watch = setInterval(() => execFile("/bin/ps", ["-o", "rss=", "-p", String(child.pid)], (_, out) => (peak = Math.max(peak, Number.parseInt(out, 10) / 1024 || 0))), 200);
	const exited = new Promise((r) => child.on("exit", r));
	const lines = [];
	let asked = false;
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			// A stopped engine still writes its walk's line: the read ends with the walk, or with the engine.
			if (o.loop === "slow") break;
			// One signal: a second one would end the engine before it wrote that line.
			if (!asked && (asked = done(o))) child.kill("SIGTERM");
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	await exited;
	return { lines, root, peak };
}
