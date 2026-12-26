// The swarmjanitor command: its version on macOS, the refusal and exit 78 on any other system.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const run = (system) => spawnSync(process.execPath, [BIN], { encoding: "utf8", timeout: 30_000, env: { ...process.env, SWARMJANITOR_PLATFORM: system } });

test("cli-name: the package and its command are named swarmjanitor", () => {
	assert.equal(pkg.name, "swarmjanitor");
	assert.deepEqual(Object.keys(pkg.bin), ["swarmjanitor"]);
});

test("cli-version: on macOS the command prints its name and version", () => {
	const r = run("darwin");
	assert.equal(r.status, 0, r.stderr);
	assert.match(r.stdout, new RegExp(`^swarmjanitor ${pkg.version.replace(/\./g, "\\.")}\n`));
});

test("cli-refusal: on a system with no part the command prints the refusal and exits 78", () => {
	const r = run("linux");
	assert.equal(r.status, 78);
	assert.equal(r.stdout, "");
	assert.equal(r.stderr, "swarmjanitor: not supported on linux yet\n");
});

// Every `command === "<name>"` branch of the dispatch is a command that help must list.
const COMMANDS = [...new Set([...readFileSync(BIN, "utf8").matchAll(/command === "([a-z-]+)"/g)].map((m) => m[1]))];
const runWith = (...args) => spawnSync(process.execPath, [BIN, ...args], { encoding: "utf8", timeout: 30_000, env: { ...process.env, SWARMJANITOR_PLATFORM: "darwin" } });

test("cli-help: the help command prints every command with one line each", () => {
	const r = runWith("help");
	assert.equal(r.status, 0, r.stderr);
	assert.ok(COMMANDS.includes("api-standin") && COMMANDS.length >= 14, COMMANDS.join());
	for (const c of COMMANDS) assert.match(r.stdout, new RegExp(`^  ${c}\\s+\\S.*$`, "m"), c);
});

test("cli-help-rows: every command a help row names is dispatched, and the report row names its flags", () => {
	const r = runWith("help");
	const rows = r.stdout.split("\n").filter((l) => /^  [a-z]/.test(l)).map((l) => l.trim().split(/\s+/)[0]);
	assert.ok(rows.length >= 14, rows.join());
	for (const name of rows) assert.ok(COMMANDS.includes(name), `help row ${name} is not dispatched`);
	const report = r.stdout.split("\n").find((l) => /^  report\s/.test(l));
	for (const flag of ["--to", "--from", "--json"]) assert.ok(report.includes(flag), flag);
});

test("cli-unknown-help: an unknown command names the help command", () => {
	const r = runWith("bogus");
	assert.equal(r.status, 64);
	assert.match(r.stderr, /unknown command bogus/);
	assert.match(r.stderr, /swarmjanitor help/);
});

// resume, services and services restore print one plain sentence; --json keeps the raw record.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const withHome = (setup, ...args) => {
	const home = mkdtempSync(join(tmpdir(), "sj-cli-"));
	mkdirSync(join(home, ".swarmjanitor"), { recursive: true });
	setup(join(home, ".swarmjanitor"));
	return spawnSync(process.execPath, [BIN, ...args], { encoding: "utf8", timeout: 30_000, env: { ...process.env, HOME: home, SWARMJANITOR_PLATFORM: "darwin" } });
};

test("commands-print-plain: resume prints one sentence for each outcome", () => {
	let r = withHome(() => {}, "resume");
	assert.equal(r.status, 0, r.stderr);
	assert.equal(r.stdout, "Removals were not stopped, so there was nothing to resume.\n");
	r = withHome((d) => writeFileSync(join(d, "halt"), "x\n"), "resume");
	assert.equal(r.stdout, "Removals are no longer stopped.\n");
});

