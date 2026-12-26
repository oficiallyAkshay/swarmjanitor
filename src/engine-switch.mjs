/**
 * src/engine-switch.mjs — the `engine` setting: which engine cleans, "node" or "rust" (default "node").
 *
 * Every release ships both engines. Both read `engine` in `settings.json` again at the moment of each act, under one
 * lease (`act.lease` in the settings folder, made with an exclusive create and holding the process id of its holder),
 * and act only when the setting names them. The switch writes the setting under the same lease, so it waits for the act
 * in progress, and once it returns the other engine starts no act. Two acts never overlap, also during a switch. The
 * switch changes no other key of `settings.json` and touches no log, no day record and no alert hour.
 * The Rust engine (rust/src/engineswitch.rs) follows the same lease and the same file.
 */

import { closeSync, mkdirSync, openSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { isAlive } from "./proc.mjs";
import { settingsFile } from "./settings.mjs";

export const ENGINES = ["node", "rust"];
export const LEASE_FILE = "act.lease";
/** A lease older than this is stale, whatever process id it holds (the id may have been given to another process). */
export const LEASE_STALE_MS = 5 * 60_000;
const LEASE_WAIT_MS = 30_000;
const LEASE_POLL_MS = 25;

/** The engine named in `settings.json` of `dir`: "rust" only when it says so exactly; a missing or unreadable file, or any other value, is "node". */
export function readEngine(dir) {
	try {
		return JSON.parse(readFileSync(settingsFile(dir), "utf8"))?.engine === "rust" ? "rust" : "node";
	} catch {
		return "node";
	}
}

const leaseFile = (dir) => join(dir, LEASE_FILE);

function takeLease(dir) {
	try {
		const fd = openSync(leaseFile(dir), "wx");
		writeFileSync(fd, `${process.pid}\n`);
		closeSync(fd);
		return true;
	} catch (e) {
		if (e.code !== "EEXIST") throw e;
	}
	// A lease whose holder is gone, or that is too old to be one act, is dropped.
	try {
		const holder = Number.parseInt(readFileSync(leaseFile(dir), "utf8"), 10);
		const old = Date.now() - statSync(leaseFile(dir)).mtimeMs > LEASE_STALE_MS;
		if (old || !Number.isInteger(holder) || (holder !== process.pid && !isAlive(holder))) unlinkSync(leaseFile(dir));
	} catch {}
	return false;
}

/**
 * Runs `fn` under the lease when `settings.json` of `dir` names `engine` now (`null` asks for no such check). Gives `fn`'s result, or
 * `{ refused: true, why }` when the setting names the other engine or the lease stays held for `waitMs`.
 */
export async function withEngineLease(dir, engine, fn, { waitMs = LEASE_WAIT_MS, sleep = (ms) => new Promise((r) => setTimeout(r, ms)) } = {}) {
	mkdirSync(dir, { recursive: true });
	let waited = 0;
	while (!takeLease(dir)) {
		if (waited >= waitMs) return { refused: true, why: "another act holds the lease" };
		await sleep(LEASE_POLL_MS);
		waited += LEASE_POLL_MS;
	}
	try {
		const named = readEngine(dir);
		if (engine !== null && named !== engine) return { refused: true, why: `the engine setting names ${named}, not ${engine}` };
		return await fn();
	} finally {
		try {
			unlinkSync(leaseFile(dir));
		} catch {}
	}
}

/**
 * Sets `engine` to `name` in `settings.json` of `dir`, keeping every other key, under the lease (so no act is in
 * progress when it takes effect). Gives `{ engine, changed }`; throws for a name that is not an engine or a settings
 * file that is not JSON (it is never overwritten).
 */
export async function setEngine(dir, name, opts) {
	if (!ENGINES.includes(name)) throw new Error(`engine takes ${ENGINES.join(" or ")}`);
	const file = settingsFile(dir);
	const done = await withEngineLease(dir, null, () => {
		let parsed = {};
		try {
			parsed = JSON.parse(readFileSync(file, "utf8"));
		} catch (e) {
			if (e.code !== "ENOENT") throw new Error("settings.json is not JSON: it is left as it is");
		}
		if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("settings.json is not an object: it is left as it is");
		const before = parsed.engine === "rust" ? "rust" : "node";
		const tmp = `${file}.tmp-${process.pid}`;
		writeFileSync(tmp, `${JSON.stringify({ ...parsed, engine: name }, null, "\t")}\n`);
		renameSync(tmp, file);
		return { engine: name, changed: before !== name };
	}, opts);
	if (done.refused) throw new Error(done.why);
	return done;
}
