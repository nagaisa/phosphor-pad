// The dithering itself, shared by the page and its worker (workers/dither.js): pixels in, pixels out.

const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5].map((v) => (v + 0.5) / 16);

/** Dither RGBA pixels `px` (w × hgt) in place, between colours F and B ([r, g, b]). */
export function ditherPixels(px, w, hgt, F, B, { levels = 2, color = 0, colorLevels = 4 } = {}) {
  // Stretch contrast a little so dark covers still show detail.
  let lo = 255; let hi = 0;
  const lum = new Float32Array(w * hgt);
  for (let i = 0, j = 0; i < px.length; i += 4, j++) {
    const l = 0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2];
    lum[j] = l; if (l < lo) lo = l; if (l > hi) hi = l;
  }
  const span = Math.max(32, hi - lo);
  const steps = Math.max(1, levels - 1);
  const cs = Math.max(1, colorLevels - 1);
  const k = Math.max(0, Math.min(1, color));
  const qc = (v, t) => Math.min(cs, Math.floor((v / 255) * cs + t)) / cs * 255; // one colour channel
  for (let y = 0, j = 0; y < hgt; y++) {
    for (let x = 0; x < w; x++, j++) {
      const v = (lum[j] - lo) / span;           // 0..1
      const t = BAYER[(y & 3) * 4 + (x & 3)];
      const q = Math.min(steps, Math.floor(v * steps + t)) / steps; // quantised with the threshold map
      const i = j * 4;
      let r = B[0] + (F[0] - B[0]) * q;
      let g = B[1] + (F[1] - B[1]) * q;
      let b = B[2] + (F[2] - B[2]) * q;
      if (k) {
        r = r * (1 - k) + qc(px[i], t) * k;
        g = g * (1 - k) + qc(px[i + 1], t) * k;
        b = b * (1 - k) + qc(px[i + 2], t) * k;
      }
      px[i] = r; px[i + 1] = g; px[i + 2] = b;
      px[i + 3] = 255;
    }
  }
}

/** Width and height for `size` pixels on the long side. */
export function fit(iw, ih, size) {
  const r = iw / ih || 1;
  return r >= 1 ? [size, Math.max(1, Math.round(size / r))] : [Math.max(1, Math.round(size * r)), size];
}
