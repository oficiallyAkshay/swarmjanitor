import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

// Two copies of one tool server under a process named as a Codex agent session (the protected list guards every
// process under a running Claude session, so a Claude session would keep both). One reads a pipe from another process
// (it connected); the other holds nothing but its session (it never did). Relative names only: a command line that
// named the test's temp folder would be never touched (it holds the engine's own name).
const SERVER = "setInterval(() => {}, 1e9)";
const SESSION = '"$1" -e "$2" </dev/null >/dev/null 2>&1 & echo $! > idle.pid; sleep 600 | "$1" -e "$2" >/dev/null 2>&1 & echo $! > used.pid; wait';

const pidIn = async (file) => {
	for (let i = 0; i < 200; i++) {
		const pid = existsSync(file) ? Number(readFileSync(file, "utf8")) : 0;
		if (pid > 0) return pid;
		await new Promise((r) => setTimeout(r, 20));
	}
	throw new Error(`no pid in ${file}`);
};

// The copy that never connected goes while the Mac is hot, once another copy did; the copy that connected stays.
export default {
	marks: { idleMinutes: 0 },
	ctx: () => ({ cpuHot: true }),
	async plant(root) {
		// The session leaves the test's own process tree (launchd adopts it): a test run inside a Claude session would
		// otherwise put the planted session under that one, on the protected list.
		const session = spawn("/bin/bash", ["-c", '(exec -a codex /bin/sh -c "$0" _ "$@") &', SESSION, process.execPath, SERVER], { cwd: root, stdio: "ignore", detached: true });
		session.unref();
		// The session, its pipe and its copies stay in one process group: all of it goes when the test ends.
		process.on("exit", () => {
			try {
				process.kill(-session.pid, "SIGKILL");
			} catch {}
		});
		return { finished: { pid: await pidIn(join(root, "idle.pid")) }, keep: { pid: await pidIn(join(root, "used.pid")) } };
	},
};
