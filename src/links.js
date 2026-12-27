(function (g) {
  const DEFAULTS = { get_in_touch_url: 'https://aethryon-labs.sh010.workers.dev/', support_url: 'https://aethryon-labs.sh010.workers.dev/support/' };
  const API = 'https://aus-update-server.anfat-ahmed.workers.dev/v1/links', KEY = 'aus.links';
  const safe = u => {
    try {
      const x = new URL(u);
      return x.protocol === 'https:' && !x.username && !x.password && x.hostname.includes('.') &&
        !/^(\d+\.){3}\d+$|^\[|\.(local|localhost)$/.test(x.hostname);
    } catch { return false; }
  };
  const valid = (d, min) => !!d && d.schema_version === 1 && Number.isInteger(d.config_version) && d.config_version >= Math.max(1, min) &&
    !!d.links && safe(d.links.get_in_touch_url) && safe(d.links.support_url);
  const cached = store => {
    try { const c = JSON.parse(store.getItem(KEY)); return valid(c.doc, 1) ? c : null; } catch { return null; }
  };
  const current = store => cached(store)?.doc.links ?? DEFAULTS;
  async function refresh(store, get = fetch, now = Date.now()) {
    const c = cached(store);
    if (c && now - c.at < 6 * 3600e3) return;
    try {
      const r = await get(API);
      const text = r.ok ? await r.text() : '';
      if (!text || text.length > 8192) return;
      const doc = JSON.parse(text);
      if (valid(doc, c ? c.doc.config_version : 1)) store.setItem(KEY, JSON.stringify({ doc, at: now }));
    } catch { /* keep the previous copy */ }
  }
  g.Links = { current, refresh, DEFAULTS };
})(globalThis);
