/**
 * src/run-now.mjs — the one action the API has: start a normal pass now. It runs the engine's own slow loop under the reason
 * `run-now`, so the judge, the rules and every check are the ones of any other pass; nothing is skipped or added.
 *
 * `ask()` answers at once and never waits for the pass:
 *   "started"  a pass began now.
 *   "running"  a pass already runs: nothing starts, so two asks at once make one pass.
 *   "waits"    the Mac is hot, which no pass should add to: the ask is kept (one, however many come) and the pass starts
 *              when the verdict turns cool (`verdict("cool")`, from the engine's verdict change).
 */

export const RUN_REASON = "run-now";

export function createRunNow({ engine }) {
	let waiting = false;
	const start = () => engine.runSlow(RUN_REASON);
	return {
		ask() {
			if (engine.state.slowSince !== null) return "running";
			if (waiting) return "waits";
			if (engine.state.verdict === "hot") {
				waiting = true;
				return "waits";
			}
			start();
			return "started";
		},
		verdict(v) {
			if (v === "cool" && waiting) {
				waiting = false;
				start();
			}
		},
		get waiting() {
			return waiting;
		},
	};
}
