// Runs in the page's own world before its scripts: what `logs` and `network`
// read. The page can see and fake this; it is a developer's console, not a proof.
(() => {
  const port = window.webkit?.messageHandlers?.chorusLog;
  if (!port) return;
  const text = v => {
    if (typeof v === 'string') return v;
    if (v instanceof Error) return v.stack ? `${v.name}: ${v.message}\n${v.stack}` : String(v);
    try { return JSON.stringify(v) ?? String(v); } catch { return String(v); }
  };
  const send = o => { try { port.postMessage(o); } catch {} };
  const say = (level, s) => send({ kind: 'log', level, text: s.slice(0, 2000) });
  for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
    const was = console[level];
    console[level] = function (...a) { say(level, a.map(text).join(' ')); return was.apply(this, a); };
  }
  addEventListener('error', e => {
    if (e.target && e.target !== window) say('error', `could not load ${e.target.src || e.target.href || e.target.tagName}`);
    else say('error', `${e.message} (${e.filename}:${e.lineno}:${e.colno})${e.error?.stack ? '\n' + e.error.stack : ''}`);
  }, true);
  addEventListener('unhandledrejection', e => say('error', `unhandled rejection: ${text(e.reason)}`));
  // Bodies only for sites on this machine: elsewhere they hold the person's data.
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname) || location.hostname.endsWith('.localhost');
  const readable = t => /json|text|xml|javascript|urlencoded/.test(t ?? '');
  const net = o => send({ kind: 'net', ...o });
  const wasFetch = window.fetch;
  if (wasFetch) window.fetch = async function (input, init) {
    const at = performance.now(), method = (init?.method ?? input?.method ?? 'GET').toUpperCase(), url = String(new URL(input?.url ?? input, location.href));
    const sent = local && typeof init?.body === 'string' ? init.body.slice(0, 4000) : '';
    try {
      const r = await wasFetch.apply(this, arguments);
      const ms = Math.round(performance.now() - at);
      if (local && readable(r.headers.get('content-type')) && !/event-stream/.test(r.headers.get('content-type')))
        r.clone().text().then(b => net({ method, url, status: r.status, ms, sent, body: b.slice(0, 4000) }), () => net({ method, url, status: r.status, ms, sent }));
      else net({ method, url, status: r.status, ms, sent });
      return r;
    } catch (e) { net({ method, url, status: 0, ms: Math.round(performance.now() - at), sent, body: String(e) }); throw e; }
  };
  const open = XMLHttpRequest.prototype.open, start = XMLHttpRequest.prototype.send;
  const calls = new WeakMap();
  XMLHttpRequest.prototype.open = function (m, u) { try { calls.set(this, { method: String(m).toUpperCase(), url: String(new URL(u, location.href)) }); } catch {} return open.apply(this, arguments); };
  XMLHttpRequest.prototype.send = function (b) {
    const call = calls.get(this), at = performance.now();
    if (call) this.addEventListener('loadend', () => {
      const body = local && ['', 'text'].includes(this.responseType) ? this.responseText.slice(0, 4000) : '';
      net({ ...call, status: this.status, ms: Math.round(performance.now() - at), sent: local && typeof b === 'string' ? b.slice(0, 4000) : '', body });
    });
    return start.apply(this, arguments);
  };
})();
