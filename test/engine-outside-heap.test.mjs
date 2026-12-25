// The engine holds no more memory outside its JS heap after many hours of work than after the first: the whole engine
// runs in a process of its own, with the node options `swarmjanitor run` gives it and its clocks set so that an hour
// takes 2 seconds (test/_lib/engine-cycles-child.mjs). Each round the test plants a tree of 15,000 files that may go
// and waits for the whole walk 4 seconds after the last, so the engine removes it, while each 2 seconds it also does its hourly work (the hour
// lines, the canary self-test, the send of its counts to this test's own HTTP server) and one Spotlight guard run on
// planted checkouts. The self lines give its resident memory, heap, and the memory outside the heap that node knows of
// (`externalMb`, `arrayBuffersMb`). The test fails when the resident memory outside the heap, at its lowest in the
// second after a round, has grown past the budget since before the first round or from the first round to the last,
// when a round removed nothing, or when no send or guard run came.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { ENGINE_NODE_FLAGS } from "../src/engine.mjs";

const CHILD = new URL("./_lib/engine-cycles-child.mjs", import.meta.url).pathname;
const ROUNDS = 6;
const DIRS = 150;
const FILES = 100;
// What the memory outside the heap may grow by, in MB: since before the first round, and from the first round to the last.
const GROWTH_MB = { fromStart: 8, fromFirst: 8 };

test("engine-outside-heap: six rounds of the hourly work, a guard run and a walk that removes 15,000 files leave the memory outside the heap where it was", { timeout: 400_000 }, async (t) => {
	// The checkouts the Spotlight guard finds under the test's home folder.
	for (let i = 0; i < 5; i++) mkdirSync(join(homedir(), "code", `repo-${i}`, ".git"), { recursive: true });
	let posts = 0;
	const server = createServer((req, res) => {
		req.resume().on("end", () => {
			if (req.method === "POST") posts++;
			res.end("{}");
		});
	});
	await new Promise((r) => server.listen(0, "127.0.0.1", r));
	const root = mkdtempSync(join(tmpdir(), "going-"));
	const dir = mkdtempSync(join(tmpdir(), "engine-"));
	const child = spawn(process.execPath, [...ENGINE_NODE_FLAGS, CHILD, dir, root, `http://127.0.0.1:${server.address().port}/batch/`], { env: { ...process.env, SWARMJANITOR_PROBE: join(dir, "none") }, stdio: ["ignore", "pipe", "inherit"] });
	const exited = new Promise((r) => child.on("exit", r));
	const lines = [];
	// Each reader waits for the first line from now on that `ok` accepts.
	const waiting = [];
	const next = (ok) => new Promise((done, fail) => waiting.push({ ok, done, fail }));
	const reading = (async () => {
		for await (const text of createInterface({ input: child.stdout })) {
			const o = JSON.parse(text);
			lines.push(o);
			for (const w of waiting.splice(0)) (w.ok(o) ? w.done(o) : waiting.push(w));
		}
		for (const w of waiting.splice(0)) w.fail(new Error(`the engine ended: ${JSON.stringify(lines.at(-1))}`));
	})();
	// The memory outside the heap at its lowest over the next `n` self lines: what the engine keeps, not what one read took.
	const outside = async (n = 3) => {
		let low = Infinity;
		let self;
		for (let i = 0; i < n; i++) {
			({ self } = await next((o) => o.self));
			low = Math.min(low, self.rssMb - self.heapMb);
		}
		return { low, self };
	};
	const levels = [];
	try {
		// Before the first round the engine has started, run its first canary walk, sent its start and run the guard once.
		await next((o) => o.guard === "spotlight");
		await next((o) => o.canary);
		const start = await outside();
		for (let round = 0; round < ROUNDS; round++) {
			const tree = join(root, `desk-test-${round}`);
			for (let d = 0; d < DIRS; d++) {
				mkdirSync(join(tree, `d${d}`, "deep"), { recursive: true });
				for (let f = 0; f < FILES; f++) writeFileSync(join(tree, `d${d}`, "deep", `f${f}.txt`), "x");
			}
			const hour = next((o) => o.selfHour);
			const guard = next((o) => o.guard === "spotlight");
			// A session's end walks only the sessions' folders, so the whole walk that removes the tree is the one 4 seconds after the last.
			const walk = await next((o) => o.loop === "slow" && !existsSync(tree));
			assert.ok(walk.relief?.acted >= 1 && !existsSync(tree), `round ${round} removed nothing: ${JSON.stringify(walk)}`);
			await Promise.all([hour, guard]);
			levels.push(await outside());
		}
		const { self } = levels.at(-1);
		t.diagnostic(`memory outside the heap: ${start.low} MB before the first round, then ${levels.map((l) => l.low).join(", ")} MB; last self line ${JSON.stringify(self)}; ${posts} sends`);
		assert.equal(lines.find((o) => o.stop), undefined);
		assert.deepEqual(lines.filter((o) => o.error !== undefined), []);
		assert.ok(posts >= ROUNDS, `${posts} sends reached the server`);
		assert.ok(lines.filter((o) => o.guard === "spotlight" && o.folders >= 1).length > ROUNDS, "the guard ran each round");
		assert.ok(lines.filter((o) => o.canary?.survived === 3).length > ROUNDS, "the canary self-test ran each round");
		const last = levels.at(-1).low;
		assert.ok(last - start.low <= GROWTH_MB.fromStart, `memory outside the heap grew from ${start.low} MB before the first round to ${last} MB after round ${ROUNDS}`);
		assert.ok(last - levels[0].low <= GROWTH_MB.fromFirst, `memory outside the heap grew from ${levels[0].low} MB after round 1 to ${last} MB after round ${ROUNDS}`);
		for (const part of ["externalMb", "arrayBuffersMb"]) assert.equal(typeof self[part], "number", `the self line has no ${part}: ${JSON.stringify(self)}`);
	} finally {
		child.kill("SIGTERM");
		await exited;
		await reading.catch(() => {});
		server.close();
	}
});
