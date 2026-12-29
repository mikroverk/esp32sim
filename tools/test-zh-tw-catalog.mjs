// A browser-free guard: changed English demo titles or notes require an updated translation.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { labels } from '../web/zh-tw.mjs';

const demos = JSON.parse(readFileSync(new URL('../web/wasm/fw/demos.json', import.meta.url), 'utf8'));
const missing = [];
for (const { fw, title, note } of demos) {
  for (const [field, source] of Object.entries({ title, note })) {
    const key = source.trim().replace(/\s+/g, ' ');
    if (!labels.has(key) || !labels.get(key)?.trim()) missing.push(`${fw} ${field}: ${source}`);
  }
}
assert.deepEqual(missing, [], 'Update the Traditional Chinese demo catalog when the English source changes');
console.log(`Checked ${demos.length} demos (title and note)`);
