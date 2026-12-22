/**
 * src/rules/quiet-headless-job.mjs — a headless agent job (a session a program started, by its session file) that
 * wrote no output to its transcript for `quietMinutes` and runs for no live board run. A board run that is live
 * keeps its job however quiet it is; with no board set, no job is known to be free of one, so every job is kept.
 */

import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { boardOwner } from "../owners/board.mjs";
import { claudeScratchName } from "../owners/transcripts.mjs";
import { platform } from "../platform/index.mjs";

const mtime = (p) => statSync(p, { throwIfNoEntry: false })?.mtimeMs ?? 0;

/** The headless sessions in `dir` by their process id: `{ id, cwd }`. A file that cannot be read is skipped. */
export function headlessJobs(dir) {
	const out = new Map();
	let names = [];
	try {
		names = readdirSync(dir).filter((n) => n.endsWith(".json"));
	} catch {
		return out;
	}
	for (const name of names) {
		try {
			const r = JSON.parse(readFileSync(join(dir, name), "utf8"));
			if (Number.isInteger(r?.pid) && typeof r.sessionId === "string" && String(r.entrypoint).startsWith("sdk")) out.set(r.pid, { id: r.sessionId, cwd: typeof r.cwd === "string" ? r.cwd : null });
		} catch {}
	}
	return out;
}

/** Keeps a job a live board run owns, and every job when no board is set or a board cannot be read. */
function noLiveBoardRun({ cwd, boards }) {
	if (!boards?.length) return "no board is set, so a live board run cannot be ruled out";
	if (!cwd) return "its working folder is unknown";
	try {
		const [said] = [boardOwner({ boards })({ path: cwd })].flat();
		return said === "no" ? "its board run is live" : null;
	} catch {
		return "board records unreadable";
	}
}

export default {
	name: "quiet-headless-job",
	about: "a headless agent job with no output for its quiet minutes and no live board run",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { quietMinutes: 30 },
	find({ processes, now = Date.now(), sessionsDir = platform?.headlessSessionsDir, historyDir = platform?.historyDir, boards = [] }) {
		const jobs = headlessJobs(sessionsDir);
		return processes
			.filter((p) => jobs.has(p.pid))
			.map((p) => {
				const { id, cwd } = jobs.get(p.pid);
				const folder = cwd ? join(historyDir, claudeScratchName(cwd)) : null;
				const wrote = folder ? Math.max(mtime(join(folder, `${id}.jsonl`)), mtime(join(folder, id))) : 0;
				return { ...p, sessionId: id, cwd, boards, quietMs: now - Math.max(p.started ?? now, wrote) };
			});
	},
	checks: [noLiveBoardRun],
	idle({ quietMs }, { quietMinutes }) {
		return quietMs >= quietMinutes * 60_000 ? null : `it wrote output within ${quietMinutes} minutes`;
	},
};
