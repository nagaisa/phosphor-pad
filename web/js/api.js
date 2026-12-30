// HTTP + WebSocket.
export class ApiError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}

export async function api(method, url, body, { raw = false, type } = {}) {
  const init = { method, headers: {}, credentials: 'same-origin' };
  if (body !== undefined) {
    if (raw) { init.body = body; init.headers['content-type'] = type || body.type || 'application/octet-stream'; }
    else { init.body = JSON.stringify(body); init.headers['content-type'] = 'application/json'; }
  }
  let res;
  try { res = await fetch(url, init); } catch { throw new ApiError(0, 'Can’t reach Phosphor. Is it still running?'); }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = { error: text }; }
  if (!res.ok) throw new ApiError(res.status, data?.error || `Request failed (${res.status})`);
  return data;
}

/** Tell the computer about a problem on this device; it goes in the server log (Settings → Device). */
let reported = 0;
export function reportProblem(message) {
  if (++reported > 20) return; // enough for one page load
  fetch('/api/debug/client', { method: 'POST', credentials: 'same-origin', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ message: String(message).slice(0, 400) }) }).catch(() => {});
}

export class Socket {
  constructor({ onMessage, onStatus, onBinary, onSend }) {
    Object.assign(this, { onMessage, onStatus, onBinary, onSend, delay: 400, ws: null, stopped: false });
    this.rx = { text: 0, binary: 0, bytes: 0 }; // received, for the debug overlay
    this.connects = 0;
    this.failed = 0;  // attempts since the link was lost
    this.nextAt = 0;  // when the next one starts (ms)
    this.timer = 0;
    this.heard = 0;   // last message
    this.asked = 0;   // when we asked a silent server whether it's there
    setInterval(() => this.check(), 4000);
  }
  connect() {
    this.stopped = false;
    const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`);
    ws.binaryType = 'arraybuffer'; // visualizer frames
    this.ws = ws;
    this.began = Date.now();
    ws.onopen = () => { this.heard = Date.now(); this.asked = 0; this.delay = 400; this.failed = 0; this.connects++; this.onStatus(true); };
    ws.onmessage = (e) => {
      this.heard = Date.now();
      if (typeof e.data === 'string') {
        this.rx.text++; this.rx.bytes += e.data.length;
        try { this.onMessage(JSON.parse(e.data)); } catch (err) { console.error(err); reportProblem(`message: ${err.message}`); }
      } else {
        this.rx.binary++; this.rx.bytes += e.data.byteLength;
        try { this.onBinary?.(e.data); } catch (err) { console.error(err); }
      }
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      if (!this.stopped) {
        this.failed++;
        this.nextAt = Date.now() + this.delay;
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.connect(), this.delay);
        this.delay = Math.min(this.delay * 1.6, 5000);
      }
      this.onStatus(false);
    };
  }
  /** A computer that loses power or network doesn't close the connection; it just goes silent. Ask, then give up on it. */
  check() {
    if (this.stopped) return;
    const now = Date.now();
    if (this.ws?.readyState === 0 && now - this.began > 8000) { this.drop(); return; } // nobody answers
    if (this.ws?.readyState !== 1) return;
    if (this.heard >= this.asked && now - this.heard < 8000) return;
    if (!this.asked || this.heard >= this.asked) { this.asked = now; this.send({ t: 'ping', c: performance.now() }); return; }
    if (now - this.asked < 7000) return;
    this.drop();
  }
  drop() {
    const { ws } = this; const closed = ws.onclose;
    ws.onclose = null;
    ws.close();
    closed();
  }
  /** Try again now instead of waiting. */
  retry() {
    if (this.stopped) return;
    clearTimeout(this.timer);
    this.nextAt = 0;
    const old = this.ws;
    this.connect();
    old?.close();
  }
  send(msg) {
    if (this.ws?.readyState !== 1) return false;
    this.ws.send(JSON.stringify(msg));
    this.onSend?.(msg);
    return true;
  }
  close() { this.stopped = true; this.ws?.close(); }
}
