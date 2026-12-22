import { alone, signalAndWait } from "../plant.mjs";

// A paused bulk run is resumed once the Mac is cool; a paused one that holds a never-touch process stays paused.
export default {
	marks: { bulk: "^planted-bulk-", neverTouch: "^planted-bulk-keep" },
	ctx: () => ({ memHot: false, cpuHot: false }),
	async plant() {
		const finished = alone("planted-bulk-finished");
		const keep = alone("planted-bulk-keep");
		for (const { pid } of [finished, keep]) await signalAndWait(pid, "SIGSTOP", true);
		return { finished, keep };
	},
};
