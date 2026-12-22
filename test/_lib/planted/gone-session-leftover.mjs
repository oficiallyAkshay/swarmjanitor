import { join } from "node:path";
import { orphan, owned } from "../plant.mjs";

const shell = (root, n) => `/bin/zsh -c source ${join(root, ".claude/shell-snapshots")}/snapshot-zsh-${n}.sh && eval 'npm run watch'`;

export default {
	marks: { graceMinutes: 0 },
	plant: (root) => ({ finished: orphan(shell(root, 1)), keep: owned(shell(root, 2)) }),
};
