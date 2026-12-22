import { alone } from "../plant.mjs";

// A bulk run is lowered while the Mac is hot; a bulk run that holds a never-touch process is left as it is.
export default {
	marks: { bulk: "^planted-bulk-", neverTouch: "^planted-bulk-keep" },
	ctx: () => ({ cpuHot: true }),
	plant: () => ({ finished: alone("planted-bulk-finished"), keep: alone("planted-bulk-keep") }),
};
