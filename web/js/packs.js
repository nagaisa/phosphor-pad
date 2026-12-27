// Styles and looks: everything Settings → Look can choose from. A few come with the web app (defined by
// the module that draws them); the rest come from theme packs, which are folders the computer hands out
// (docs/THEMEPACKS.md). Packs come and go while the deck runs.

/** What there can be styles for. Must match KINDS in src/packs.rs. */
const KINDS = ['keyStyle', 'bgStyle', 'frame', 'readout', 'faderStyle', 'pressFx', 'bootStyle', 'alert', 'idle', 'dancer'];

const own = Object.fromEntries(KINDS.map((k) => [k, []]));      // Phosphor's own styles
const ownMatch = [];                                            // … and its "Match the look" rules
const drawn = Object.fromEntries(KINDS.map((k) => [k, new Map()])); // kind → value → what draws it
let packs = [];    // the computer's list, as it came
let loaded = [];   // the packs in use: { id, base, pack, link, vars, parts: 'kind/value' → what draws it }

/** Phosphor's own styles of one kind: [{ value, label, … }]. */
export function define(kind, styles) { own[kind].push(...styles); }
/** What draws a style, for the kinds that need more than CSS. */
export function drawWith(kind, value, how) { drawn[kind].set(value, how); }
/** A "Match the look" rule: { boot or alert, order, when }. */
export function defineMatch(...rules) { ownMatch.push(...rules); }

const from = (kind) => loaded.flatMap((l) => l.pack.styles?.[kind] || []);
/** Every style of a kind there is now: [{ value, label, … }]. */
export const styles = (kind) => [...own[kind], ...from(kind)];
/** One style, or undefined if there's none by that name (its pack may be off or removed). */
export const styleOf = (kind, value) => styles(kind).find((s) => s.value === value);
/** `value` if there is such a style, else `otherwise`. */
export const known = (kind, value, otherwise) => (styleOf(kind, value) ? value : otherwise);
/** What draws a style, or undefined. */
export function drawer(kind, value) {
  if (!styleOf(kind, value)) return undefined;
  for (const l of loaded) if (l.parts.has(`${kind}/${value}`)) return l.parts.get(`${kind}/${value}`);
  return drawn[kind].get(value);
}

/** Whether a theme fits a rule's conditions: any one of `when`, with everything in it true. */
function fits(theme, when) {
  const is = (v, want) => (Array.isArray(want) ? want.includes(v) : want && typeof want === 'object' ? Number(v) >= want.min : v === want);
  return (when || []).some((all) => Object.entries(all).every(([k, want]) => is(theme[k], want)));
}
/** "Match the look": the boot screen or alert (`what`) that suits a theme, or undefined. */
export function matching(what, theme) {
  const kind = what === 'boot' ? 'bootStyle' : 'alert';
  return [...ownMatch, ...loaded.flatMap((l) => l.pack.match || [])].filter((m) => m[what] && styleOf(kind, m[what]))
    .sort((a, b) => (a.order ?? 1000) - (b.order ?? 1000)).find((m) => fits(theme, m.when))?.[what];
}

/** The packs in use, for their looks. */
export const packsInUse = () => loaded.map((l) => l.pack);
/** Every pack there is, on or off. */
export const allPacks = () => packs;
/** CSS variables packs work out from the theme. */
export function packVars(theme) { return Object.assign({}, ...loaded.map((l) => { try { return l.vars?.(theme) || {}; } catch (err) { problem(l.pack, err); return {}; } })); }

// ── loading ──

let kit = null; let problem = (p, err) => console.error(`theme pack ${p.id}:`, err);
/** kit.js gives what a pack's script can use, and what to do with an error in one. */
export function useKit(k, onProblem) { kit = k; problem = (p, err) => onProblem(`theme pack ${p.id}: ${err?.message || err}`); }

const changed = new Set();
/** fn() runs after packs came or went. */
export function onPacks(fn) { changed.add(fn); }

const links = () => [...document.querySelectorAll('link[data-pack]')];
function styleSheet(p) {
  if (!p.css) return null;
  const href = `${p.base}style.css`;
  const there = links().find((l) => l.getAttribute('href') === href); // the start page already has the ones in use
  if (there) return { el: there, ready: null };
  const el = document.createElement('link');
  el.rel = 'stylesheet'; el.href = href; el.dataset.pack = p.id;
  const ready = new Promise((done) => { el.onload = done; el.onerror = () => { problem(p, 'its style.css didn’t load'); done(); }; });
  document.head.append(el);
  return { el, ready };
}

async function load(p) {
  const l = { id: p.id, base: p.base, pack: p, link: null, vars: null, parts: new Map() };
  const css = styleSheet(p);
  l.link = css?.el || null;
  if (p.js) {
    try {
      const m = await import(`${p.base}pack.js`);
      const part = (kind) => (value, how) => l.parts.set(`${kind}/${value}`, how);
      m.default({ ...kit, file: (path) => p.base + path, vars: (fn) => { l.vars = fn; },
        boot: part('bootStyle'), alert: part('alert'), background: part('bgStyle'), press: part('pressFx'), readout: part('readout'), idle: part('idle'), dancer: part('dancer') });
    } catch (err) { problem(p, err); } // what its style.css does still works
  }
  await css?.ready;
  return l;
}

let queue = Promise.resolve();
/** Use these packs (the computer's list): new ones load, ones that are off or gone unload. */
export function setPacks(list) {
  queue = queue.then(() => apply(list || [])).catch((err) => console.error(err));
  return queue;
}
async function apply(list) {
  if (JSON.stringify(list) === JSON.stringify(packs)) return;
  const want = list.filter((p) => p.enabled);
  const next = await Promise.all(want.map((p) => {
    const l = loaded.find((x) => x.base === p.base);
    return l ? { ...l, pack: p } : load(p);
  }));
  packs = list;
  loaded = next;
  for (const el of links()) if (!loaded.some((l) => l.link === el)) el.remove();
  for (const fn of changed) fn();
}
