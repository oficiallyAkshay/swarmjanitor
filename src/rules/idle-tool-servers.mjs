/**
 * src/rules/idle-tool-servers.mjs — a tool server copy that never connected. An agent session starts its own copy of
 * each tool server, so a program in many copies that never connected holds memory and does nothing. A copy is idle
 * when it is over 10 minutes old and nothing in its tree ever connected, while another copy of the same command line
 * did: a program with no connected copy may do all its work through its session, so none of its copies counts.
 * The rule goes only while the Mac is hot on CPU or memory. While memory is hot it also reaches the copies under an
 * open Claude session (`inSessions`), which the protected list guards otherwise: the session starts a copy again
 * when it needs one, so they go as rebuildable things, largest first, until memory is cool.
 */

import { childMap, subtree } from "../proc.mjs";
import { anyHot, connected, listsOf, neverEndAny, neverEndReason, readOpenFiles, sameProcess, toolServers } from "../virama.mjs";

export default {
	name: "idle-tool-servers",
	about: "a tool server copy an agent session started, over 10 minutes old, that never connected while another copy with the same command line did",
	subject: "process",
	owner: "none",
	rebuildable: false,
	// Its copies are an open session's spare parts: while memory is hot they go under it too, as rebuildable things.
	inSessions: true,
	act: "end",
	on: true,
	marks: { idleMinutes: 10, neverTouch: "" },
	async find(ctx, marks) {
		if (!anyHot(ctx)) return [];
		const now = ctx.now ?? Date.now();
		const procs = ctx.processes;
		const kids = childMap(procs);
		const groups = new Map();
		for (const s of toolServers(procs)) {
			const tree = subtree(s.proc, kids).filter((p) => !p.stat.startsWith("Z"));
			if (!groups.has(s.proc.command)) groups.set(s.proc.command, []);
			groups.get(s.proc.command).push({ ...s, tree });
		}
		const old = (s) => now - s.proc.started >= marks.idleMinutes * 60_000;
		const dups = [...groups.values()].filter((copies) => copies.length > 1 && copies.some(old));
		if (dups.length === 0) return [];
		const files = await (ctx.openFiles ?? readOpenFiles)([...new Set(dups.flat().flatMap((s) => [...s.tree, ...s.chain].map((p) => p.pid)))]);
		// An unreadable state is no proof.
		if (!files) return [];
		const lists = listsOf(marks);
		const used = (s) => s.tree.some((p) => connected({ proc: p, chain: [...s.tree, ...s.chain] }, files));
		// The session itself is not looked at: it is often on the never-touch list, and it is never signalled.
		const kept = (s) => neverEndAny([...s.tree, ...s.chain.slice(0, -1)], lists) !== null;
		return dups
			.filter((copies) => copies.some(used))
			.flat()
			.filter((s) => old(s) && s.tree.every((p) => files.has(p.pid)) && !used(s) && !kept(s))
			.flatMap((s) => s.tree.map((p) => ({ ...p, copyPid: s.proc.pid })));
	},
	checks: [
		({ pid, startKey, look }) => (sameProcess(look.procs, { pid, startKey }) ? null : "the process is gone"),
		(it) => {
			const why = neverEndReason(it, listsOf(it.marks));
			return why && `never ended: ${why}`;
		},
	],
	idle({ started, now }, { idleMinutes }) {
		return now - started >= idleMinutes * 60_000 ? null : `started less than ${idleMinutes} minutes ago`;
	},
};
