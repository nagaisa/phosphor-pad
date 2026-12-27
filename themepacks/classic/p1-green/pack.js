// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, boot }) {
  function tube() {
    return { body: [h('div.bu-line'), h('div.bu-glow')], steps: [[1500, () => {}]], clear: true };
  }

  boot('tube', tube);
}
