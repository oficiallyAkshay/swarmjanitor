/**
 * src/rules/private-tmp-folders.mjs — loose folders in the shared /private/tmp that belong to this user, never Claude's
 * scratch root or the user temp folder. They are judged as the user temp folder's entries are (the judge's `temp`
 * kind): old, unused, named by no process, and with no unpushed git work inside.
 */

import { JUDGE_CHECKS } from "../judge.mjs";
import { platform } from "../platform/index.mjs";
import { fromLook, listEntries, tempSeams } from "../temp-rules.mjs";

export default {
	name: "private-tmp-folders",
	about: "an old folder of this user in the shared /private/tmp that nothing uses and no unpushed git work sits in",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	marks: { idleDays: 7 },
	checks: [fromLook, ...JUDGE_CHECKS.temp],
	find(ctx, marks) {
		return listEntries({ ...tempSeams(ctx), root: ctx.sharedTempRoot ?? platform.sharedTempDir(), rootRe: ctx.sharedTempRe ?? platform.SHARED_TEMP_RE, own: false, unlisted: true, folders: true, idleDays: marks.idleDays });
	},
	idle: () => null,
};
