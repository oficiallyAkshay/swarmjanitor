import { orphan, owned } from "../plant.mjs";

export default {
	marks: { graceMinutes: 0 },
	plant: () => ({ finished: orphan("node --test planted-finished.test.mjs"), keep: owned("node --test planted-kept.test.mjs") }),
};
