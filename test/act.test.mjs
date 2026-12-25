// Each act targets the exact item judged (src/act.mjs): a process is ended by its id and start time, a folder goes
// only while it is the folder that was judged and a fresh check still lets it go, and acts run one at a time. A
// folder's saved work is checked by its kind (src/judge.mjs workSaved) with plain git and no call to a host.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { createActs, endProcess, folderPrint, holdProcess, logAct, realAct, removeFolder, STOP_WAIT_MS } from "../src/act.mjs";
import { UNMATCHED_COPY, workSaved } from "../src/judge.mjs";
import { readProcesses } from "../src/proc.mjs";
import { createRelief } from "../src/relief.mjs";
import { git } from "./_lib/git.mjs";

const execFileP = promisify(execFile);
const scratch = (name) => mkdtempSync(join(tmpdir(), `act-${name}-`));

// ── processes ───────────────────────────────────────────────────────────────

/** A process list that holds `rows` until `gone` is set, and a fake clock that sleeping moves on. */
function world(rows) {
	const state = { t: 0, sent: [], gone: false, slept: 0 };
	return {
		state,
		processes: async () => (state.gone ? [] : rows),
		kill: (pid, sig) => state.sent.push(`${sig} ${pid}`),
		sleep: async (ms) => {
			state.t += ms;
			state.slept += ms;
		},
		now: () => state.t,
	};
}

test("act: a reused process id is never ended", async () => {
	// Judged as pid 4242 started at 1000; pid 4242 now belongs to a process started at 2000.
	const w = world([{ pid: 4242, startKey: "2000", command: "something else" }]);
	const r = await endProcess({ pid: 4242, startKey: "1000" }, w);
	assert.equal(r.ended, false);
	assert.match(r.why, /another process, or it is gone/);
	assert.deepEqual(w.state.sent, [], "no signal goes to the new owner of the id");
});

test("act: a process that stops is not force-ended; one that ignores the stop for 10 seconds is", async () => {
	assert.equal(STOP_WAIT_MS, 10_000);
	const rows = [{ pid: 77, startKey: "1000", command: "worker" }];
	const polite = world(rows);
	polite.kill = (pid, sig) => {
		polite.state.sent.push(`${sig} ${pid}`);
		polite.state.gone = true;
	};
	assert.deepEqual(await endProcess({ pid: 77, startKey: "1000" }, polite), { ended: "stopped" });
	assert.deepEqual(polite.state.sent, ["SIGTERM 77"]);

	const stubborn = world(rows);
	assert.deepEqual(await endProcess({ pid: 77, startKey: "1000" }, stubborn), { ended: "forced" });
	assert.deepEqual(stubborn.state.sent, ["SIGTERM 77", "SIGKILL 77"]);
	assert.ok(stubborn.state.t >= 10_000, `force-ended after ${stubborn.state.t} ms`);
});

test("act: an id reused during the wait is not force-ended", async () => {
	const w = world([{ pid: 78, startKey: "1000" }]);
	let polls = 0;
	w.processes = async () => (++polls < 3 ? [{ pid: 78, startKey: "1000" }] : [{ pid: 78, startKey: "9999" }]);
	assert.deepEqual(await endProcess({ pid: 78, startKey: "1000" }, w), { ended: "stopped" });
	assert.deepEqual(w.state.sent, ["SIGTERM 78"]);
});

test("act: a real process that ignores the stop is force-ended by its id and start time", async () => {
	const child = spawn(process.execPath, ["-e", "process.on('SIGTERM', () => {}); setInterval(() => {}, 1000); console.log('ready')"], { stdio: ["ignore", "pipe", "ignore"] });
	await new Promise((r) => child.stdout.once("data", r));
	const exited = new Promise((r) => child.once("exit", (code, sig) => r(sig)));
	const me = (await readProcesses()).find((p) => p.pid === child.pid);
	assert.ok(me, "the child is in the process list");
	const r = await endProcess({ pid: me.pid, startKey: me.startKey }, { processes: readProcesses, waitMs: 600, pollMs: 100 });
	assert.deepEqual(r, { ended: "forced" });
	assert.equal(await exited, "SIGKILL");
});

// ── one act at a time ───────────────────────────────────────────────────────

