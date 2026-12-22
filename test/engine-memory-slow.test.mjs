// The engine stays under its own memory mark through a slow pass shaped like the dev Mac's: the whole engine runs in a
// process of its own, with the node options `swarmjanitor run` gives it, on a planted tree of 2,000 candidates. Beside
// it are what the dev Mac holds: a cache an older engine wrote with 90,000 kept verdicts, ended headless sessions whose
// working folders are among the candidates, and 120 MB of other sessions' transcripts the owner check reads for them.
// The test fails on the engine's own stop line ("memory ... is over"), and on any reading of the engine's resident
// memory over 150 MB, read by ps 5 times a second.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS, MARKS } from "../src/engine.mjs";
import { claudeScratchName } from "../src/owners/transcripts.mjs";

const FOLDERS = 2000;
const ENDED = 200;
const TRANSCRIPTS = 40;
const TRANSCRIPT_MB = 3;
const VERDICTS = 90_000;
const CHILD = new URL("./_lib/engine-child.mjs", import.meta.url).pathname;
// Above macOS's highest process id (99998): never alive.
const GONE_PID = 100_000;

/** A cache an older engine left: one JSON object, the verdicts last, in the shapes the dev Mac's holds. */
function plantOldCache(dir, root) {
	const keeps = [{ look: "made-up-look", rule: "no-rule-folder", verdict: { keep: "changed too recently", question: 7 } }];
	const verdicts = [];
	for (let i = 0; i < VERDICTS; i++) {
		const path = JSON.stringify(join(root, "gone", `entry-${String(i).padStart(6, "0")}`));
		verdicts.push(i % 9 ? `${path}:[0,${1_800_000_000_000 + i}]` : `${path}:{"print":"1797900000000.1:1797900000000.2:${1_300_000_000 + i}","keep":"a git checkout with no remote","at":1797900000000}`);
	}
	writeFileSync(join(dir, "cache.json"), `{"format":3,"records":{},"seen":{},"short":{},"mentions":{},"keeps":${JSON.stringify(keeps)},"verdicts":{${verdicts.join(",")}}}`);
}

/** Ended headless sessions, each working in one candidate, and other sessions' transcripts naming other folders of `root`. */
function plantSessions(root) {
	const sessions = join(homedir(), ".claude/sessions");
	mkdirSync(sessions, { recursive: true });
	for (let i = 0; i < ENDED; i++) writeFileSync(join(sessions, `${GONE_PID + i}.json`), JSON.stringify({ pid: GONE_PID + i, sessionId: `ended-${i}`, cwd: join(root, `desk-test-${String(i).padStart(6, "0")}`), entrypoint: "sdk-cli" }));
	const history = join(homedir(), ".claude/projects", claudeScratchName(root));
	mkdirSync(history, { recursive: true });
	const filler = "x".repeat(400);
	for (let t = 0; t < TRANSCRIPTS; t++) {
		const lines = [];
		for (let bytes = 0, n = 0; bytes < TRANSCRIPT_MB * 1048576; n++) {
			const line = `${JSON.stringify({ type: "assistant", sessionId: `other-${t}`, text: `ran in ${join(root, `other-${t}-${n}`, "src")} ${filler}` })}\n`;
			lines.push(line);
			bytes += line.length;
		}
		writeFileSync(join(history, `other-${t}.jsonl`), lines.join(""));
	}
}

const rssMb = (pid) => {
	try {
		return Number(execFileSync("/bin/ps", ["-o", "rss=", "-p", String(pid)], { encoding: "utf8" }).trim()) / 1024;
	} catch {
		return 0;
	}
};

test("engine-memory-slow-pass: a slow pass of 2,000 candidates with the dev Mac's cache, ended sessions and transcripts stays under 150 MB", { timeout: 5 * 60_000 }, async (t) => {
	const root = mkdtempSync(join(tmpdir(), "slow-pass-"));
	for (let i = 0; i < FOLDERS; i++) mkdirSync(join(root, `desk-test-${String(i).padStart(6, "0")}`));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	plantOldCache(dir, root);
	plantSessions(root);
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	let peak = 0;
	const watch = setInterval(() => {
		peak = Math.max(peak, rssMb(child.pid));
	}, 200);
	const exited = new Promise((r) => child.on("exit", (code) => r(code)));
	const lines = [];
	try {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			if (o.stop || o.loop === "slow") break;
		}
	} finally {
		clearInterval(watch);
		child.kill("SIGTERM");
	}
	await exited;
	const walk = lines.find((o) => o.loop === "slow");
	const stop = lines.find((o) => o.stop);
	t.diagnostic(`walk: ${JSON.stringify(walk)}; peak ${Math.round(peak)} MB by ps`);
	assert.equal(stop, undefined, `the engine stopped: ${stop?.stop}`);
	assert.ok(walk.candidates >= FOLDERS, JSON.stringify(walk));
	assert.ok(walk.owners?.headless?.over > 0 || walk.owners?.headless?.notMine > 0, `the headless reader answered: ${JSON.stringify(walk.owners)}`);
	assert.ok(peak <= MARKS.selfMaxMb, `the engine's memory reached ${Math.round(peak)} MB`);
	assert.equal(MARKS.selfMaxMb, 150);
});
