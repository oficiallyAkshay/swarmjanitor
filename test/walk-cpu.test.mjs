import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { measure } from '../scripts/walk-cpu.mjs';

test('walk-cpu counts every folder in each pass and reports CPU time', () => {
	const root = mkdtempSync(join(tmpdir(), 'walkcpu-'));
	for (const p of ['a/b/c', 'a/d', 'e']) mkdirSync(join(root, p), { recursive: true });
	const rows = measure(root, 2);
	assert.equal(rows.length, 2);
	for (const r of rows) {
		assert.equal(r.folders, 5);
		assert.ok(r.cpuMs >= 0);
	}
});
