/**
 * src/rules/listed-run-folders.mjs — the run folders a tool leaves in a folder the person names. The person lists the
 * parent folders in `roots` (joined with ":", none by default, so the rule finds nothing until they do); every folder
 * right inside one is a candidate. Each is judged as the user temp folder's entries are (the judge's `temp` kind): old,
 * unused, named by no process, and with no unpushed git work inside. A root must be a folder of this user at least two
 * levels below the home folder: a shallower one (the home folder, a folder right in it) is refused, never read.
 */

import { homedir } from "node:os";
import { relative, sep } from "node:path";
import { JUDGE_CHECKS } from "../judge.mjs";
import { fromLook, listEntries, tempSeams } from "../temp-rules.mjs";

/** The absolute roots a person lists that are at least two levels below `home`. */
export function runRoots(text, home) {
	return String(text ?? "")
		.split(":")
		.filter((p) => p.startsWith("/"))
		.filter((p) => {
			const rel = relative(home, p);
			return rel !== "" && !rel.startsWith("..") && rel.split(sep).length >= 2;
		});
}

export default {
	name: "listed-run-folders",
	about: "an old run folder inside a folder the person lists, that nothing uses and no unpushed git work sits in",
	subject: "folder",
	owner: "none",
	rebuildable: false,
	ownChecks: true,
	act: "remove",
	on: true,
	// roots: parent folders joined with ":", each at least two levels below the home folder; none by default.
	marks: { roots: "", idleDays: 14 },
	checks: [fromLook, ...JUDGE_CHECKS.temp],
	find(ctx, marks) {
		const roots = ctx.runRoots ?? runRoots(marks.roots, ctx.home ?? homedir());
		return roots.flatMap((root) => listEntries({ ...tempSeams(ctx), root, rootRe: /./, own: true, unlisted: true, folders: true, skip: [], idleDays: marks.idleDays }));
	},
	idle: () => null,
};
