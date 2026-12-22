import { join } from "node:path";
import { createQuiet } from "../../../src/shapes.mjs";
import { orphan, owned } from "../plant.mjs";

const DEVICE_A = "0A0A0A0A-1111-2222-3333-444444444444";
const DEVICE_B = "0B0B0B0B-1111-2222-3333-444444444444";
const simulator = (root, device) => `launchd_sim ${join(root, "CoreSimulator/Devices", device)}/data/var/run/launchd_bootstrap.plist`;

export default {
	// Device A booted an hour ago under this engine and no session named it since; a session just used B.
	ctx() {
		const quietDevices = createQuiet();
		quietDevices.quiet(DEVICE_A, Date.now() - 60 * 60_000, false);
		quietDevices.quiet(DEVICE_B, Date.now() - 60 * 60_000, false);
		return { quietDevices };
	},
	plant(root) {
		const user = owned(`xcrun simctl install ${DEVICE_B} Planted.app`);
		return { finished: orphan(simulator(root, DEVICE_A)), keep: orphan(simulator(root, DEVICE_B)), also: [user] };
	},
};
