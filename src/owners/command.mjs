/**
 * src/owners/command.mjs — a third party's reader: a command from the setting
 * `ownerCommands`. It gets the item's path as its last argument and the session
 * id, when there is one, in `SWARMJANITOR_SESSION_ID`, and prints `yes` (the
 * session is over), `no` or `not mine`. Anything else, or a failure, keeps the
 * item.
 */

const ANSWERS = new Set(["yes", "no", "not mine"]);
const TIMEOUT_MS = 10_000;

export const commandOwner =
	([bin, ...args], { execImpl }) =>
	async (item) => {
		const { stdout } = await execImpl(bin, [...args, item.path], { timeout: TIMEOUT_MS, env: { ...process.env, SWARMJANITOR_SESSION_ID: item.id ?? "" } });
		const answer = String(stdout).trim();
		if (!ANSWERS.has(answer)) throw new Error("an owner command gave no answer");
		return answer === "no" ? ["no", "an owner command says its session is not over"] : answer;
	};
