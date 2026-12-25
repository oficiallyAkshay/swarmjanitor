// Which Mac checks a change needs, from the paths it touches. CI calls it: GitHub runs few Mac jobs at once, so a
// change takes one only when its code can act differently there. A path no rule names gets every check.
import { fileURLToPath } from "node:url";

// Words and pictures: the Linux job runs the tests that read them. docs/api/ is the contract the app and engine are tested on.
const WORDS = /^(docs\/(?!api\/)|\.github\/notes\/|[^/]+\.md$|LICENSE$)/;

/** "none": no Mac job. "rust": the Rust checks on a Mac. "all": every check on a Mac. */
export function scope(paths) {
	const code = paths.filter((p) => !WORDS.test(p));
	if (code.length === 0) return "none";
	return code.every((p) => p.startsWith("rust/")) ? "rust" : "all";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	let text = "";
	for await (const part of process.stdin) text += part;
	console.log(scope(text.split("\0").filter(Boolean)));
}
