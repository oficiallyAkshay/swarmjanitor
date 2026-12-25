// A loop that never returns is logged as hung and its flag is cleared at its deadline; the readers of the fast loop
// never wait on a program for good.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { MARKS, createEngine } from "../src/engine.mjs";
import { readLaunchdPids, readOwners, runText } from "../src/virama.mjs";

const cool = { pressure: "normal", cpuPct: 10, freePct: 50 };

/** An engine on a fake clock whose loops hang: `hang` lists the loops that never return. */
function rig({ hang = [], lastSlowAt } = {}) {
	let t = 0;
	const lines = [];
	const started = [];
	const never = () => new Promise(() => {});
	const engine = createEngine({
		now: () => t,
		sample: () => cool,
		processes: async () => [],
		lastSlowAt,
		log: (l) => lines.push(l),
		where: () => ({ stage: "relief", stageMs: 5 }),
		onFast: async ({ reason }) => {
			started.push(`fast:${reason}`);
			if (hang.includes("fast")) await never();
		},
		onSlow: async ({ reason }) => {
			started.push(`slow:${reason}`);
			if (hang.includes("slow")) await never();
			return hang.includes("clear") && reason === "every-15min" ? { after: never } : {};
		},
	});
	return {
		engine,
		lines,
		started,
		async run(seconds) {
			for (let i = 0; i < seconds; i++) {
				t += MARKS.tickMs;
				engine.tick();
				await new Promise((r) => setImmediate(r));
			}
		},
	};
}

test("hung-pass: a clear pass that never returns is logged as hung, its flag is cleared, and the next walk starts on time", async () => {
	const r = rig({ hang: ["clear"] });
	// The first walk is the 15-minute one: its pass returns and its clearing never does.
	await r.run(MARKS.slowEveryMs / 1000 + 5);
	assert.deepEqual(r.started.filter((s) => s.startsWith("slow")), ["slow:every-15min"]);
	assert.equal(r.engine.state.slowSince !== null, true, "the clearing holds the walk flag");
	await r.run(MARKS.clearDeadlineMs / 1000);
	const hung = r.lines.filter((l) => l.pass === "hung");
	assert.equal(hung.length, 1, JSON.stringify(hung));
	assert.equal(hung[0].loop, "clear");
	assert.equal(hung[0].reason, "every-15min");
	assert.ok(hung[0].ms >= MARKS.clearDeadlineMs);
	assert.deepEqual(hung[0].at, { stage: "relief", stageMs: 5 }, "the line says what the pass was in");
	assert.equal(r.engine.state.slowSince, null, "the walk flag is clear");
	// The next 15-minute walk and the hourly canary start at once, not after the engine restarts.
	const before = r.started.length;
	r.engine.runSlow("canary");
	await r.run(MARKS.slowEveryMs / 1000);
	assert.ok(r.started.slice(before).includes("slow:canary"), r.started.slice(before).join());
	assert.ok(r.started.slice(before).includes("slow:every-15min"), r.started.slice(before).join());
});

test("hung-pass: a slow pass that never returns is logged as hung at its deadline and the next walk runs", async () => {
	const r = rig({ hang: ["slow"] });
	r.engine.runSlow("disk-low");
	await r.run(MARKS.slowDeadlineMs / 1000 - 1);
	assert.equal(r.lines.filter((l) => l.pass === "hung").length, 0, "no line before the deadline");
	await r.run(1);
	assert.deepEqual(r.lines.filter((l) => l.pass === "hung").map((l) => [l.loop, l.reason]), [["slow", "disk-low"]]);
	assert.equal(r.engine.state.slowSince, null);
	r.engine.runSlow("canary");
	assert.ok(r.started.includes("slow:canary"));
});

test("hung-pass: a fast pass that never returns is logged as hung and the next fast pass starts", async () => {
	const r = rig({ hang: ["fast"] });
	await r.run(1);
	assert.deepEqual(r.started, ["fast:every-30s"]);
	await r.run(MARKS.fastDeadlineMs / 1000);
	assert.deepEqual(r.lines.filter((l) => l.pass === "hung").map((l) => [l.loop, l.reason]), [["fast", "every-30s"]]);
	// Cleared at the deadline, the next scan starts on the same tick rather than after the 30-second wait.
	assert.ok(r.started.length >= 2, r.started.join());
});

test("hung-pass: a hung run that ends late changes nothing for the run after it", async () => {
	let t = 0;
	let release;
	let runs = 0;
	const lines = [];
	const engine = createEngine({
		now: () => t,
		sample: () => cool,
		processes: async () => [],
		lastSlowAt: 0,
		log: (l) => lines.push(l),
		onSlow: () => (++runs === 1 ? new Promise((r) => (release = r)) : new Promise(() => {})),
	});
	engine.runSlow("disk-low");
	t += MARKS.slowDeadlineMs;
	engine.tick();
	engine.runSlow("canary");
	assert.equal(runs, 2);
	release({});
	await new Promise((r) => setImmediate(r));
	assert.notEqual(engine.state.slowSince, null, "the late end of the first run leaves the second run's flag set");
});

test("hung-pass: the readers end a program that never answers, and read it by a fixed path", async () => {
	await assert.rejects(runText(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], { timeout: 200 }));
	const seen = [];
	const slow = async (file, args, opts) => {
		seen.push([file, opts]);
		return runText(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], { timeout: 200 });
	};
	assert.equal(await readOwners([], null, slow), null, "a ps that hangs reads as unreadable, so nothing is ended");
	assert.equal(await readLaunchdPids(slow), null);
	if (process.platform === "darwin") assert.deepEqual(seen.map(([f]) => f), ["/bin/ps", "/bin/launchctl"]);
	assert.equal(seen[0][1].maxBuffer, 64 * 1024 * 1024);
});
