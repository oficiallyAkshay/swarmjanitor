#!/usr/bin/env node
/**
 * ops/transcriptloop.mjs — the Node side of `lookreads transcriptloop` (docs/rust.md, "The event-fed transcript loop
 * turn on a Mac"). Trial program, not part of the engine.
 *
 *   node ops/transcriptloop.mjs gen <root> <n>         the made-up tree `lookreads gensessions` makes (history only)
 *   node ops/transcriptloop.mjs run <root> <turns> [all|named]
 *
 * Each turn five transcripts gain one line, then the sessions are asked through `shortScratchesOf`. Node has no
 * event stream: `all` (the engine's way) asks every session each turn, `named` asks only the five that wrote, which
 * is what the Rust turn does. Prints the CPU (user plus system, `process.cpuUsage`) of the first turn and of each
 * later turn.
 */
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { claudeScratchName, shortScratchesOf } from "../src/owners/transcripts.mjs";

const [, , mode, root, count, how = "all"] = process.argv;
const n = Number(count);
const cwdOf = (i) => `/scratch/work/item-${i}`;
const dirOf = (i) => `${root}/history/${claudeScratchName(cwdOf(i))}`;

if (mode === "gen") {
	for (let i = 0; i < n; i++) {
		const cli = `cli-${String(i).padStart(6, "0")}`;
		mkdirSync(dirOf(i), { recursive: true });
		const text = `{"sessionId":"${cli}","scratchpadDirectory":"/tmp/s/${1000 + i}/scratchpad"}\n`.repeat(20);
		writeFileSync(`${dirOf(i)}/${cli}.jsonl`, text);
		writeFileSync(`${dirOf(i)}/h-${String(i).padStart(6, "0")}.jsonl`, text);
	}
	console.log(`gen ${n}`);
} else if (mode === "run") {
	const sessions = Number(process.env.SESSIONS ?? 500);
	const ctx = { historyDir: `${root}/history`, cache: { data: { short: {} } } };
	ctx.once = ctx;
	const cpu = () => {
		const u = process.cpuUsage();
		return (u.user + u.system) / 1000;
	};
	const start = cpu();
	let first = 0;
	let answered = 0;
	for (let turn = 0; turn < n; turn++) {
		const named = [];
		for (let k = 0; k < 5; k++) {
			const i = (turn * 5 + k) % sessions;
			named.push(i);
			if (turn > 0) appendFileSync(`${dirOf(i)}/cli-${String(i).padStart(6, "0")}.jsonl`, `{"sessionId":"cli-${String(i).padStart(6, "0")}","turn":${turn}}\n`);
		}
		// A new look: the listing of the history folder is made again (the engine's `once` object is new for each look).
		ctx.once = {};
		const asked = turn === 0 || how === "all" ? Array.from({ length: sessions }, (_, i) => i) : named;
		for (const i of asked) {
			const { own, all } = shortScratchesOf(ctx, `cli-${String(i).padStart(6, "0")}`, [cwdOf(i)]);
			answered += (own ? 1 : 0) + all.length;
		}
		if (turn === 0) first = cpu() - start;
	}
	const later = n > 1 ? (cpu() - start - first) / (n - 1) : 0;
	console.log(`transcriptloop-node ${how} sessions ${sessions} turns ${n} answered ${answered} first_turn_cpu_ms ${first.toFixed(2)} later_turn_cpu_ms ${later.toFixed(3)} total_cpu_ms ${(cpu()).toFixed(1)}`);
} else {
	console.error("usage: transcriptloop.mjs gen <root> <n> | run <root> <turns> [all|named]");
	process.exit(2);
}