test("act: acts run one at a time, in order, and a failed act does not stop the next", async () => {
	const acts = createActs();
	const log = [];
	let running = 0;
	const job = (name, ms, fail = false) => async () => {
		running++;
		assert.equal(running, 1, "only one act runs");
		log.push(`start ${name}`);
		await new Promise((r) => setTimeout(r, ms));
		log.push(`end ${name}`);
		running--;
		if (fail) throw new Error(`${name} failed`);
		return name;
	};
	const results = await Promise.allSettled([acts.run(job("a", 30)), acts.run(job("b", 5, true)), acts.run(job("c", 1))]);
	assert.deepEqual(log, ["start a", "end a", "start b", "end b", "start c", "end c"]);
	assert.deepEqual(
		results.map((r) => r.value ?? r.reason.message),
		["a", "b failed", "c"],
	);
});

// ── folders: the exact item judged ──────────────────────────────────────────

test("act: a folder goes only while it is the one judged and a fresh check still lets it go", async () => {
	const root = scratch("folders");
	const make = (name) => {
		const p = join(root, name);
		mkdirSync(p);
		writeFileSync(join(p, "f"), "x");
		return p;
	};
	const goes = make("goes");
	const item = { path: goes, check: async () => null };
	assert.deepEqual(await removeFolder(item, folderPrint(goes)), { removed: true });
	assert.equal(existsSync(goes), false);

	// Replaced since it was judged: another folder now has its name.
	const swapped = make("swapped");
	const judged = folderPrint(swapped);
	rmSync(swapped, { recursive: true });
	make("swapped");
	const r1 = await removeFolder({ path: swapped, check: async () => null }, judged);
	assert.equal(r1.removed, false);
	assert.match(r1.why, /changed since it was judged/);
	assert.equal(existsSync(swapped), true);

	// The check before the act keeps it.
	const kept = make("kept");
	const r2 = await removeFolder({ path: kept, check: async () => "a git checkout with local changes" }, folderPrint(kept));
	assert.deepEqual(r2, { removed: false, why: "a git checkout with local changes" });
	assert.equal(existsSync(kept), true);
});

test("act-verdict-check: the fresh check may give the judge's whole verdict: a keep in it keeps, an empty one lets go", async () => {
	const root = scratch("verdicts");
	const kept = join(root, "kept");
	const goes = join(root, "goes");
	for (const p of [kept, goes]) mkdirSync(p);
	assert.deepEqual(await removeFolder({ path: kept, check: async () => ({ keep: "a process is inside", question: 3 }) }, folderPrint(kept)), { removed: false, why: "a process is inside" });
	assert.deepEqual(await removeFolder({ path: goes, check: async () => ({ remove: "its owner is gone" }) }, folderPrint(goes)), { removed: true });
	assert.equal(existsSync(goes), false);
});

// ── pause, slow, lower, resume ──────────────────────────────────────────────

test("act-hold: pause, slow, lower and resume reach the process only while its id is the one judged", async () => {
	const rows = [{ pid: 4242, startKey: "1000" }];
	const calls = [];
	const deps = { processes: async () => rows, kill: (p, s) => calls.push(`${s} ${p}`), priority: async (p, how) => calls.push(`${how} ${p}`), alive: () => true };
	for (const how of ["pause", "slow", "lower"]) assert.deepEqual(await holdProcess({ pid: 4242, startKey: "1000" }, how, deps), { held: true });
	assert.deepEqual(await holdProcess({ pid: 4242, startKey: "1000", was: ["pause", "slow"] }, "resume", deps), { held: true });
	assert.deepEqual(calls, ["SIGSTOP 4242", "background 4242", "lowest 4242", "SIGCONT 4242", "normal 4242"]);
	// The id now belongs to another process: nothing is sent.
	const r = await holdProcess({ pid: 4242, startKey: "999" }, "pause", deps);
	assert.equal(r.held, false);
	assert.equal(calls.length, 5);
});

test("act-hold-exited: a process that has exited is refused without reading the process list", async () => {
	let lists = 0;
	const r = await holdProcess({ pid: 4242, startKey: "1000" }, "slow", { processes: async () => (lists++, [{ pid: 4242, startKey: "1000" }]), priority: async () => assert.fail("no call"), alive: () => false });
	assert.deepEqual([r, lists], [{ held: false, why: "its id now belongs to another process, or it is gone" }, 0]);
});

