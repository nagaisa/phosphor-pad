// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ hexColor, background }) {
  // Stars: a starfield drifting towards you
  const stars = {
    every: 50,
    setup: (ctx, W, H) => Array.from({ length: Math.round((W * H) / 9000) + 40 }, () => ({ x: Math.random() * 2 - 1, y: Math.random() * 2 - 1, z: Math.random() })),
    draw(ctx, W, H, t, pts) {
      ctx.fillStyle = t.background; ctx.fillRect(0, 0, W, H);
      const cx = W / 2; const cy = H / 2; const reach = Math.max(W, H) * 0.6;
      for (const p of pts) {
        p.z -= 0.0035;
        if (p.z <= 0.02) { p.x = Math.random() * 2 - 1; p.y = Math.random() * 2 - 1; p.z = 1; }
        const sx = cx + (p.x / p.z) * reach * 0.5; const sy = cy + (p.y / p.z) * reach * 0.5;
        if (sx < 0 || sy < 0 || sx > W || sy > H) { p.z = 1; continue; }
        const near = 1 - p.z;
        ctx.globalAlpha = 0.15 + near * 0.85;
        ctx.fillStyle = near > 0.75 ? (hexColor(t.accent2) || t.accent) : t.accent;
        const s = 0.6 + near * 2.2;
        ctx.fillRect(sx, sy, s, s);
      }
      ctx.globalAlpha = 1;
    },
  };

  background('stars', stars);
}
