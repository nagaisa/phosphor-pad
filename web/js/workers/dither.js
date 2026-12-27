// Dithers album art away from the page's main thread, so a song change doesn't stutter the deck.
// In: { id, src, size, F, B, opts }. Out: { id, blob } (a PNG) or { id, error }.
import { ditherPixels, fit } from './dither-core.js';

self.onmessage = async ({ data: { id, src, size, F, B, opts } }) => {
  try {
    const res = await fetch(src);
    if (!res.ok) throw new Error(`image ${res.status}`);
    const bmp = await createImageBitmap(await res.blob());
    const [w, hgt] = fit(bmp.width, bmp.height, size);
    const cv = new OffscreenCanvas(w, hgt);
    const ctx = cv.getContext('2d', { willReadFrequently: true });
    ctx.drawImage(bmp, 0, 0, w, hgt);
    bmp.close();
    const img = ctx.getImageData(0, 0, w, hgt);
    ditherPixels(img.data, w, hgt, F, B, opts);
    ctx.putImageData(img, 0, 0);
    self.postMessage({ id, blob: await cv.convertToBlob({ type: 'image/png' }) });
  } catch (err) {
    self.postMessage({ id, error: String(err?.message || err) });
  }
};
