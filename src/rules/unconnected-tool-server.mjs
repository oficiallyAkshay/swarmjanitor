/**
 * src/rules/unconnected-tool-server.mjs — a tool server a package runner started (npx, uvx and their kin, or a
 * node or python program run from a package runner's cache) whose client process is gone. A tool server talks only
 * to the client that started it, over its standard input and output, so with that client gone no client can ever
 * connect to it. Only the root of each tree is a candidate: a server under a live runner is kept by its runner.
 */

import { isScriptHost, programOf, roots } from "../shapes.mjs";

// A runner that fetches a package and runs it, and the caches those runners run packages from.
const RUNNER = /^(?:npx|uvx|bunx|pnpx)$/;
const RUNNER_WORDS = /^(?:\S*\/)?(?:npm|pnpm|yarn)\s+(?:exec|dlx)\s|^(?:\S*\/)?uv\s+tool\s+run\s/;
const RUNNER_CACHE = /\/_npx\/|\/\.npm\/_npx\/|\/uv\/archive-v\d|\/uv\/tools\/|\/\.cache\/uv\/|\/bunx-/;

/** True when `command` is a tool server started by a package runner, or that runner itself. */
export function toolServerShaped(command) {
	if (typeof command !== "string") return false;
	const program = programOf(command);
	if (RUNNER.test(program) || /\/(?:npx|uvx)(?:-cli\.js)?(?:\s|$)/.test(command) || RUNNER_WORDS.test(command)) return true;
	return (isScriptHost(command) || RUNNER_CACHE.test(command.split(" ")[0])) && RUNNER_CACHE.test(command);
}

export default {
	name: "unconnected-tool-server",
	about: "a tool server a package runner started, whose client process is gone so no client can connect to it",
	subject: "process",
	owner: "parent",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { graceMinutes: 2 },
	find({ processes }) {
		return roots(processes.filter((p) => toolServerShaped(p.command)));
	},
	idle({ started, now }, { graceMinutes }) {
		return now - started >= graceMinutes * 60_000 ? null : `started less than ${graceMinutes} minutes ago`;
	},
};
