// DOM toolkit: element builder, toasts, dialogs, form controls.
import { icon } from './icons.js';
import { api } from './api.js';

export function h(tag, props, ...children) {
  const [name, ...classes] = tag.split('.');
  const el = document.createElement(name || 'div');
  if (classes.length) el.className = classes.join(' ');
  let value;
  for (const [k, v] of Object.entries(props || {})) {
    if (v === null || v === undefined || v === false) continue;
    if (k === 'class') el.className = `${el.className} ${v}`.trim();
    else if (k === 'style' && typeof v === 'object') {
      for (const [sk, sv] of Object.entries(v)) {
        if (sv === null || sv === undefined || sv === '') continue;
        if (sk.startsWith('--')) el.style.setProperty(sk, sv); else el.style[sk] = sv;
      }
    } else if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2).toLowerCase(), v);
    else if (k === 'dataset') Object.assign(el.dataset, v);
    else if (k === 'value') value = v;
    else if (['checked', 'disabled', 'selected', 'hidden'].includes(k)) el[k] = !!v;
    else if (k === 'html') el.innerHTML = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  add(el, children);
  if (value !== undefined) el.value = value;
  return el;
}
function add(el, kids) {
  for (const c of kids) {
    if (c === null || c === undefined || c === false) continue;
    if (Array.isArray(c)) add(el, c);
    else el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
}

export const btn = (label, onClick, { cls = '', ic, title, disabled } = {}) =>
  h(`button.btn${cls ? `.${cls.split(' ').join('.')}` : ''}`, { type: 'button', onClick, title, disabled }, ic ? icon(ic, 15) : null, label);

export const iconBtn = (ic, title, onClick, extra = {}) =>
  h('button.ibtn', { type: 'button', title, 'aria-label': title, onClick, ...extra }, icon(ic, 16));

// ── toasts ──
let toasts;
export function toast(message, level = 'info', { timeout = Math.min(12000, Math.max(3200, (typeof message === 'string' ? message.length : 0) * 60)) } = {}) {
  if (!toasts) { toasts = h('div.toasts'); document.body.append(toasts); }
  const el = h(`div.toast.t-${level}`, { role: 'status', onClick: () => close() }, h('i.toast-bar'), h('span', {}, message));
  const close = () => { el.classList.add('out'); setTimeout(() => el.remove(), 200); };
  toasts.append(el);
  while (toasts.children.length > 4) toasts.firstChild.remove();
  setTimeout(close, timeout);
}

// ── pop-up menus ──
/**
 * A small menu under (or above) an anchor element. items: { label, ic, on, danger, sub, onClick } or
 * { header } or { sep: true }. Closes on pick, outside tap or Escape. Returns close().
 */
export function popMenu(anchor, items, { align = 'start', cls = '' } = {}) {
  document.querySelector('.pop')?._close?.();
  const onKey = (e) => { if (e.key === 'Escape') { e.stopPropagation(); close(); } };
  const close = () => { scrim.remove(); menu.remove(); document.removeEventListener('keydown', onKey, true); };
  const menu = h(`div.pop${cls ? `.${cls}` : ''}`, { role: 'menu' }, items.filter(Boolean).map((it) => {
    if (it.sep) return h('hr');
    if (it.header) return h('div.pop-head', {}, it.header);
    return h(`button${it.on ? '.on' : ''}${it.danger ? '.danger' : ''}`, { type: 'button', role: 'menuitem', disabled: it.disabled,
      style: it.color ? { '--c': it.color } : null,
      onClick: () => { close(); it.onClick?.(); } },
    it.color ? h('i.sw') : it.ic ? icon(it.ic, 15) : h('i.sp'), h('span.pl', {}, it.label), it.sub ? h('small', {}, it.sub) : null,
    it.on ? icon('check', 14) : null);
  }));
  menu._close = close;
  const scrim = h('div.pop-scrim', { onPointerdown: (e) => { e.preventDefault(); close(); } });
  document.body.append(scrim, menu);
  document.addEventListener('keydown', onKey, true);
  const r = anchor.getBoundingClientRect();
  const m = menu.getBoundingClientRect();
  const vw = innerWidth, vh = innerHeight;
  let left = align === 'end' ? r.right - m.width : r.left;
  left = Math.max(8, Math.min(left, vw - m.width - 8));
  let top = r.bottom + 4;
  if (top + m.height > vh - 8 && r.top - m.height - 4 > 8) top = r.top - m.height - 4;
  menu.style.left = `${left}px`;
  menu.style.top = `${Math.max(8, top)}px`;
  menu.querySelector('button:not([disabled])')?.focus({ preventScroll: true });
  return close;
}

// ── dialogs ──
/** mayClose: asked (may be async) before the user closes it with X, Escape or a tap outside; close() itself doesn't ask. */
export function modal({ title, body, actions = [], size = '', onClose, cls = '', mayClose = null }) {
  const prev = document.activeElement;
  const onKey = (e) => {
    if (e.key !== 'Escape' || document.querySelector('.pop')) return; // a menu on top closes first
    if ([...document.querySelectorAll('.scrim:not(.out)')].at(-1) !== root) return; // so does a dialog on top
    e.stopPropagation(); leave();
  };
  let asking = false;
  const leave = async () => {
    if (asking) return;
    asking = true;
    try { if (!mayClose || await mayClose()) close(); } finally { asking = false; }
  };
  const close = () => {
    root.classList.add('out');
    document.removeEventListener('keydown', onKey, true);
    setTimeout(() => root.remove(), 150);
    prev?.focus?.();
    onClose?.();
  };
  const root = h('div.scrim', { onPointerdown: (e) => { if (e.target === root) leave(); } },
    h(`div.dialog${size ? `.${size}` : ''}`, { role: 'dialog', 'aria-modal': 'true', 'aria-label': title, class: cls },
      h('header.dialog-head', {}, h('h2', {}, title), iconBtn('x', 'Close', () => leave())),
      h('div.dialog-body', {}, typeof body === 'function' ? body(() => close()) : body),
      actions.length ? h('footer.dialog-foot', {}, actions.map((a) => btn(a.label, () => a.run(close), { cls: a.primary ? 'primary' : a.danger ? 'danger' : '' }))) : null));
  document.body.append(root);
  document.addEventListener('keydown', onKey, true);
  requestAnimationFrame(() => root.querySelector('input:not([type=checkbox]),textarea')?.focus());
  return { close, leave, root };
}

/** A question with several answers: [{ label, value, primary, danger }]. Resolves to the value, or null when closed. */
export function choiceDialog(title, message, answers) {
  return new Promise((resolve) => {
    let picked = null;
    modal({ title, body: h('p.dim', {}, message), onClose: () => resolve(picked),
      actions: answers.map((a) => ({ ...a, run: (c) => { picked = a.value; c(); } })) });
  });
}

export function confirmDialog(title, message, { ok = 'Delete', danger = true } = {}) {
  return new Promise((resolve) => {
    let done = false;
    modal({ title, body: h('p.dim', {}, message), onClose: () => !done && resolve(false), actions: [
      { label: 'Cancel', run: (c) => { done = true; resolve(false); c(); } },
      { label: ok, danger, primary: !danger, run: (c) => { done = true; resolve(true); c(); } },
    ] });
  });
}

export function promptDialog(title, { label = '', value = '', ok = 'Save', help = '' } = {}) {
  return new Promise((resolve) => {
    let done = false; let close;
    const input = h('input.in', { value, onKeydown: (e) => { if (e.key === 'Enter') submit(); } });
    const submit = () => { done = true; resolve(input.value.trim()); close(); };
    ({ close } = modal({ title, body: h('label.fld', {}, label ? h('span.lbl', {}, label) : null, input, help ? h('p.help', {}, help) : null),
      onClose: () => !done && resolve(null),
      actions: [{ label: 'Cancel', run: (c) => c() }, { label: ok, primary: true, run: submit }] }));
    setTimeout(() => input.select(), 20);
  });
}

export function pickFile(accept) {
  return new Promise((resolve) => {
    const input = h('input', { type: 'file', accept, style: { display: 'none' } });
    input.addEventListener('change', () => { resolve(input.files[0] || null); input.remove(); });
    document.body.append(input);
    input.click();
  });
}

// ── form controls ──
export function segmented(options, value, onChange, { small = false } = {}) {
  const wrap = h(`div.seg${small ? '.small' : ''}`, { role: 'radiogroup' });
  const paint = (cur) => wrap.replaceChildren(...options.map((o) => h(`button${o.value === cur ? '.on' : ''}`, {
    type: 'button', role: 'radio', 'aria-checked': String(o.value === cur), title: o.title || o.label,
    onClick: () => { paint(o.value); onChange(o.value); },
  }, o.icon ? icon(o.icon, 14) : null, o.label ? h('span', {}, o.label) : null)));
  paint(value);
  return wrap;
}

export function colorInput(value, onChange, { allowEmpty = true } = {}) {
  const sw = h('input.sw', { type: 'color', value: value || '#000000', onInput: (e) => { txt.value = e.target.value; wrap.classList.remove('empty'); onChange(e.target.value); } });
  const txt = h('input.in.mono', { value: value || '', placeholder: allowEmpty ? 'auto' : '#000000', spellcheck: 'false',
    onChange: (e) => {
      const v = e.target.value.trim();
      if (!v && allowEmpty) { wrap.classList.add('empty'); onChange(''); } else if (/^#[0-9a-f]{6}$/i.test(v)) { sw.value = v; wrap.classList.remove('empty'); onChange(v); }
    } });
  const wrap = h(`div.color${value ? '' : '.empty'}`, {}, h('span.chip', {}, sw), txt,
    allowEmpty ? iconBtn('x', 'Clear', () => { txt.value = ''; wrap.classList.add('empty'); onChange(''); }, { class: 'clear' }) : null);
  return wrap;
}

const MOD_KEYS = { Control: 'ctrl', Shift: 'shift', Alt: 'alt', Meta: 'super' };
const PAD_KEYS = { Add: 'plus', Subtract: 'minus', Multiply: 'multiply', Divide: 'divide', Decimal: 'dot', Enter: 'enter' };
const SYMBOL_KEYS = { Minus: '-', Equal: '=', BracketLeft: '[', BracketRight: ']', Semicolon: ';', Quote: "'", Backquote: '`', Backslash: '\\', Comma: ',', Period: '.', Slash: '/' };
function hotkeyInput(value, onChange, placeholder) {
  const input = h('input.in.mono', { value: value || '', placeholder: placeholder || 'ctrl+shift+m', autocomplete: 'off', onInput: (e) => onChange(e.target.value) });
  let rec = false; let alone = '';
  const b = btn('Record', () => { rec = !rec; b.lastChild.textContent = rec ? 'Press keys…' : 'Record'; b.classList.toggle('primary', rec); if (rec) input.focus(); }, { cls: 'sm' });
  input.addEventListener('keydown', (e) => {
    if (!rec) return;
    e.preventDefault();
    if (MOD_KEYS[e.key]) { alone = MOD_KEYS[e.key]; return; } // on its own when it's let go with nothing else pressed
    alone = '';
    const parts = [e.ctrlKey && 'ctrl', e.shiftKey && 'shift', e.altKey && 'alt', e.metaKey && 'super'].filter(Boolean);
    const map = { ' ': 'space', Escape: 'esc', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'enter', PrintScreen: 'print' };
    // the numpad's keys are their own; symbols go by the key they're on ("/" for "?")
    const pad = /^Numpad(\d|Add|Subtract|Multiply|Divide|Decimal|Enter)$/.exec(e.code)?.[1];
    parts.push(pad ? `kp${PAD_KEYS[pad] || pad}` : map[e.key] || SYMBOL_KEYS[e.code] || (e.code.startsWith('Key') ? e.code.slice(3).toLowerCase() : e.code.startsWith('Digit') ? e.code.slice(5) : e.key.toLowerCase()));
    got(parts.join('+'));
  });
  input.addEventListener('keyup', (e) => { if (rec && alone && MOD_KEYS[e.key] === alone) got(alone); });
  const got = (keys) => { input.value = keys; onChange(keys); rec = false; alone = ''; b.lastChild.textContent = 'Record'; b.classList.remove('primary'); };
  return h('div.row', {}, input, b);
}

/**
 * A form control for a field description:
 * { key, label, type, default, options, placeholder, help, min, max, suggest, only: { otherKey: [values it shows for] } }
 */
export function field(def, value, onChange, { pages = [], looks = [], suggest, custom } = {}) {
  const v = value ?? def.default ?? (def.type === 'toggle' ? false : '');
  const id = `f${Math.random().toString(36).slice(2, 8)}`;
  let ctl;
  switch (def.type) {
    case 'textarea':
      ctl = h('textarea.in.mono', { id, rows: 3, placeholder: def.placeholder || '', value: v, onInput: (e) => onChange(e.target.value) });
      break;
    case 'number':
      ctl = h('input.in', { id, type: 'number', min: def.min, max: def.max, step: def.step || 'any', value: v,
        onInput: (e) => onChange(e.target.value === '' ? '' : Number(e.target.value)) });
      break;
    case 'range': {
      const out = h('output.mono', {}, `${v}${def.unit || ''}`);
      ctl = h('div.row', {}, h('input.range', { id, type: 'range', min: def.min ?? 0, max: def.max ?? 100, step: def.step || 1, value: v,
        onInput: (e) => { out.textContent = `${e.target.value}${def.unit || ''}`; onChange(Number(e.target.value)); } }), out);
      break;
    }
    case 'select': {
      const opts = (def.options || []).map((o) => (typeof o === 'object' ? o : { value: o, label: o }));
      const sel = h('select.in', { id, value: v, onChange: (e) => onChange(e.target.value) }, opts.map((o) => h('option', { value: o.value }, o.label)));
      ctl = sel;
      if (def.suggest && suggest) {
        // options from the server (e.g. the files in a folder); the saved choice stays even if it's gone
        const fill = async () => {
          const got = await suggest(def.key).catch(() => []);
          const now = sel.value || v;
          const list = [...opts, ...got];
          if (now && !list.some((o) => o.value === now)) list.unshift({ value: now, label: `${now} (not found)` });
          if (!now && list.length && list[0].value !== '') list.unshift({ value: '', label: '— choose —' });
          sel.replaceChildren(...list.map((o) => h('option', { value: o.value }, o.label)));
          sel.value = now;
        };
        fill();
        if (def.rescan) {
          ctl = h('div.row', {}, sel, btn('Rescan', async (e) => {
            const b = e.currentTarget; b.disabled = true;
            try {
              const r = await api('GET', def.rescan);
              await fill();
              if (r?.message) toast(r.message, 'success');
            } catch (err) { toast(err.message, 'error'); } finally { b.disabled = false; }
          }, { cls: 'sm', ic: 'refresh', title: 'Look in the folder again' }));
        }
      }
      break;
    }
    case 'button': // runs something on the server (GET def.from) and shows its message; stores nothing
      ctl = btn(def.button || def.label || 'Run', async (e) => {
        const b = e.currentTarget; b.disabled = true;
        try {
          const r = await api('GET', def.from);
          if (r?.error) throw new Error(r.error);
          toast(r?.message || 'Done', 'success');
        } catch (err) { toast(err.message, 'error'); } finally { b.disabled = false; }
      }, { cls: 'sm', ic: def.icon || 'refresh' });
      break;
    case 'page':
      ctl = h('select.in', { id, value: v, onChange: (e) => onChange(e.target.value) },
        h('option', { value: '' }, '— choose a page —'), pages.map((p) => h('option', { value: p.id }, p.label || p.name)));
      break;
    case 'look':
      ctl = h('select.in', { id, value: v, onChange: (e) => onChange(e.target.value) },
        h('option', { value: '' }, looks.length ? '— choose a look —' : 'No saved looks yet (Settings → Look)'), looks.map((l) => h('option', { value: l.id }, l.name)));
      break;
    case 'capture': { // remembers how something is right now; the server describes it, with a "summary" to show
      const text = h('p.help.cap-sum', {}, v?.summary || 'Nothing saved yet');
      ctl = h('div.cap', {}, text, btn(def.button || 'Use the current one', async (e) => {
        const b = e.currentTarget; b.disabled = true;
        try {
          const now = await api('GET', def.from);
          if (now.error) throw new Error(now.error);
          text.textContent = now.summary || 'Saved'; onChange(now); toast('Saved in this key', 'success');
        } catch (err) { toast(err.message, 'error'); } finally { b.disabled = false; }
      }, { cls: 'sm', ic: 'download' }));
      break;
    }
    case 'toggle':
      return h('label.toggle-row', { for: id },
        h('span', {}, h('span.lbl', {}, def.label), def.help ? h('span.help', {}, def.help) : null),
        h('span.switch', {}, h('input', { id, type: 'checkbox', checked: !!v, onChange: (e) => onChange(e.target.checked) }), h('i')));
    case 'color':
      ctl = colorInput(v, onChange);
      break;
    case 'hotkey':
      ctl = hotkeyInput(v, onChange, def.placeholder);
      break;
    case 'text': case 'password': case undefined: case '': {
      const list = def.suggest ? `${id}l` : null;
      ctl = h('div', {}, h('input.in', { id, type: def.type === 'password' ? 'password' : 'text', placeholder: def.placeholder || '', value: v,
        list, autocomplete: 'off', onInput: (e) => onChange(e.target.value),
        onFocus: list && suggest ? async () => {
          const opts = await suggest(def.key).catch(() => []);
          document.getElementById(list)?.replaceChildren(...opts.map((o) => h('option', { value: o.value }, o.label !== o.value ? o.label : null)));
        } : null }), list ? h('datalist', { id: list }) : null);
      break;
    }
    default:
      ctl = custom ? custom(def, v, onChange) : h('p.help', {}, 'This setting needs a newer version of this page: reload it.');
  }
  return h('div.fld', {}, def.label ? h('label.lbl', { for: id }, def.label) : null, ctl, def.help ? h('span.help', {}, def.help) : null);
}

/** The CRT glass laid over a screen: scanlines and curve (in CSS), film grain and a rolling bar. */
export const crtGlass = () => h('div.crt', { 'aria-hidden': 'true' }, h('i.crt-grain'), h('i.crt-roll'));
