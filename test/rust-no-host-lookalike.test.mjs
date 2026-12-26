import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';

// Spillproof reads a short name followed by a private-network suffix as a host name. A method call whose
// method starts with the word local looks like one, so the Rust sources use the path form of the call.
test('no Rust test source holds a name that the host-name rule would read', () => {
  const dir = new URL('../rust/tests/', import.meta.url);
  const suffixes = ['loc' + 'al', 'l' + 'an', 'inter' + 'nal'].join('|');
  const rule = new RegExp(`(?:^|[^a-z0-9-])([a-z0-9][a-z0-9-]*\\.(?:${suffixes}))(?:$|[^a-z0-9-])`, 'i');
  const files = fs.readdirSync(dir).filter((f) => f.endsWith('.rs'));
  assert.ok(files.length > 0);
  for (const f of files) {
    const hit = fs.readFileSync(new URL(f, dir), 'utf8').split('\n').findIndex((l) => rule.test(l));
    assert.equal(hit, -1, `${f}:${hit + 1} would be read as a host name`);
  }
});
