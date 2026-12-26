import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

// An agent session (named codex: the protected list guards every process under a running Claude session) with two
// shells, each running one command. Memory is critical and the Mac is made to look tiny, so both commands hold over 40
// percent of it. The one in the plain folder is ended; the one whose folder holds unsaved work stays, and so does the agent.
const COMMAND = "setInterval(() => {}, 1e9)";
const SESSION = '/bin/sh -c \'"$0" -e "$1" & echo $! > "$RUNAWAY_ROOT/done.pid"; wait\' "$1" "$2" & /bin/sh -c \'cd "$RUNAWAY_UNSAVED"; "$0" -e "$1" & echo $! > "$RUNAWAY_ROOT/kept.pid"; wait\' "$1" "$2" & wait';

const pidIn = async (file) => {
	for (let i = 0; i < 200; i++) {
		const pid = existsSync(file) ? Number(readFileSync(file, "utf8")) : 0;
		if (pid > 0) return pid;
		await new Promise((r) => setTimeout(r, 20));
	}
	throw new Error(`no pid in ${file}`);
};

export default {
	async plant(root) {
		const unsaved = join(root, "unsaved");
		mkdirSync(unsaved);
		const plain = join(root, "plain");
		mkdirSync(plain);
		const { execFileSync } = await import("node:child_process");
		execFileSync("git", ["init", "-q"], { cwd: unsaved });
		const { writeFileSync } = await import("node:fs");
		writeFileSync(join(unsaved, "notes.txt"), "not saved");
		// The session leaves the test's own process tree, so a test run inside a Claude session never puts it under that one.
		const session = spawn("/bin/bash", ["-c", '(exec -a codex /bin/sh -c "$0" _ "$@") &', SESSION, process.execPath, COMMAND], { cwd: plain, env: { ...process.env, RUNAWAY_ROOT: root, RUNAWAY_UNSAVED: unsaved }, stdio: "ignore", detached: true });
		session.unref();
		process.on("exit", () => {
			try {
				process.kill(-session.pid, "SIGKILL");
			} catch {}
		});
		const [done, kept] = [await pidIn(join(root, "done.pid")), await pidIn(join(root, "kept.pid"))];
		// Each command's folder, as the engine would read it: the planted pair needs no lsof.
		this.cwds = new Map([[done, plain], [kept, unsaved]]);
		return { finished: { pid: done }, keep: { pid: kept } };
	},
	ctx() {
		return { criticalSince: Date.now() - 60_000, totalMb: 1, look: { memSpell: true, criticalSince: Date.now() - 60_000, totalMb: 1, commandCwd: async (pid) => this.cwds.get(pid) ?? null } };
	},
};
