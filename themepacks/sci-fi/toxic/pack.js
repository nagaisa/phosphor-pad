// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ vars }) {
  /** Circuit-board background: traces and pads, in the phosphor colour. */
  function circuit(color) {
    const c = /^#[0-9a-f]{6}$/i.test(color) ? color : '#33ff66';
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" fill="none" stroke="${c}" stroke-opacity=".14" stroke-width="1.5">`
      + '<path d="M0 30h30l15 15h40M85 45v30l15 15h20M60 0v20l-10 10M30 120V95l15-15h30M120 60h-20l-10-10V30M0 90h15l10 10v20"/>'
      + `<g fill="${c}" fill-opacity=".2" stroke="none"><circle cx="45" cy="45" r="3"/><circle cx="85" cy="75" r="3"/><circle cx="50" cy="30" r="2.5"/><circle cx="75" cy="80" r="2.5"/><circle cx="90" cy="30" r="2.5"/><circle cx="25" cy="100" r="2.5"/></g></svg>`;
    return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
  }

  vars((t) => ({ '--circuit': circuit(t.accent) }));
}
