/**
 * src/makers.mjs — who made an item the engine clears or keeps: the app, the company that makes the app, its type, its
 * source repository, its agent and its session. Taken only from what the engine already reads: the item's path or
 * command and its rule, the owner reader that named its session (the judge's verdict), and the folder's git remote.
 * Nothing is guessed: a field nothing shows is `unknown`.
 *
 * The list of known makers is the data file src/makers.json (public apps only), so a new maker is one line there. The
 * source and the session are read on this Mac and written only to this Mac's own log: `countable()` is what metrics
 * may see (a yes or no for the app, never a name, a path, a source or a session).
 */

import { lstatSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

export const UNKNOWN = "unknown";
export const TYPES = ["test folder", "work folder", "session scratch", "package cache", "browser copy", "process"];
export const FIELDS = ["app", "company", "type", "source", "agent", "session"];

const DATA = JSON.parse(readFileSync(new URL("./makers.json", import.meta.url), "utf8"));
const APPS = DATA.apps.map((e) => ({ ...e, re: e.match ? new RegExp(e.match, "i") : null }));
export const MAKER_TYPES = Object.freeze({ ...DATA.types });
export const MAKER_READERS = Object.freeze({ ...DATA.readers });

/** The remote of the git checkout at `path` as `host/owner/name`, without any sign-in part; `unknown` when none. */
export function gitSource(path, read = (p) => readFileSync(p, "utf8")) {
	try {
		let dot = join(path, ".git");
		let config;
		const st = lstatSync(dot);
		if (st.isDirectory()) config = join(dot, "config");
		else {
			// A linked worktree: `.git` names its folder, whose `commondir` holds the shared config.
			const gitdir = /^gitdir:\s*(.+)$/m.exec(read(dot))?.[1]?.trim();
			if (!gitdir) return UNKNOWN;
			let common = gitdir;
			try {
				common = join(gitdir, read(join(gitdir, "commondir")).trim());
			} catch {}
			config = join(common, "config");
			dot = gitdir;
		}
		const url = /\[remote "origin"\][^[]*?\burl\s*=\s*(\S+)/.exec(read(config))?.[1];
		if (!url) return UNKNOWN;
		const m = /^(?:[a-z+]+:\/\/)?(?:[^@/]*@)?([^/:]+)[:/](.+?)(?:\.git)?\/?$/i.exec(url);
		return m ? `${m[1]}/${m[2]}` : UNKNOWN;
	} catch {
		return UNKNOWN;
	}
}

const readerOf = (agent) => (typeof agent === "string" ? agent.replace(/ \d+$/, "") : null);

/**
 * The maker of one item: `{ app, company, type, source, agent, session }`. `item` is `{ subject, path, command, rule,
 * agent, session }`: `agent` and `session` are what the judge's verdict carries (the owner reader that named the
 * session, and its id). `source` reads the folder's git remote (injectable for tests).
 */
export function makerOf({ subject = "folder", path, command, rule, agent, session } = {}, { source = gitSource } = {}) {
	const subjectIsProcess = subject === "process";
	const type = subjectIsProcess ? "process" : (MAKER_TYPES[rule] ?? UNKNOWN);
	const text = (subjectIsProcess ? command : path) ?? "";
	const hit = (e) => (e.rule && e.rule === rule) || (e.re && e.re.test(text));
	const found = APPS.find((e) => !e.fallback && hit(e));
	const reader = MAKER_READERS[readerOf(agent)];
	const from = found ?? (reader && reader.app !== UNKNOWN ? reader : null) ?? APPS.find((e) => e.fallback && hit(e)) ?? null;
	return {
		app: from?.app ?? UNKNOWN,
		company: from?.company ?? UNKNOWN,
		type,
		source: !subjectIsProcess && typeof path === "string" ? source(path) : UNKNOWN,
		agent: reader?.agent ?? (readerOf(agent) || UNKNOWN),
		session: typeof session === "string" && session ? session : UNKNOWN,
	};
}

/** What metrics may see of a maker: only whether the app is known. */
export const countable = (maker) => ({ known: Boolean(maker) && maker.app !== UNKNOWN });

/** The share of `records` (act lines of removals) by freed bytes whose app is unknown, 0 to 1; null with nothing freed. */
export function unknownShare(records) {
	let all = 0;
	let unknown = 0;
	for (const r of records) {
		const b = r?.freedBytes;
		if (!Number.isFinite(b) || b <= 0) continue;
		all += b;
		if (!r.maker || r.maker.app === UNKNOWN) unknown += b;
	}
	return all ? unknown / all : null;
}
