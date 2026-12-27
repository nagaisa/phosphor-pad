// A small GIF reader and player: decodes every frame ourselves, so an animated GIF can be drawn
// through the pixel filters frame by frame on any browser (drawing an <img> GIF onto a canvas
// gives the first frame only in some browsers).

/** Read a GIF file into frames: { width, height, frames: [{ x, y, w, h, idx, pal, tr, delay, disposal }] }.
 *  Returns null when it isn't a GIF. */
export function decodeGif(buf) {
  const b = new Uint8Array(buf);
  if (b.length < 13 || String.fromCharCode(b[0], b[1], b[2]) !== 'GIF') return null;
  let p = 6;
  const u16 = () => { const v = b[p] | (b[p + 1] << 8); p += 2; return v; };
  const width = u16(), height = u16();
  const flags = b[p++]; p += 2; // background colour, aspect
  const table = (n) => { const t = b.subarray(p, p + n * 3); p += n * 3; return t; };
  const gct = flags & 0x80 ? table(2 << (flags & 7)) : null;
  const frames = [];
  let gce = { delay: 100, tr: -1, disposal: 0 };
  const blocks = () => { // concatenated sub-blocks
    const parts = []; let n = 0;
    while (p < b.length) { const len = b[p++]; if (!len) break; parts.push(b.subarray(p, p + len)); n += len; p += len; }
    const out = new Uint8Array(n); let o = 0;
    for (const x of parts) { out.set(x, o); o += x.length; }
    return out;
  };
  while (p < b.length) {
    const t = b[p++];
    if (t === 0x3b) break; // trailer
    if (t === 0x21) { // extension
      const label = b[p++];
      if (label === 0xf9) {
        const d = blocks();
        gce = { disposal: (d[0] >> 2) & 7, delay: ((d[1] | (d[2] << 8)) * 10) || 100, tr: d[0] & 1 ? d[3] : -1 };
      } else blocks();
    } else if (t === 0x2c) { // image
      const x = u16(), y = u16(), w = u16(), h = u16();
      const f = b[p++];
      const pal = f & 0x80 ? table(2 << (f & 7)) : gct;
      const minCode = b[p++];
      let idx = lzw(blocks(), minCode, w * h);
      if (f & 0x40) idx = deinterlace(idx, w, h);
      if (pal) frames.push({ x, y, w, h, idx, pal, ...gce, delay: Math.max(20, gce.delay) });
      gce = { delay: 100, tr: -1, disposal: 0 };
    } else break; // damaged file: keep what we have
  }
  return frames.length ? { width, height, frames } : null;
}

function lzw(data, minCode, size) {
  const out = new Uint8Array(size);
  const clear = 1 << minCode, eoi = clear + 1;
  const prefix = new Int16Array(4096), suffix = new Uint8Array(4096), first = new Uint8Array(4096), len = new Uint16Array(4096);
  for (let i = 0; i < clear; i++) { prefix[i] = -1; suffix[i] = i; first[i] = i; len[i] = 1; }
  let codeSize = minCode + 1, next = eoi + 1, prev = -1, o = 0, bits = 0, acc = 0, i = 0;
  const stack = new Uint8Array(4096);
  while (o < size) {
    while (bits < codeSize) { if (i >= data.length) return out; acc |= data[i++] << bits; bits += 8; }
    const code = acc & ((1 << codeSize) - 1); acc >>= codeSize; bits -= codeSize;
    if (code === clear) { codeSize = minCode + 1; next = eoi + 1; prev = -1; continue; }
    if (code === eoi) break;
    let c = code;
    if (prev !== -1 && next < 4096) {
      const known = code < next;
      prefix[next] = prev;
      first[next] = first[prev];
      suffix[next] = known ? first[code] : first[prev];
      len[next] = len[prev] + 1;
      next++;
      if (next === 1 << codeSize && codeSize < 12) codeSize++;
    } else if (code >= next) break; // damaged
    // write the string for c, back to front
    let n = len[c];
    for (let k = n - 1; k >= 0; k--) { stack[k] = suffix[c]; c = prefix[c]; }
    for (let k = 0; k < n && o < size; k++) out[o++] = stack[k];
    prev = code;
  }
  return out;
}

function deinterlace(idx, w, h) {
  const out = new Uint8Array(idx.length);
  let row = 0;
  for (const [start, step] of [[0, 8], [4, 8], [2, 4], [1, 2]]) {
    for (let y = start; y < h; y += step) out.set(idx.subarray(row * w, ++row * w), y * w);
  }
  return out;
}

/** Plays decoded frames into a full-size RGBA canvas. `step(now)` moves on when a frame's time is up
 *  and returns true when the picture changed. */
export function gifPlayer(gif) {
  const { width: W, height: H, frames } = gif;
  const cv = Object.assign(document.createElement('canvas'), { width: W, height: H });
  const ctx = cv.getContext('2d');
  const img = ctx.createImageData(W, H);
  const px = img.data;
  let at = -1, due = 0, saved = null;
  const draw = (f) => {
    if (f.disposal === 3) saved = px.slice();
    const { pal, tr, idx } = f;
    for (let yy = 0; yy < f.h; yy++) {
      const y = f.y + yy; if (y >= H) break;
      for (let xx = 0; xx < f.w; xx++) {
        const x = f.x + xx; if (x >= W) break;
        const c = idx[yy * f.w + xx]; if (c === tr) continue;
        const o = (y * W + x) * 4, q = c * 3;
        px[o] = pal[q]; px[o + 1] = pal[q + 1]; px[o + 2] = pal[q + 2]; px[o + 3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
  };
  const dispose = (f) => {
    if (f.disposal === 2) {
      for (let y = f.y; y < Math.min(H, f.y + f.h); y++) px.fill(0, (y * W + f.x) * 4, (y * W + Math.min(W, f.x + f.w)) * 4);
    } else if (f.disposal === 3 && saved) px.set(saved);
  };
  return {
    canvas: cv,
    frames: frames.length,
    step(now) {
      if (at >= 0 && now < due) return false;
      if (at >= 0) dispose(frames[at]);
      at = (at + 1) % frames.length;
      if (at === 0) { px.fill(0); saved = null; }
      draw(frames[at]);
      // running far behind (a hidden tab): start the clock again rather than racing to catch up
      due = now - due > 1000 ? now + frames[at].delay : Math.max(due, now - 1000) + frames[at].delay;
      return true;
    },
  };
}
