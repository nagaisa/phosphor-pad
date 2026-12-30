// The layout tabs in the deck's top bar. The strip stays put when the layout changes: it's only redrawn when
// the tabs themselves change, and only scrolls when the open layout's tab isn't in view.
import { S } from './store.js';
import { h, popMenu } from './ui.js';
import { icon } from './icons.js';
import { tabList, layoutOf } from './tabs.js';

/** Every layout in the order of its tab, those in folders included. */
export const tabOrder = (d) => tabList(d).flatMap((e) => (e.folder ? e.pages : [e]));

const PEEK = 44; // how much of the neighbouring tab shows beside the open one, so you can see there's more
let kept = 0;    // where the strip was scrolled to, for when the deck is made anew (after the editor)
let keptAt = null; // the layout that was open then

/** The strip. render() after anything changed; `go` opens a page. */
export function createLayoutBar(go) {
  const nav = h('nav.lb-looks.lb-tabs', { 'aria-label': 'Layouts', hidden: true });
  let sig = ''; let cur = keptAt;

  const edges = () => {
    const end = nav.scrollWidth - nav.clientWidth;
    nav.classList.toggle('more-l', nav.scrollLeft > 2);
    nav.classList.toggle('more-r', nav.scrollLeft < end - 2);
  };
  /** Scrolls just far enough to show the open layout's tab. */
  const reveal = (smooth) => {
    const on = nav.querySelector('.on');
    if (!on || !nav.clientWidth) return;
    const n = nav.getBoundingClientRect(); const r = on.getBoundingClientRect();
    const peek = Math.min(PEEK, Math.max(0, (n.width - r.width) / 2));
    const by = r.left < n.left + peek ? r.left - n.left - peek : r.right > n.right - peek ? Math.min(r.right - n.right + peek, r.left - n.left) : 0;
    if (Math.abs(by) > 1) nav.scrollTo({ left: nav.scrollLeft + by, behavior: smooth && !matchMedia('(prefers-reduced-motion: reduce)').matches ? 'smooth' : 'instant' });
  };
  nav.addEventListener('scroll', () => { if (nav.isConnected) kept = nav.scrollLeft; edges(); }, { passive: true });
  // a mouse wheel moves it sideways
  nav.addEventListener('wheel', (e) => {
    if (e.ctrlKey || Math.abs(e.deltaX) > Math.abs(e.deltaY) || nav.scrollWidth <= nav.clientWidth) return;
    e.preventDefault();
    nav.scrollLeft += e.deltaMode === 1 ? e.deltaY * 30 : e.deltaY;
  }, { passive: false });
  // first shown, or the screen turned. Only then: the back button of a folder page makes it narrower too.
  let screen = 0;
  new ResizeObserver(() => requestAnimationFrame(() => { // not while sizes are still being worked out
    if (!nav.clientWidth) return;
    if (!screen) nav.scrollLeft = kept;
    if (innerWidth !== screen) { screen = innerWidth; reveal(false); }
    edges();
  })).observe(nav);

  function draw(d, tabs) {
    let fn = 0; // F1–F9 shortcuts, in tab order
    const tab = (pid) => h(`button${pid === cur ? '.on' : ''}`, { type: 'button', 'aria-current': pid === cur ? 'page' : null, onClick: () => go(pid) },
      ++fn <= 9 ? h('kbd', {}, `F${fn}`) : null, h('span', {}, d.pages[pid].name));
    const folder = (f) => {
      const inside = f.pages.includes(cur) ? cur : null;
      return h(`button.lb-fold${inside ? '.on' : ''}`, {
        type: 'button', 'aria-haspopup': 'menu', title: f.name,
        onClick: (e) => popMenu(e.currentTarget, [{ header: f.name },
          ...f.pages.map((pid) => ({ label: S.deck.pages[pid]?.name || '', ic: pid === S.deck.home ? 'home' : 'grid', on: pid === cur, onClick: () => go(pid) }))], { cls: 'pop-looks' }),
      }, icon('folder', 14), h('span', {}, f.name), inside ? [h('span.sep', {}, '›'), h('span.cur', {}, d.pages[inside].name)] : null, icon('chevron-down', 12));
    };
    const at = nav.scrollLeft;
    nav.replaceChildren(...tabs.map((e) => (e.folder ? (e.pages.length ? (fn += e.pages.length, folder(e)) : null) : tab(e))).filter(Boolean));
    nav.scrollLeft = at;
  }

  /** True when there are tabs to show. */
  function render() {
    const d = S.deck;
    const tabs = tabList(d);
    const show = tabOrder(d).length >= 2 && d.theme.layoutTabs !== false;
    nav.hidden = !show;
    if (!show) { sig = ''; return false; }
    const now = layoutOf(d, S.pageId);
    const moved = now !== cur;
    cur = keptAt = now;
    const text = JSON.stringify([tabs, tabs.map((e) => (e.folder ? e.pages.map((p) => d.pages[p].name) : d.pages[e].name)), cur, d.home]);
    if (text !== sig) { sig = text; draw(d, tabs); edges(); }
    if (moved) reveal(true);
    return true;
  }
  return { nav, render };
}
