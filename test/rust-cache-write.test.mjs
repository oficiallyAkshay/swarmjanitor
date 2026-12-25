/**
 * Node reads a `cache.json` that Rust wrote (rust/src/cachefile.rs, `write_verdicts`). The file
 * rust/tests/fixtures/cache-written-by-rust.json is pinned by rust/tests/slow_port.rs, which writes the same bytes
 * from the Node fixture cache-format4.json; here `readCache` of src/cache.mjs reads it, and the verdicts must be the
 * ones Node wrote into that fixture.
 */
import assert from "node:assert/strict";
import { test } from "node:test";
import { readCache } from "../src/cache.mjs";

const FROM_RUST = new URL("../rust/tests/fixtures/cache-written-by-rust.json", import.meta.url);
const FROM_NODE = new URL("../rust/tests/fixtures/cache-format4.json", import.meta.url);

test("Node reads the cache file Rust wrote and finds every verdict Node had written", () => {
	const rust = readCache(FROM_RUST);
	const node = readCache(FROM_NODE);
	assert.equal(rust.format, 4);
	const keys = (c) => Object.keys(c.verdicts).sort();
	assert.deepEqual(keys(rust), keys(node));
	assert.equal(keys(rust).length, 7);
	for (const k of keys(rust)) {
		const [a, b] = [rust.verdicts[k], node.verdicts[k]];
		// Rust leaves out `question: 0` (no question), which Node reads the same as a missing one.
		const plain = (v) => {
			if (typeof v !== "object" || Array.isArray(v)) return v;
			const { question, ...rest } = v;
			return question ? { ...rest, question } : rest;
		};
		assert.deepEqual(plain(a), plain(b), k);
	}
});

// The loop's rewrite (`rewrite_keeping`) keeps the verdicts of the repositories the walk found. The pinned fixture is its
// output on cache-format4.json for the found paths below (rust/tests/slow_port.rs writes the same bytes).
const REWRITTEN = new URL("../rust/tests/fixtures/cache-rewritten-by-rust.json", import.meta.url);
const FOUND = ["/w/own", "/w/held", "/w/failed", "/w/café"];

test("Node reads the cache file the Rust loop rewrote and finds exactly the verdicts of the repositories it found", () => {
	const rust = readCache(REWRITTEN);
	const node = readCache(FROM_NODE);
	assert.equal(rust.format, 4);
	assert.deepEqual(Object.keys(rust.verdicts).sort(), [...FOUND].sort());
	for (const k of FOUND) assert.deepEqual(rust.verdicts[k], node.verdicts[k], k);
	assert.deepEqual(rust.seen, node.seen);
});