test("act-hold-real: a real process is paused, then resumed, by the engine's act", async () => {
	const child = spawn("/bin/sleep", ["30"], { stdio: "ignore" });
	try {
		const me = async () => (await readProcesses()).find((p) => p.pid === child.pid);
		let last = "";
		const refresh = async () => (last = (await me())?.stat ?? "");
		const state = () => last;
		const proc = await me();
		assert.deepEqual(await holdProcess(proc, "pause", { processes: readProcesses }), { held: true });
		for (let i = 0; i < 40 && !state().startsWith("T"); i++) { await new Promise((r) => setTimeout(r, 50)); await refresh(); }
		assert.ok(state().startsWith("T"), state());
		assert.deepEqual(await holdProcess({ ...proc, was: ["pause"] }, "resume", { processes: readProcesses }), { held: true });
		for (let i = 0; i < 40 && state().startsWith("T"); i++) { await new Promise((r) => setTimeout(r, 50)); await refresh(); }
		assert.ok(!state().startsWith("T"), state());
		// Slowed and given normal priority again through the system's own call: each call succeeds.
		assert.deepEqual(await holdProcess(proc, "slow", { processes: readProcesses }), { held: true });
		assert.deepEqual(await holdProcess({ ...proc, was: ["slow"] }, "resume", { processes: readProcesses }), { held: true });
	} finally {
		child.kill("SIGKILL");
	}
});

test("act-hold-gone: a process that exits between the list read and the call is gone, not a relief error", async () => {
	// The list still shows the process, but it has exited: the system's priority call says "No such process".
	const child = spawn("/bin/sleep", ["30"], { stdio: "ignore" });
	const proc = await (async () => {
		for (let i = 0; i < 40; i++) {
			const p = (await readProcesses()).find((q) => q.pid === child.pid);
			if (p) return p;
			await new Promise((r) => setTimeout(r, 50));
		}
		return null;
	})();
	assert.ok(proc);
	const stale = [proc];
	child.kill("SIGKILL");
	await new Promise((r) => child.once("exit", r));
	// It still reads as alive when the check before the list ran: the call is what finds it gone.
	const alive = () => true;
	for (const how of ["slow", "lower", "pause"]) assert.deepEqual(await holdProcess(proc, how, { processes: async () => stale, alive }), { held: false, why: "it is gone" }, how);
	assert.deepEqual(await holdProcess({ ...proc, was: ["slow"] }, "resume", { processes: async () => stale, alive }), { held: false, why: "it is gone" });
	// Any other failure of the call still throws.
	const failing = { processes: async () => stale, alive, priority: async () => Promise.reject(Object.assign(new Error("Command failed"), { code: 1 })) };
	await assert.rejects(holdProcess(proc, "slow", failing), /Command failed/);
});

test("act-hold-gone-relief: relief logs no error class when the slowed process is already gone", async () => {
	const child = spawn("/bin/sleep", ["30"], { stdio: "ignore" });
	let proc = null;
	for (let i = 0; i < 40 && !proc; i++) {
		proc = (await readProcesses()).find((q) => q.pid === child.pid) ?? null;
		if (!proc) await new Promise((r) => setTimeout(r, 50));
	}
	assert.ok(proc);
	child.kill("SIGKILL");
	await new Promise((r) => child.once("exit", r));
	const logs = [];
	const relief = createRelief({ log: (l) => logs.push(l), act: async (item) => {
			const r = await holdProcess(item, item.act, { processes: async () => [proc] });
			return r.held ? { slowed: true } : {};
		},
	});
	const out = await relief.run([{ ...proc, act: "slow", waste: true }], { pressed: () => true });
	assert.equal(out.acted, 0);
	assert.deepEqual(logs.filter((l) => l.class), []);
});

// ── the engine's act ────────────────────────────────────────────────────────