test("commands-print-plain: services prints one sentence, and --json prints the record", () => {
	let r = withHome(() => {}, "services");
	assert.equal(r.stdout, "The services guard has switched nothing off.\n");
	r = withHome(() => {}, "services", "--json");
	assert.equal(r.stdout, '{"acted":false}\n');
	const rec = { at: "2026-01-02T03:04:05.000Z", off: [{ label: "a", ran: true }], paused: [], slowed: [], system: [], helper: null };
	r = withHome((d) => writeFileSync(join(d, "services-acted.json"), JSON.stringify(rec)), "services");
	assert.equal(r.stdout, "The services guard has acted since 2026-01-02T03:04:05.000Z: 1 switched off, 0 paused, 0 slowed.\n");
});

test("commands-print-plain: services restore prints one sentence, and --json prints the count", () => {
	let r = withHome(() => {}, "services", "restore");
	assert.equal(r.stdout, "Nothing to restore.\n");
	r = withHome(() => {}, "services", "restore", "--json");
	assert.equal(r.stdout, '{"restored":0}\n');
});

test("commands-print-plain: a record of system services is counted by services and services restore", () => {
	const rec = { at: "2026-12-25T10:00:00Z", off: [], paused: [], slowed: [], system: ["com.example.y"] };
	const put = (d) => writeFileSync(join(d, "services-acted.json"), JSON.stringify(rec));
	let r = withHome(put, "services");
	assert.equal(r.stdout, "The services guard has acted since 2026-12-25T10:00:00Z: 0 switched off, 0 paused, 0 slowed, 1 system service switched off through the helper.\n");
	r = withHome(put, "services", "restore");
	assert.equal(r.stdout, "1 system service went to the helper, which answered: not installed, so they may still be off.\n");
	assert.equal(r.status, 1);
});

test("commands-print-plain: a services record whose system value is no list counts 0 system services", () => {
	const put = (d) => writeFileSync(join(d, "services-acted.json"), JSON.stringify({ at: "x", system: "oops" }));
	const r = withHome(put, "services");
	assert.equal(r.stdout, "The services guard has acted since x: 0 switched off, 0 paused, 0 slowed.\n");
});

test("cli-help-zone: the report usage says what a date and a date-time without a zone mean", () => {
	assert.match(runWith("help").stdout, /midnight UTC.*local time/s);
});

test("cli-help-flags: --help and -h list the commands and --version prints the version, all exit 0", () => {
	const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
	for (const flag of ["--help", "-h"]) {
		const r = runWith(flag);
		assert.equal(r.status, 0, r.stderr);
		assert.match(r.stdout, /^  help\s+\S/m);
	}
	const v = runWith("--version");
	assert.equal(v.status, 0, v.stderr);
	assert.equal(v.stdout, `swarmjanitor ${version}\n`);
});

test("cli-help-narrow: no help row passes 100 columns", () => {
	const r = runWith("help");
	const rows = r.stdout.split("\n").filter((l) => /^  [a-z]/.test(l));
	assert.ok(rows.length >= 14, rows.join());
	for (const row of rows) assert.ok(row.length <= 100, `${row.length} columns: ${row}`);
});

test("cli-help-aligned: every description starts in one column, a long usage puts it on the next line", () => {
	const lines = runWith("help").stdout.split("\n").slice(2).filter(Boolean);
	const col = 27;
	for (const [i, line] of lines.entries()) {
		if (/^ {27}\S/.test(line)) continue;
		if (line[col - 1] === " " && line[col] !== " " && line.length > col) continue;
		// A usage past the column has no description on its line; the next line holds it at the column.
		assert.ok(/^ {27}\S/.test(lines[i + 1] ?? ""), `description of "${line}" is not at column ${col}`);
	}
	for (const name of ["report", "services"]) {
		const at = lines.findIndex((l) => l.startsWith(`  ${name} `));
		assert.match(lines[at + 1], /^ {27}\S/, name);
	}
	for (const name of ["run", "help", "metrics"]) assert.match(lines.find((l) => l.startsWith(`  ${name} `)), /^ {2}\S.{0,22} {1,}\S/, name);
});
