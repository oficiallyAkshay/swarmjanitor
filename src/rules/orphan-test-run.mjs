/**
 * src/rules/orphan-test-run.mjs — a test run left behind: a test worker or test process (a script host or a
 * package's program running a test file, a test flag or a test command) whose runner, its parent, is gone. Nothing
 * collects its result. Only the root of each tree is a candidate.
 */

import { isScriptHost, roots } from "../shapes.mjs";

// A test by its shape: the --test flag, a test or spec file, a `test` command word, or a test runner's worker file.
// One name character before `.test.` or `_test.` is enough: a `[^\s/]+` there is tried again at every place of a long
// command line, 30 ms for one process list.
const TEST = /(?:^|\s)--test(?:\s|=|$)|[^\s/]\.(?:test|spec)\.[cm]?[jt]sx?(?:\s|$)|(?:^|\/)test_[^\s/]+\.py(?:\s|$)|[^\s/]_test\.(?:py|go)(?:\s|$)|\s(?:test|tests)(?:\s|$)|\/node_modules\/\S*\/(?:workers?|forks?|child)[^\s/]*\.[cm]?js(?:\s|$)|\.xctest(?:\/|\s|$)/;

/** True when `command` is a test process: a script host, a package's own program or a test bundle, running a test. */
export function testShaped(command) {
	if (typeof command !== "string" || !TEST.test(command)) return false;
	return isScriptHost(command) || /\/node_modules\/|\.xctest(?:\/|\s|$)|\/\.build\//.test(command);
}

export default {
	name: "orphan-test-run",
	about: "a test run whose runner, its parent process, is gone",
	subject: "process",
	owner: "parent",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { graceMinutes: 2 },
	find({ processes }) {
		return roots(processes.filter((p) => testShaped(p.command)));
	},
	idle({ started, now }, { graceMinutes }) {
		return now - started >= graceMinutes * 60_000 ? null : `started less than ${graceMinutes} minutes ago`;
	},
};
