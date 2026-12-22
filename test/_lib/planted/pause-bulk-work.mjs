import { alone } from "../plant.mjs";

// The newest bulk run is paused while the Mac is hot; a bulk run that holds a never-touch process runs on.
export default {
	marks: { bulk: "^planted-bulk-", neverTouch: "^planted-bulk-keep" },
	ctx: () => ({ cpuHot: true }),
	plant: () => ({ finished: alone("planted-bulk-finished"), keep: alone("planted-bulk-keep") }),
};
