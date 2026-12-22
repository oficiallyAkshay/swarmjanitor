// The cache file is read a piece at a time (src/cache.mjs readCache, and readCacheFile for a file of the format before)
// and must give what was saved, wherever a piece ends: inside a path, an escape, a character of several bytes or a
// nested verdict.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openCache, readCache, readCacheFile } from "../src/cache.mjs";

const folder = () => mkdtempSync(join(tmpdir(), "cache-"));

/** A cache as a walk leaves it: look keeps, keeps for a recent change, and whole verdicts, under hard names. */
function filled(dir, count) {
	const cache = openCache(dir);
	cache.data.keeps = [{ look: "abc", rule: "no-rule-folder", verdict: { keep: "changed too recently", question: 7 } }];
	cache.data.records["/r/a \"verdicts\":{ b.json"] = { key: "1:2", paths: ["/w/{x}"], note: '"verdicts":{' };
	cache.data.walkedAt = 1_700_000_000_000;
	const names = ['plain', 'quote"d', "back\\slash", "brace{s}", "square[s]", "comma,s", "snow☃man", "tab\tbed", '"verdicts":{'];
	for (let i = 0; i < count; i++) {
		const path = `/tmp/t/${names[i % names.length]}-${i}`;
		cache.data.verdicts[path] = i % 3 === 0 ? 0 : i % 3 === 1 ? [0, 1_700_000_000_000 + i] : { print: `${i}:1:2`, keep: 'a "git" checkout {with} no remote', question: 4, nested: { list: [1, { deep: "}" }] }, at: i };
	}
	cache.save();
	return join(dir, "cache.json");
}

test("cache-read-pieces: the file read in pieces of any size is the cache that was saved", () => {
	const dir = folder();
	const file = filled(dir, 500);
	const plain = (data) => ({ ...data, verdicts: { ...data.verdicts } });
	const saved = plain(openCache(dir).data);
	assert.equal(Object.keys(saved.verdicts).length, 500);
	assert.deepEqual(saved.verdicts["/tmp/t/snow☃man-6"], 0);
	assert.deepEqual(saved.verdicts['/tmp/t/quote"d-1'], [0, 1_700_000_000_001]);
	assert.deepEqual(saved.records["/r/a \"verdicts\":{ b.json"].paths, ["/w/{x}"]);
	for (const piece of [1, 2, 3, 7, 64, 1000, 65536]) assert.deepEqual(plain(readCache(file, piece)), saved, `in pieces of ${piece} bytes`);
});

test("cache-read-pieces: a cache with no verdict, and a file written another way, read the same", () => {
	const none = filled(folder(), 0);
	assert.deepEqual(readCacheFile(none, 5), JSON.parse(readFileSync(none, "utf8")));
	const dir = folder();
	const pretty = { format: 3, verdicts: { "/a": 0, "/b": { keep: "x" } }, records: { "/r": { key: "k" } } };
	writeFileSync(join(dir, "cache.json"), JSON.stringify(pretty, null, 2));
	assert.deepEqual(readCacheFile(join(dir, "cache.json"), 4), pretty);
	writeFileSync(join(dir, "cache.json"), JSON.stringify(pretty));
	assert.deepEqual(readCacheFile(join(dir, "cache.json"), 4), pretty);
	assert.deepEqual(openCache(dir).data.verdicts, pretty.verdicts);
});

test("cache-read-pieces: a file cut short is an empty cache, never half of one", () => {
	const file = filled(folder(), 200);
	const text = readFileSync(file, "utf8");
	for (const cut of [text.length - 1, text.length - 2, Math.floor(text.length / 2), text.indexOf('"verdicts":{', text.indexOf('"keeps"')) + 12]) {
		const dir = folder();
		writeFileSync(join(dir, "cache.json"), text.slice(0, cut));
		assert.throws(() => readCache(join(dir, "cache.json"), 50), SyntaxError, `cut at ${cut} of ${text.length}`);
		assert.deepEqual(openCache(dir).data.verdicts, {});
	}
});
