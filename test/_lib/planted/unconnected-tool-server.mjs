import { orphan, owned } from "../plant.mjs";

export default {
	marks: { graceMinutes: 0 },
	plant: () => ({ finished: orphan("npx -y @planted/files-server"), keep: owned("npx -y @planted/files-server") }),
};
