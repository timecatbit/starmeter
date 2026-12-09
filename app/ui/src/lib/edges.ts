// On a phone, the browser's own bars (the status bar above, Safari's toolbar below) take the page's colours, so the
// page runs on under them instead of stopping at a white band. theme-color is the top's (the status bar in Safari
// before iOS 26, and in Chrome); the page's background behind everything is the top's colour above and the bottom's
// below. Safari 26 ignores theme-color and reads a fixed element along each edge (index.html's two samplers, which paint
// nothing): they take the colours here, and new ones take their place when the colours change, when the phone turns,
// and when the page comes back, so Safari reads them again (see rereadBars).
//
// Safari takes the bars' colour from the first frame it draws: the colours and the computer's theme are kept in the
// page's storage, and on a reload public/first-frame.js paints them before anything else (else the first frame is the
// phone's own theme, its bars stay dark over a light page).

const KEY = 'starmeter.edges';
type Kept = { top?: string; mid?: string; bottom?: string; theme?: string };

function kept(): Kept {
  try { return (JSON.parse(localStorage.getItem(KEY) ?? '{}') as Kept) ?? {}; } catch { return {}; }
}
function keep(change: Kept) {
  try { localStorage.setItem(KEY, JSON.stringify({ ...kept(), ...change })); } catch { /* this load only */ }
}

let painted = '';
let keptKey = '';
/** The colours the page asked for, before any veil. */
let base: { top: string; bottom: string; mid?: string } | null = null;
/** Overlays open over the page (a sheet, a dialog), the last on top: the bars take the page's colours as seen through
 *  them, so the status bar dims with the page instead of standing out above the veil (用户：这个最上方可以一起模糊或者保持
 *  一致吗？现在有点割裂). */
type Veil = { colour: string; cover?: string; resample: () => void };
const veils: Veil[] = [];

/** The page's ground under everything, three screens tall and centred: the top's colour all the way up beyond the
 *  page, the bottom's all the way down (Safari 26 shows the page's ground in its bars' bands: repeated, the gradient put
 *  the bottom's colour under the status bar), and on the screen itself 网页版's sky as the page draws it (PhoneStage:
 *  flat for 72 points, `mid` at 48%, the foot's 90 points flat), so a reload's first frame is the page's own ground, not
 *  two halves meeting in a line across the middle (用户：刷新的时候会显示这个。就，总是很突兀). first-frame.js the same. */
export function skyGround(top: string, mid: string | undefined, bottom: string): string {
  return mid
    ? `linear-gradient(${top} 0, ${top} calc(100% / 3 + 72px), ${mid} calc(100% / 3 + 16%), ${bottom} calc(200% / 3 - 90px), ${bottom} 100%)`
    : `linear-gradient(${top} 0, ${top} calc(100% / 3), ${bottom} calc(200% / 3), ${bottom} 100%)`;
}

export function paintEdges(top: string, bottom: string, mid?: string) {
  if (typeof document === 'undefined' || !top || !bottom) return;
  base = { top, bottom, mid };
  const key = `${top}|${mid ?? ''}|${bottom}`;
  // Kept undimmed: a reload's first frame is the page, not the page under a sheet.
  if (key !== keptKey) { keptKey = key; keep({ top, mid, bottom }); }
  // New colours for the page come with a new theme, which gives an overlay (a sheet's own background) new colours too:
  // read again, else the bottom bar keeps the sheet's colour of the theme before (R15-21).
  for (const v of [...veils]) v.resample();
  draw();
}

function draw() {
  if (!base) return;
  // The page through every overlay open, the first laid on first (a dialog over a sheet: the sheet's dimming and the
  // dialog's both), not only the last.
  let top = base.top, mid = base.mid, bottom = base.bottom;
  for (const veil of veils) {
    top = through(top, veil.colour);
    mid = mid ? through(mid, veil.colour) : mid;
    bottom = through(bottom, veil.colour);
    // What covers the bottom edge over the veil (a sheet risen from the bottom): its colour is the bottom bar's.
    if (veil.cover) bottom = through(bottom, veil.cover);
  }
  const key = `${top}|${mid ?? ''}|${bottom}`;
  if (key === painted) return;
  painted = key;
  let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (!meta) { meta = document.createElement('meta'); meta.name = 'theme-color'; document.head.append(meta); }
  meta.content = top;
  const root = document.documentElement.style;
  root.backgroundColor = bottom;
  root.backgroundImage = skyGround(top, mid, bottom);
  root.backgroundSize = '100% 300%';
  root.backgroundPosition = 'center';
  root.backgroundRepeat = 'no-repeat';
  root.setProperty('--bar-top', top);
  root.setProperty('--bar-bottom', bottom);
  document.documentElement.classList.add('phone-page');
  rereadBars();
  watchBars();
}

/** A colour as red, green, blue and alpha: #rgb, #rrggbb, rgb() and rgba(), as pages and getComputedStyle write them. */
function channels(colour: string): [number, number, number, number] | null {
  const s = colour.trim();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(s);
  if (hex) {
    const h = hex[1].length === 3 ? [...hex[1]].map((c) => c + c).join('') : hex[1];
    return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16), 1];
  }
  const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+)(%?))?\s*\)$/i.exec(s);
  if (!rgb) return null;
  const alpha = rgb[4] === undefined ? 1 : rgb[5] ? Number(rgb[4]) / 100 : Number(rgb[4]);
  return [Number(rgb[1]), Number(rgb[2]), Number(rgb[3]), alpha];
}

