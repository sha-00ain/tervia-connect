const test = require('node:test'), assert = require('node:assert');
require('../src/links.js');
const mem = () => { const m = {}; return { getItem: k => m[k] ?? null, setItem: (k, v) => { m[k] = v; } }; };
const reply = (v, url) => async () => ({ ok: true, text: async () => JSON.stringify({ schema_version: 1, config_version: v, links: { get_in_touch_url: url, support_url: url } }) });
test('defaults, update, invalid values and offline cache', async () => {
  const s = mem();
  assert.deepStrictEqual(Links.current(s), Links.DEFAULTS);
  await Links.refresh(s, reply(2, 'https://example.com/a'), 1);
  assert.strictEqual(Links.current(s).support_url, 'https://example.com/a');
  await Links.refresh(s, reply(3, 'javascript:alert(1)'), 1e9);
  await Links.refresh(s, reply(1, 'https://example.com/old'), 2e9);
  await Links.refresh(s, async () => { throw new Error('offline'); }, 3e9);
  assert.strictEqual(Links.current(s).get_in_touch_url, 'https://example.com/a');
});