test("act-real: the engine's act runs each item through one queue, logs each act, and gives relief what took", async () => {
	const root = scratch("real");
	const folder = join(root, "old");
	mkdirSync(folder);
	const records = [];
	const sent = [];
	const rows = [{ pid: 77, startKey: "1000", command: "/usr/bin/demo", rssKb: 20_480 }];
	const act = realAct({ report: { act: (r) => records.push(r) }, processes: async () => (sent.length ? [] : rows), kill: (p, s) => sent.push(`${s} ${p}`), sleep: async () => {}, priority: async () => {}, size: async () => 4096, footprint: async () => "PID COMMAND MEM\n77 demo 20M\n" });
	const item = { path: folder, check: async () => ({}) };
	const results = await Promise.all([
		act({ path: folder, rule: "old-folders", verdict: { remove: "it is old" }, item, judged: folderPrint(folder), act: "remove" }),
		act({ ...rows[0], rule: "leftovers", remove: "its owner is gone", act: "end" }),
		act({ ...rows[0], act: "name" }),
		act({ pid: 5, startKey: "1", act: "pause", pause: "CPU is hot" }),
	]);
	// A removal gives relief the bytes it freed, so a folder made again empty is told from one that grew back.
	assert.deepEqual(results, [{ removed: true, bytes: 4096 }, { ended: true }, {}, {}]);
	assert.equal(existsSync(folder), false);
	assert.deepEqual(sent, ["SIGTERM 77"]);
	assert.deepEqual(
		records.map((r) => [r.act, r.subject, r.rule, r.done, r.freedBytes ?? r.freedMb ?? r.refused]),
		[
			["remove", "folder", "old-folders", true, 4096],
			["end", "process", "leftovers", true, 20],
			["pause", "process", "heat", false, "its id now belongs to another process, or it is gone"],
		],
	);
});

test("act-many: many folder removals are one act: one delete for all, one write of their act lines, each check kept", async () => {
	const root = scratch("many");
	const folders = ["a", "b", "kept", "stuck"].map((n) => join(root, n));
	for (const f of folders) mkdirSync(f);
	const deletes = [];
	const alone = [];
	const writes = [];
	const report = { act: () => assert.fail("one line each"), acts: (records) => writes.push(records) };
	// The real rm for all, but "stuck" it cannot delete: that one is deleted alone, as removeTree would.
	const removeMany = async (paths) => {
		deletes.push(paths.map((p) => p.slice(root.length + 1)));
		for (const p of paths) if (!p.endsWith("stuck")) rmSync(p, { recursive: true });
		return paths.filter((p) => p.endsWith("stuck"));
	};
	const remove = async (p) => {
		alone.push(p.slice(root.length + 1));
		rmSync(p, { recursive: true });
	};
	const act = realAct({ report, removeMany, remove, size: async () => 10 });
	const item = (f) => ({ path: f, rule: "old", verdict: { remove: "old" }, item: { path: f, check: async () => (f.endsWith("kept") ? "work not saved" : {}) }, judged: folderPrint(f) });
	const results = await act.many(folders.map(item));
	assert.deepEqual(results, [{ removed: true, bytes: 10 }, { removed: true, bytes: 10 }, {}, { removed: true, bytes: 10 }]);
	assert.deepEqual(deletes, [["a", "b", "stuck"]]);
	assert.deepEqual(alone, ["stuck"]);
	assert.deepEqual(folders.map(existsSync), [false, false, true, false]);
	assert.equal(writes.length, 1);
	assert.deepEqual(writes[0].map((r) => [r.target.slice(root.length + 1), r.done, r.refused ?? r.freedBytes]), [["a", true, 10], ["b", true, 10], ["kept", false, "work not saved"], ["stuck", true, 10]]);

	// A folder changed after its own check, by a later one, stays; one whose delete alone fails gives its error.
	const [c, d] = ["c", "d"].map((n) => join(root, n));
	for (const f of [c, d]) mkdirSync(f);
	const changes = { path: c, rule: "old", item: { path: c, check: async () => ({}) }, judged: folderPrint(c) };
	const touches = { path: d, rule: "old", item: { path: d, check: async () => (writeFileSync(join(c, "new"), ""), {}) }, judged: folderPrint(d) };
	const failing = realAct({ report, removeMany: async (paths) => paths, remove: async () => { throw new Error("rm failed"); }, size: async () => 1 });
	const [kept, broke] = await failing.many([changes, touches]);
	assert.deepEqual(kept, { changed: true });
	assert.equal(broke.error.message, "rm failed");
	assert.equal(writes.at(-1)[0].refused, "it changed while it was checked");
});

