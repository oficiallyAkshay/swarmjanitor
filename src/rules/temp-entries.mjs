/**
 * src/rules/temp-entries.mjs — old leftovers in the user's temp folder. An entry is a candidate when its name starts
 * with a prefix the person lists, or, with `unlisted`, when it is any other entry (an app's own name stays, by the
 * judge). A name cannot prove who made an entry, so the same proof serves both: its session is over, or the birth and
 * last change of it and of everything inside it are before the last restart or `idleDays` days ago; nothing uses it,
 * no process names it, and no git checkout or bare repository inside holds unsaved work. The checks are the judge's
 * `temp` kind; the batches, pauses and fseventsd stop of the old pass are the engine's (the slow loop, src/guards.mjs).
 * A pass takes at most `perPass` (1000) unlisted entries and the next pass goes on where it ended: a temp folder of 60,000
 * entries, all taken at once, would put the engine over its own memory mark. Listed entries come on every pass.
 */

import { JUDGE_CHECKS } from "../judge.mjs";
import { platform } from "../platform/index.mjs";
import { fromLook, listEntries, prefixList, tempSeams } from "../temp-rules.mjs";

// Where the next pass starts in the unlisted entries, in name order.
let next = 0;

export default {
	name: "temp-entries",
	about: "an old entry in the user's macOS temp folder that nothing uses and no unpushed git work sits in",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	// prefixes: names that start with one of these (split on ":") are leftovers by the person's word, none by default.
	// perPass: the most unlisted entries one pass takes.
	marks: { prefixes: "", unlisted: true, idleDays: 7, perPass: 1000 },
	checks: [fromLook, ...JUDGE_CHECKS.temp],
	find(ctx, marks) {
		const root = ctx.tempRoot !== undefined ? ctx.tempRoot : platform.userTempDir();
		// The window of unlisted names this pass takes, in name order.
		const window = (names) => {
			if (!(marks.perPass > 0) || names.length <= marks.perPass) return names;
			names.sort();
			const from = next % names.length;
			next = from + marks.perPass;
			return [...names.slice(from, next), ...names.slice(0, Math.max(0, next - names.length))];
		};
		return listEntries({ ...tempSeams(ctx), root, rootRe: ctx.tempRootRe ?? platform.TEMP_ROOT_RE, own: true, prefixes: prefixList(marks.prefixes), unlisted: marks.unlisted, idleDays: marks.idleDays, window });
	},
	// The age is the judge's own check (entryAge): its session is over, or unchanged since the restart or idleDays.
	idle: () => null,
};