/** `under` seen through `over` (a colour with alpha laid on it). Colours it cannot read are left as they are. */
function through(under: string, over: string): string {
  const u = channels(under);
  const o = channels(over);
  if (!u || !o) return under;
  const a = Math.min(1, Math.max(0, o[3]));
  const mix = (i: number) => Math.round(o[i] * a + u[i] * (1 - a));
  return `rgb(${mix(0)}, ${mix(1)}, ${mix(2)})`;
}

/** `colour` with its alpha multiplied by `factor` (an element's opacity). Colours it cannot read are left as they are. */
function faded(colour: string, factor: number): string {
  const c = channels(colour);
  if (!c || factor >= 1) return colour;
  return `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${c[3] * Math.max(0, factor)})`;
}

/** A Svelte action for an overlay laid over the whole page: while it is there the bars take the page's colours through
 *  its background. `cover` names the element in it that may reach the bottom edge across the whole width (a sheet risen
 *  from the bottom on a phone); when it does, the bottom bar takes that element's colour. Nothing outside a phone page.
 *  The bars follow the overlay's own opacity frame by frame while it fades in: taking the full veil at once dimmed the
 *  status bar a fifth of a second before the page under it (用户：打开的时候会闪一下是怎么回事？). */
export function veil(node: HTMLElement, cover?: string) {
  let entry: Veil | null = null;
  let colour = '';
  let covered: string | undefined;
  let frame = 0;
  const show = () => {
    if (!entry) return false;
    const opacity = Number(getComputedStyle(node).opacity);
    const shown = Number.isFinite(opacity) ? opacity : 1;
    entry.colour = faded(colour, shown);
    entry.cover = covered === undefined ? undefined : faded(covered, shown);
    draw();
    return shown < 1 || node.getAnimations({ subtree: false }).some((a) => a.playState === 'running');
  };
  const follow = () => {
    frame = 0;
    if (show()) frame = requestAnimationFrame(follow);
  };
  /** The overlay's colours as they are now: its background, and the covering element's where it reaches the bottom. */
  const resample = () => {
    colour = getComputedStyle(node).backgroundColor;
    const covering = cover ? node.querySelector<HTMLElement>(cover) : null;
    const box = covering?.getBoundingClientRect();
    const reaches = !!box && box.left <= 1 && box.right >= innerWidth - 1 && box.bottom >= innerHeight - 1;
    covered = reaches && covering ? getComputedStyle(covering).backgroundColor : undefined;
    cancelAnimationFrame(frame);
    follow();
  };
  entry = { colour: '', resample };
  veils.push(entry);
  resample();
  // A resize reads its colours again where it is: it stays under an overlay opened after it.
  let timer: ReturnType<typeof setTimeout> | undefined;
  const soon = () => { clearTimeout(timer); timer = setTimeout(resample, 120); };
  addEventListener('resize', soon);
  return {
    destroy() {
      clearTimeout(timer);
      cancelAnimationFrame(frame);
      removeEventListener('resize', soon);
      if (entry) veils.splice(veils.indexOf(entry), 1);
      entry = null;
      draw();
    },
  };
}

/** Safari reads its bars' colours again only when a fixed element comes or goes, a load commits, or its own bars change
 *  size (WebKit: didAddOrRemoveViewportConstrainedObjects sets m_needsFixedContainerEdgesUpdate): a sampler that only
 *  changes its colour or its height keeps the colour read last. New samplers in place of the old ones are read in the
 *  frame they are drawn, so the status bar dims with the veil frame by frame instead of catching up with it later
 *  (用户：应该不是闪，就是背景模糊变化有时间差？). */
function rereadBars() {
  for (const old of document.querySelectorAll<HTMLElement>('.bar-tint')) old.replaceWith(old.cloneNode(false));
}
let watching = false;
/** Read again when the phone turns and when the page comes back (from another tab, from the app switcher). */
function watchBars() {
  if (watching) return;
  watching = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const soon = () => { clearTimeout(timer); timer = setTimeout(rereadBars, 120); };
  addEventListener('resize', soon);
  addEventListener('orientationchange', soon);
  addEventListener('pageshow', rereadBars);
  document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible') rereadBars(); });
}

/** The computer's look as the phone server wrote it into this page (phone.rs), when it did: it is the computer's now,
 *  so it goes before anything kept from a visit before and before the address (STAGE-15). */
export function pageLook(): { theme?: string; style?: string } | null {
  return typeof window === 'undefined' ? null : ((window as unknown as { STARMETER_LOOK?: { theme?: string; style?: string } }).STARMETER_LOOK ?? null);
}

/** The computer's theme, kept for the next load's first frame, before the computer has answered. */
export function keepTheme(theme: string) { if (kept().theme !== theme) keep({ theme }); }
export function keptTheme(): 'system' | 'light' | 'dark' {
  const theme = pageLook()?.theme ?? kept().theme;
  return theme === 'light' || theme === 'dark' ? theme : 'system';
}
