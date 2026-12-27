// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, theme, background, idle }) {
  // Rain: slow columns of hex digits falling behind the keys
  const CHARS = '0123456789ABCDEF<>/\\|=+*:';

  const rain = {
    every: 80, // ~12 frames a second is plenty
    setup(ctx, W, H) {
      const fs = Math.max(12, Math.round(Math.min(W, H) / 40));
      return { fs, cols: Array.from({ length: Math.ceil(W / fs) }, () => Math.random() * -H / fs), font: `${fs}px ${getComputedStyle(document.body).getPropertyValue('--mono')}` };
    },
    draw(ctx, W, H, t, { fs, cols, font }) {
      ctx.fillStyle = t.background; ctx.globalAlpha = 0.16; ctx.fillRect(0, 0, W, H); ctx.globalAlpha = 1;
      ctx.fillStyle = t.accent; ctx.font = font;
      cols.forEach((y, i) => {
        if (y > 0) ctx.fillText(CHARS[(Math.random() * CHARS.length) | 0], i * fs, y * fs);
        cols[i] = y * fs > H && Math.random() > 0.96 ? Math.random() * -20 : y + (i % 3 ? 0.5 : 1);
      });
    },
  };

  // Falling code behind the clock on the idle screen
  function fallingCode({ still }) {
    if (still) return {};
    const canvas = h('canvas.id-rain');
    const { accent, background } = theme();
    let cols = [];
    const start = () => {
      if (!canvas.isConnected) return;
      setTimeout(() => requestAnimationFrame(start), 70); // a timer: not woken on every screen refresh
      const ctx = canvas.getContext('2d');
      const W = canvas.clientWidth; const H = canvas.clientHeight; const fs = Math.max(14, Math.round(Math.min(W, H) / 34));
      if (canvas.width !== W || canvas.height !== H) { canvas.width = W; canvas.height = H; cols = Array.from({ length: Math.ceil(W / fs) }, () => Math.random() * -H / fs); }
      ctx.globalAlpha = 0.12; ctx.fillStyle = background; ctx.fillRect(0, 0, W, H);
      ctx.globalAlpha = 0.75; ctx.fillStyle = accent; ctx.font = `${fs}px monospace`;
      cols.forEach((y, i) => {
        if (y > 0) ctx.fillText(CHARS[(Math.random() * CHARS.length) | 0], i * fs, y * fs);
        cols[i] = y * fs > H && Math.random() > 0.96 ? Math.random() * -20 : y + (i % 3 ? 0.6 : 1);
      });
    };
    return { behind: canvas, start };
  }

  background('rain', rain);
  idle('rain', fallingCode);
}
