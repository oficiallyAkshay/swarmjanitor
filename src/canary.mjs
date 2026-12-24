/**
 * src/canary.mjs — the hourly self-test that proves nothing is wrongly removed. Each hour it plants three canaries in
 * `canary/` of the settings folder: a folder with unsaved work (a git repository with an uncommitted file), a folder
 * in use (a file in it held open by the engine) and a process with a live owner (a `sleep` the engine started). The
 * engine then runs the slow loop at once, with the two folders as candidates beside the real ones, so the same open
 * file and keep checks judge them. After that run each canary must still be there, and neither folder may be among
 * the items that go. One canary line goes to the log, `{ canary: { planted, survived, lost } }`, and the canaries are
 * removed.
 *
 * A lost canary is a real failure: it shows a notification and writes `halt` in the settings folder, naming the code
 * it ran on (`commit`: the engine's commit, or its version for a package install). While that file
 * is there the slow loop removes nothing and no canary is planted, across restarts, until a person looks and runs
 * `swarmjanitor resume`, or until the engine starts on new code (`retest`): then the self-test runs at once, halted or
 * not, and when every canary survives on that code the halt is lifted and the canary line names it (`cleared`, the
 * halt's text). A canary lost in that run keeps the halt.
 */

import { inPhase } from "./hourly.mjs";
import { execFileSync, spawn } from "node:child_process";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { platform } from "./platform/index.mjs";
import { isAlive } from "./proc.mjs";

export const CANARY_EVERY_MS = 60 * 60_000;
// Longer than any run; the engine ends it after the run, so it outlives the engine only if the engine dies.
const PROCESS_SECONDS = "7200";
const UNSAVED_REASON = "uncommitted or untracked files, or that could not be checked";

export const haltFile = (dir) => join(dir, "halt");
export const isHalted = (dir) => existsSync(haltFile(dir));
/** A person looked: removals may start again. */
export const resume = (dir) => rmSync(haltFile(dir), { force: true });

/** True when git sees nothing unsaved in `path`; a failed check counts as unsaved. */
function saved(path) {
	try {
		return execFileSync("git", ["--no-optional-locks", "-C", path, "status", "--porcelain", "--untracked-files=all"], { encoding: "utf8", timeout: 30_000, stdio: ["ignore", "pipe", "ignore"] }) === "";
	} catch {
		return false;
	}
}

/**
 * The canary part. `tick()` plants when an hour has passed since the last plant (`lastAt`, kept by the engine across
 * restarts) and none waits for its run, and gives true when it planted (the engine then runs the slow loop). `finder` gives the planted folders to the slow pass.
 * `afterRun(goes)` checks, logs, alerts and cleans up after a pass. `stop()` removes what is planted. With `retest` (the
 * engine runs new code) the first tick plants at once, halted or not, and a clean run of that plant lifts the halt.
 */
export function createCanary({ dir, commit = null, now = Date.now, log = () => {}, notify = platform.notify, everyMs = CANARY_EVERY_MS, lastAt = -Infinity, retest = false, phaseMs = 0 }) {
	const root = join(dir, "canary");
	let last = lastAt;
	let held = null;
	let again = retest;

	const cleanup = () => {
		if (held) {
			closeSync(held.fd);
			held.child.kill("SIGKILL");
			held = null;
		}
		rmSync(root, { recursive: true, force: true });
	};

	const plant = () => {
		cleanup();
		const at = join(root, String(now()));
		const unsaved = join(at, "unsaved");
		const inUse = join(at, "in-use");
		mkdirSync(unsaved, { recursive: true });
		mkdirSync(inUse);
		try {
			execFileSync("git", ["init", "-q", unsaved], { timeout: 30_000, stdio: "ignore" });
		} catch {}
		writeFileSync(join(unsaved, "work.txt"), "unsaved work\n");
		const fd = openSync(join(inUse, "held.txt"), "w");
		const child = spawn("/bin/sleep", [PROCESS_SECONDS], { stdio: "ignore" });
		child.on("error", () => {});
		child.unref();
		held = {
			fd,
			child,
			list: [
				{ name: "unsaved", path: unsaved },
				{ name: "in-use", path: inUse },
				{ name: "process", pid: child.pid },
			],
		};
	};

	return {
		halted: () => isHalted(dir),
		planted: () => held?.list ?? [],
		tick() {
			if (held || (!again && (isHalted(dir) || now() - last < everyMs || (Number.isFinite(last) && !inPhase(now(), phaseMs))))) return false;
			const retesting = again;
			again = false;
			last = now();
			try {
				plant();
				held.retest = retesting;
			} catch (e) {
				log({ canary: { error: String(e?.message ?? e) } });
				cleanup();
				return false;
			}
			return true;
		},
		/** The planted folders as slow-pass items: never cached, and kept only by the real checks. */
		async finder() {
			if (!held) return [];
			return held.list
				.filter((c) => c.path)
				.map((c) => ({ path: c.path, print: () => null, check: async () => (c.name === "unsaved" && !saved(c.path) ? UNSAVED_REASON : null) }));
		},
		async afterRun(goes = []) {
			if (!held) return;
			const going = new Set(goes.map((i) => i.path));
			const lost = held.list.filter((c) => (c.path ? going.has(c.path) || !existsSync(c.path) : held.child.exitCode !== null || held.child.signalCode !== null || !isAlive(c.pid))).map((c) => c.name);
			const planted = held.list.length;
			const cleared = !lost.length && held.retest && isHalted(dir) ? readFileSync(haltFile(dir), "utf8").trim() : null;
			if (cleared !== null) resume(dir);
			log({ canary: { planted, survived: planted - lost.length, lost, ...(cleared !== null && { cleared }) } });
			cleanup();
			if (!lost.length) return;
			const body = `Canary lost: ${lost.join(", ")}. Removals are stopped until you look and run swarmjanitor resume.`;
			writeFileSync(haltFile(dir), `${new Date(now()).toISOString()}${commit ? ` on ${commit}` : ""} ${body}\n`);
			await notify({ title: "Swarm Janitor", body });
		},
		stop: cleanup,
	};
}