test("act-many-relief: relief hands its folder removals to the batch act, a hundred at a time, and a failed delete is a relief error", async () => {
	const calls = [];
	const lines = [];
	const actMany = async (items) => {
		calls.push(items.length);
		return items.map((it) => (it.path === "/x/9" ? { error: Object.assign(new Error("denied"), { code: "EACCES" }) } : { removed: true }));
	};
	const relief = createRelief({ log: (o) => lines.push(o), act: async () => assert.fail("no single act"), actMany });
	const goes = Array.from({ length: 150 }, (_, i) => ({ path: `/x/${i}`, verdict: { remove: "old", bytes: 1000 - i } }));
	const done = await relief.run(goes);
	assert.deepEqual(calls, [100, 50]);
	assert.equal(done.acted, 149);
	assert.deepEqual(lines.map((l) => [l.relief, l.name, l.error]), [["remove", "/x/9", "denied"]]);
	// A batch act that throws fails each of its folders as a single act's throw does.
	const thrown = createRelief({ log: (o) => lines.push(o), act: async () => ({}), actMany: async () => { throw new Error("queue broke"); } });
	assert.equal((await thrown.run(goes.slice(0, 2))).acted, 0);
	assert.equal(lines.filter((l) => l.error === "queue broke").length, 2);
});

// ── saved work, by kind, with plain git ─────────────────────────────────────

/** A bare remote at a local path, a clone of it with one pushed commit. */
function pushedClone(name) {
	const root = scratch(name);
	const remote = join(root, "remote.git");
	git(root, "init", "-q", "--bare", "-b", "main", remote);
	const clone = join(root, "clone");
	git(root, "clone", "-q", remote, clone);
	writeFileSync(join(clone, "a.txt"), "one\n");
	git(clone, "add", "a.txt");
	git(clone, "commit", "-q", "-m", "one");
	git(clone, "push", "-q", "origin", "HEAD:main");
	return { root, remote, clone };
}

/** git, with every subcommand recorded: no call may reach a host. */
function recordingGit() {
	const calls = [];
	const run = (cmd, args, opts) => {
		calls.push(args.filter((a) => !a.startsWith("-") && !a.includes("=") && !a.startsWith("/")).join(" "));
		return execFileP(cmd, args, opts);
	};
	return { run, calls, network: () => calls.filter((c) => /\b(ls-remote|fetch|pull|push|remote update)\b/.test(c)) };
}

test("act: a checkout whose every commit is on its remote is saved; one with an unpushed commit is not", async () => {
	const { clone } = pushedClone("unpushed");
	const g = recordingGit();
	assert.equal(await workSaved({ path: clone, execImpl: g.run }), null);
	writeFileSync(join(clone, "a.txt"), "two\n");
	git(clone, "commit", "-q", "-am", "two");
	assert.match(await workSaved({ path: clone, execImpl: g.run }), /commits no remote that still exists holds/);
	assert.deepEqual(g.network(), [], "no call to a host");
});

test("act: a checkout with uncommitted work is not saved", async () => {
	const { clone } = pushedClone("dirty");
	writeFileSync(join(clone, "new.txt"), "x");
	assert.equal(await workSaved({ path: clone }), "a git checkout with local changes");
});

test("act: a checkout whose remote is gone is not saved", async () => {
	const { clone, remote } = pushedClone("gone");
	rmSync(remote, { recursive: true });
	// Its tracking branch still names the pushed commit, but the remote that held it no longer exists.
	assert.match(await workSaved({ path: clone }), /commits no remote that still exists holds/);
});

test("act: a host remote is read from its last fetch, never asked", async () => {
	const { clone } = pushedClone("host");
	git(clone, "remote", "set-url", "origin", "https://git.example.invalid/team/app.git");
	const g = recordingGit();
	assert.equal(await workSaved({ path: clone, execImpl: g.run }), null, "the tracking branch holds every commit");
	assert.deepEqual(g.network(), [], "no call to the host");
	// A host remote with no tracking branch left (pruned, or never fetched) holds nothing.
	git(clone, "update-ref", "-d", "refs/remotes/origin/main");
	assert.match(await workSaved({ path: clone, execImpl: g.run }), /commits no remote that still exists holds/);
});

