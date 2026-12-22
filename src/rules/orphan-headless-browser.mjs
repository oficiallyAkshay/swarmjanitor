/**
 * src/rules/orphan-headless-browser.mjs — a browser started headless or by a test (driven by automation) with a
 * temporary profile, whose parent process is gone. The test or tool that started it ended without closing it, so
 * nothing will ever use it again.
 */

import { tmpdir } from "node:os";
import { isInside, platform } from "../platform/index.mjs";

// A Chromium-family browser's own program: its last path part, before the first option, ends in chrome or chromium
// (Google Chrome, Chromium, Chrome for Testing, chrome-headless-shell). A helper or renderer carries --type=.
const BROWSER_EXEC = /(?:^|\/)[^/]*(?:chrome|chromium)[^/]*$/i;
const PROFILE = /--user-data-dir=(?:"([^"]+)"|(\S+))/;

// Started headless, or driven by a test: automation on, or a debugging pipe or port a test drives it through.
const DRIVEN = /\s--(?:headless|enable-automation|remote-debugging-pipe|remote-debugging-port)(?:=|\s|$)/;

/** The temporary profile folder of a headless or test browser's main process, or null. */
export function headlessProfile(command, roots) {
	const exe = command.split(" --")[0].trimEnd();
	if (!BROWSER_EXEC.test(exe) || !DRIVEN.test(command) || /\s--type=/.test(command)) return null;
	const m = PROFILE.exec(command);
	const dir = m && (m[1] ?? m[2]);
	return dir && roots.some((r) => isInside(dir, r)) ? dir : null;
}

export default {
	name: "orphan-headless-browser",
	about: "a browser started headless or by a test with a temporary profile, whose parent process or test is gone",
	subject: "process",
	owner: "parent",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { graceMinutes: 5 },
	find({ processes, tempRoots = [...(platform?.tempRoots?.() ?? []), tmpdir()] }) {
		return processes.filter((p) => typeof p.command === "string" && headlessProfile(p.command, tempRoots));
	},
	idle({ started, now }, { graceMinutes }) {
		return now - started >= graceMinutes * 60_000 ? null : `started less than ${graceMinutes} minutes ago`;
	},
};
