import { server } from "../plant.mjs";

export default {
	// Quiet since the engine started counts once its minutes pass: 0 here, so the quiet server goes at once.
	marks: { idleMinutes: 0 },
	plant: (root) => ({ finished: server(root, "node planted-web/server.js dev", false), keep: server(root, "node planted-api/server.js dev", true) }),
};
