/**
 * src/rules/idle-dev-server.mjs — a development server that served no request for `idleMinutes`: a script host or
 * package runner started with a serve command (dev, serve, start, preview, runserver, http.server) that listens on a
 * TCP port. A request costs CPU time, so a server whose CPU time grew by less than `activityMs` between every two
 * process lists for `idleMinutes`, and that holds no live connection now, served no request in that time.
 */

import { createQuiet, isScriptHost, procKey, programOf, tcpOf } from "../shapes.mjs";

const SERVE = /(?:^|\s)(?:dev|serve|start|preview|runserver|http\.server)(?:\s|$)/;
const RUNNERS = /^(?:npm|pnpm|yarn|bun|deno|npx|uv|uvx)$/;
const quiet = createQuiet();

/** True when `command` starts a development server by its shape. */
export function devServerShaped(command) {
	if (typeof command !== "string" || !SERVE.test(command)) return false;
	return isScriptHost(command) || RUNNERS.test(programOf(command)) || /\/node_modules\/\.bin\//.test(command);
}

/** Keeps a candidate that listens on no TCP port (no server) or holds a live connection now (a request). */
async function serves(it) {
	const tcp = await (it.look?.tcpOf ?? tcpOf)(it.pid);
	if (!tcp) return "its ports could not be read";
	if (!tcp.listening) return "it listens on no TCP port";
	return tcp.connected ? "a client is connected now" : null;
}

export default {
	name: "idle-dev-server",
	about: "a development server that served no request for its idle minutes",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { idleMinutes: 60, activityMs: 200 },
	find({ processes, now = Date.now(), quietServers: q = quiet }, { activityMs }) {
		const found = processes.filter((p) => devServerShaped(p.command));
		q.sweep(found.map(procKey));
		// CPU time that cannot be read counts as activity: a server is never idle on a reading that is not there.
		const moved = (a, b) => !Number.isFinite(a) || !Number.isFinite(b) || b - a >= activityMs;
		return found.map((p) => ({ ...p, quietMs: q.quiet(procKey(p), now, p.cpuMs, moved) }));
	},
	checks: [serves],
	idle({ quietMs }, { idleMinutes }) {
		return quietMs >= idleMinutes * 60_000 ? null : `it served a request within ${idleMinutes} minutes`;
	},
};
