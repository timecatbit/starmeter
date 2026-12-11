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
/** The colours the page asked for. Overlays (the detail sheet, the Hub's dialogs) leave them as they are: Safari changes
 *  its bars a beat after the page, so bars dimmed with an overlay lagged it on opening and on closing whatever the page
 *  did (BAR-DIM-3, tried on an iPhone: 用户：用方案P吧). The overlays fade out toward the top instead (--top-fade). */
let base: { top: string; bottom: string; mid?: string } | null = null;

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
  if (key !== keptKey) { keptKey = key; keep({ top, mid, bottom }); }
  draw();
}

function draw() {
  if (!base) return;
  const { top, mid, bottom } = base;
  const key = `${top}|${mid ?? ''}|${bottom}`;
  if (key === painted) return;
  painted = key;
  let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (!meta) { meta = document.createElement('meta'); meta.name = 'theme-color'; document.head.append(meta); }
  meta.content = top;
  const root = document.documentElement.style;
  // A Home Screen web app: the page's own colour is the sky's top (app.css), the inline one too.
  root.backgroundColor = document.documentElement.classList.contains('web-app') ? top : bottom;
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

/** Safari reads its bars' colours again only when a fixed element comes or goes, a load commits, or its own bars change
 *  size (WebKit: didAddOrRemoveViewportConstrainedObjects sets m_needsFixedContainerEdgesUpdate): a sampler that only
 *  changes its colour or its height keeps the colour read last. New samplers in place of the old ones are read again,
 *  so the bars take a new theme's colours. */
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
