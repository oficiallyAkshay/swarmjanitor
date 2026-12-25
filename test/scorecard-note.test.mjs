// The Scorecard screen has its release note picture and a line in the README.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (p) => readFileSync(new URL(`../${p}`, import.meta.url), "utf8");

test("the note picture draws the picker, the rows and the hot graph", () => {
	const svg = read(".github/notes/scorecard.svg");
	for (const text of ["Scorecard", "Last day", "Right", "Wrong", "Disk space freed", "Times it stepped in", "Times the Mac went hot", "Orange: memory. Blue: CPU."]) {
		assert.ok(svg.includes(text), text);
	}
	for (const m of svg.matchAll(/font-size="(\d+)"/g)) assert.ok(Number(m[1]) >= 10, `font ${m[1]}`);
});

test("the README tells of the Scorecard section", () => {
	assert.match(read("README.md"), /## The scorecard in the app[\s\S]*Scorecard section[\s\S]*\/v1\/scorecard/);
});