test("act: a plain copy that matches a pushed commit is saved; one that does not is not", async () => {
	const { root, clone } = pushedClone("copy");
	const copy = join(root, "copy");
	cpSync(clone, copy, { recursive: true, filter: (src) => !src.endsWith("/.git") });
	const repo = { realRepo: clone };
	const it = { path: copy, repo };
	assert.equal(await workSaved(it), null);
	assert.match(it.found.commit, /^[0-9a-f]{40}$/);
	writeFileSync(join(copy, "a.txt"), "edited\n");
	assert.equal(await workSaved({ path: copy, repo }), UNMATCHED_COPY);
});

test("act-check-throws: a fresh check that throws keeps the folder with a plain reason, never the error text", async () => {
	const kept = mkdtempSync(join(tmpdir(), "act-throws-"));
	const r = await removeFolder({ path: kept, check: async () => { undefined.split(" "); } }, folderPrint(kept));
	assert.equal(r.removed, false);
	assert.match(r.why, /^kept: the check could not finish/);
	assert.doesNotMatch(r.why, /split|undefined/);
});

test("act-cpu: an end and a pause line hold freedCpuPct, null when the process has no reading", async () => {
	const records = [];
	const rows = [{ pid: 91, startKey: "1", command: "/usr/bin/hot", cpu: 87.5, rssKb: 1024 }, { pid: 92, startKey: "2", command: "/usr/bin/cold", rssKb: 1024 }];
	let gone = false;
	const act = realAct({ report: { act: (r) => records.push(r) }, processes: async () => (gone ? [] : rows), kill: () => { gone = true; }, alive: () => true, sleep: async () => {}, priority: async () => {} });
	await act({ ...rows[0], rule: "leftovers", act: "end" });
	gone = false;
	await act({ ...rows[1], rule: "heat", act: "pause" });
	assert.deepEqual(records.map((r) => [r.act, r.done, r.freedCpuPct]), [["end", true, 87.5], ["pause", true, null]]);
});

test("a folder that is already gone is gone, not a failed removal; one that changed says so", async () => {
	const root = mkdtempSync(join(tmpdir(), "act-gone-"));
	const p = join(root, "lock");
	mkdirSync(p);
	const judged = folderPrint(p);
	rmSync(p, { recursive: true });
	const gone = await removeFolder({ path: p, check: async () => null }, judged);
	assert.deepEqual(gone, { removed: false, gone: true, why: "it is already gone" });
	const lines = [];
	const rec = await logAct({ act: "remove", item: { path: p, check: async () => null }, judged, rule: "temp-entries", why: "w" }, { report: { act: (r) => lines.push(r) } });
	assert.equal(rec.gone, true);
	assert.equal("refused" in rec, false);
	mkdirSync(p);
	writeFileSync(join(p, "f"), "x");
	const changed = await removeFolder({ path: p, check: async () => null }, judged);
	assert.equal(changed.changed, true);
	rmSync(root, { recursive: true });
});

test("clone-folder: a folder of cloned files counts the rise in free disk, never more than its listed size", async () => {
	const { mkdtempSync, mkdirSync, writeFileSync, rmSync } = await import("node:fs");
	const { tmpdir } = await import("node:os");
	const { join } = await import("node:path");
	const root = mkdtempSync(join(tmpdir(), "clone-act-"));
	const dir = join(root, "X", "com.google.Chrome.code_sign_clone");
	mkdirSync(dir, { recursive: true });
	writeFileSync(join(dir, "f"), "x");
	const acts = [];
	const free = [100, 100 + 3];
	await logAct({ act: "remove", item: { path: dir, check: async () => ({}) }, judged: folderPrint(dir), rule: "r", why: "w" }, { report: { act: (r) => acts.push(r) }, remove: async (p) => rmSync(p, { recursive: true }), size: async () => 50, freeBytes: () => free.shift(), settleMs: 0 });
	assert.equal(acts[0].freedBytes, 3);
	assert.equal(acts[0].listedBytes, 50);
	rmSync(root, { recursive: true, force: true });
});
