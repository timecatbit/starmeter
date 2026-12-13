<script lang="ts" module>
  import { PhoneLive } from '../lib/phoneLive.svelte';
  /** The opening plays once a page load: back from the share page, the page is simply there, where it was left. */
  let played = false;
  let kept = 0;
  let keptHubRoute: string | undefined;
  const savedHubScrolls = new Map<string, number>();
  /** The live view's readings and what happened, kept while the share page is on screen (asked for only while this page is). */
  const live = new PhoneLive();
  /** The last turn done said at the top: said once, not again each time 网页版 comes back (from the share page). */
  let doneSaid = 0;
  /** Pages scrolling the screen itself (`flow`), counted: during a page's slide two can be on screen at once. */
  let flowing = 0;
  /** How far down Safari leaves a page after a turn (about the status bar's height): a page left no further than this is
   *  put back at the top. */
  const TURN_SLACK = 120;
</script>

<script lang="ts">
  // 在手机上看, the phone's own look (网页版): a live monitor of the AI working on the computer, under the night of the
  // app's icon. Someone looks at their phone when they are away from the computer (or it runs a long job): is it working,
  // how hard, what has it spent, when will the turn be done. So the top is now (StageMonitor: working or resting, how
  // fast the models write, today's estimate rolling up, the live curve), then what it is doing (StageActivity: the
  // running sessions with their turn's clock and tools, and what happened), and under them the figures for a range as
  // the homepage has them (the estimate and its three figures, the trend, the shares, the cards, the plans), the choice
  // of look at the foot. Read-only; the figures are the panel's (phoneLive.svelte.ts for the live view).
  //
  // Three layouts. A phone upright: one column. A phone on its side: a monitor by the desk, the live view held still on
  // the left and the rest scrolling on the right, inside the notch's safe area (and on an https link, a switch keeping
  // the screen on). A computer's or a tablet's window (the link opened there): the page scrolls as a page, at most 1320
  // wide; the monitor large on the left with the sessions and what happened beside it, the figures under both in two
  // columns, a pointer reading the curves on hover.
  //
  // Motion, each for a reason: the opening counts the figures up (how large), draws the trend in from the left (time),
  // sweeps the shares round (a whole). Working, the curve flows and each request lands on it; a turn done is said at the
  // top with a tick; waking, a light runs down the page and the headline turns from the estimate to the speed. The sky
  // drifts, and stops while the page is hidden. Reduced motion: everything simply shows.
  import { onMount, untrack, type Snippet } from 'svelte';
  import { byUsage } from '../lib/order';
  import { currency, grouped, summaryPart, tokens } from '../lib/format';
  import { summaryProviders } from '../lib/chart';
  import { language, NAMES, t, type Language } from '../lib/i18n.svelte';
  import { closeList, listOpen, openList, sessionOpen, toggleSession } from '../lib/expanded.svelte';
  import { panel } from '../lib/ui.svelte';
  import { paintEdges } from '../lib/edges';
  import { ScreenLock } from '../lib/screenLock';
  import { style } from '../lib/style.svelte';
  import { setStageDrift, setStageLanguage, setStageTheme, stageLook } from '../lib/stageLook.svelte';
  import { PROJECT_URL } from '../lib/project';
  import type { Dashboard, Entry } from '../lib/types';
  import AppIcon from './AppIcon.svelte';
  import GitHubMark from './GitHubMark.svelte';
  import Icon from './Icon.svelte';
  import StageActivity from './StageActivity.svelte';
  import StageCard from './StageCard.svelte';
  import StageDetailSheet from './StageDetailSheet.svelte';
  import StageDrift from './StageDrift.svelte';
  import StageChart from './StageChart.svelte';
  import StageMonitor from './StageMonitor.svelte';
  import StageHistory from './StageHistory.svelte';
  import StageNumber from './StageNumber.svelte';
  import StagePills from './StagePills.svelte';
  import StagePlans from './StagePlans.svelte';
  import StageRing from './StageRing.svelte';
  import StageSession from './StageSession.svelte';

  let { data, today = null, rangeOptions, reading = false, grouping = null, regrouping = false, sessions = null, view = 'cards', entries, problem = null,
    material = 'solid', sections, onrange, ongroup, onview, onshare }: {
    data: Dashboard;
    /** A remote dashboard (Starmeter Hub) supplies its own toolbar, live/fleet panels and footer while sharing the
     *  exact same starry sky, responsive two-column frame, aligned range/group pills, trend, cards and plans. */
    sections?: {
      toolbar?: Snippet;
      hubBar?: {
        nav: Snippet;
        statusText: string;
        statusTone: 'ok' | 'idle' | 'bad';
        canShare: boolean;
        showCollapsedBanner: boolean;
        onlanguage: (next: string) => void;
        onhome?: () => void;
        /** This tab holds the upload key (管理模式): marked, with a way out; a visitor's tab says nothing of it (the
         *  user: 管理模式，普通的话就不打标). */
        admin?: boolean;
        /** The upload key remembered on this device, not only in this tab. */
        adminRemembered?: boolean;
        onleaveadmin?: () => void;
      };
      top?: Snippet;
      deviceHeader?: Snippet;
      statsHead?: Snippet;
      fleet?: Snippet;
      headline?: Snippet;
      activity?: Snippet;
      deviceActivity?: Snippet;
      exhaustedAlerts?: { key: string; text: string; entry: Entry; accountKey?: string }[];
      footer: Snippet;
      route: string;
      /** When true, restore the previously saved scroll position for `route` (e.g. Back from a device page to Home/Live). */
      restoreScroll?: boolean;
      statistics: boolean;
      working: boolean;
      scopeLabel?: string;
      statsTitle?: string;
      plansTitle?: string;
      latestTitle?: string;
      emptyUsage?: string;
      /** When true (e.g. a Hub device with no data in the chosen range), render only the heading + reason card instead of empty figures/chart (`HUB-NAV-5`). */
      emptyUsageOnly?: boolean;
      /** Hide range pills inside `emptyUsageOnly` (e.g. device has never uploaded any usage). */
      hideRanges?: boolean;
      stale?: boolean;
      /** Stack headline (live chart) and activity sections in full-width rows instead of side-by-side columns. */
      stack?: boolean;
    };
    /** The computer's background (实色, 磨砂, 玻璃): the panes' material here, over the sky. */
    material?: string;
    /** Today's figures from the homepage, for the monitor until the live view has its own. */
    today?: Dashboard | null;
    rangeOptions: Entry[]; reading?: boolean; grouping?: string | null; regrouping?: boolean;
    sessions?: Entry | null; view?: 'cards' | 'sessions' | 'history'; entries: Entry[];
    /** Why the figures on screen are not fresh. */
    problem?: string | null;
    onrange: (action: string[]) => void; ongroup: (key: string) => void;
    onview: (view: 'cards' | 'sessions' | 'history') => void;
    onshare: () => void;
  } = $props();

  // PhoneStage stays mounted on Hub navigation. A remounted KPI, trend or
  // distribution should not restart the opening sequence on every return.
  let intro = $state(!played);
  onMount(() => {
    played = true;
    if (sections) return;
    live.start();
    return () => live.stop();
  });

  // MARK: The screen

  let screenW = $state(typeof window === 'undefined' ? 390 : window.innerWidth);
  let screenH = $state(typeof window === 'undefined' ? 844 : window.innerHeight);
  /** A computer's or tablet's window; a phone on its side; a phone upright (or a narrow window). */
  const layout = $derived<'desk' | 'side' | 'narrow'>(screenW >= 1000 && (sections || screenH >= 600) ? 'desk' : !sections && screenW >= 600 && screenW > screenH * 1.15 ? 'side' : 'narrow');
  const wide = $derived(layout === 'side');
  const desk = $derived(layout === 'desk');
  /** Hub Home (HUB-ROW-2): totals band -> full-width devices table -> two-column breakdown. */
  const hubSplit = $derived(!!sections?.fleet && !sections?.deviceHeader);
  /** Hub Overview & Device Detail share the same breakdown structure: range pills in totals, `用量明细` + `工具 / 模型` beside it, and share ring even for 1 tool (`HUB-UX-01`, `HUB-UX-03`). */
  const hubBreakdown = $derived(!!sections && (!!sections.fleet || !!sections.deviceHeader));
  /** Summary on the homepage (主页模块): the estimate, its figures, the trend and the shares; without it, as on the
   *  panel, the figures for a range are the cards and the plans. */
  const summary = $derived(data.showSummary !== false);
  let scroller: HTMLDivElement | undefined = $state();
  const hubRoute = $derived(sections?.route);
  const hubRestoreScroll = $derived(!!sections?.restoreScroll);
  let pendingRestore: { route: string; top: number; until: number } | null = null;
  $effect(() => {
    const box = scrollBox();
    if (!box || !hubRoute) return;
    if (hubRoute === keptHubRoute) return;
    const prev = keptHubRoute;
    // R13-13: save `Math.max(kept, box.scrollTop)` so deep scrolls clamped by the shorter destination page keep
    // `kept`, while a programmatic `scrollTop = X` immediately before navigation (before async `onscroll`) is also kept.
    if (prev) savedHubScrolls.set(prev, Math.max(kept, box.scrollTop));
    keptHubRoute = hubRoute;
    const target = hubRestoreScroll ? (savedHubScrolls.get(hubRoute) ?? 0) : 0;
    pendingRestore = target > 0 ? { route: hubRoute, top: target, until: Date.now() + 600 } : null;
    kept = target;
    box.scrollTop = target;
    if (target > 0) {
      const frame = requestAnimationFrame(() => {
        if (keptHubRoute !== hubRoute) return;
        box.scrollTop = target;
        if (Math.abs(box.scrollTop - target) <= 2) {
          kept = box.scrollTop;
          pendingRestore = null;
        }
      });
      return () => cancelAnimationFrame(frame);
    }
  });
  $effect(() => {
    void data;
    const box = scrollBox();
    if (!box || !pendingRestore || pendingRestore.route !== keptHubRoute) return;
    if (Date.now() > pendingRestore.until) {
      pendingRestore = null;
      return;
    }
    const target = pendingRestore.top;
    box.scrollTop = target;
    if (Math.abs(box.scrollTop - target) <= 2) {
      kept = box.scrollTop;
      pendingRestore = null;
      return;
    }
    const frame = requestAnimationFrame(() => {
      if (!pendingRestore || pendingRestore.route !== keptHubRoute) return;
      box.scrollTop = target;
      if (Math.abs(box.scrollTop - target) <= 2 || Date.now() > pendingRestore.until) {
        kept = box.scrollTop;
        pendingRestore = null;
      }
    });
    return () => cancelAnimationFrame(frame);
  });
  let raised = $state(false);
  /** The height the page is seen at: on its side, Safari's tab and address bars over the top of the screen leave less
   *  than the window's height (100dvh where the browser can't say), and the monitor held still must fit in it. */
  let visible = $state<number | null>(null);
  let topInset = $state(0);
  let displayFullscreen = $state(false);
  /** A phone or a tablet: the page scrolls the screen (flow), and a Mac's fullscreen room is not left on it. */
  const touchScreen = typeof navigator !== 'undefined' && navigator.maxTouchPoints > 0;
  /** On a phone or a tablet the page scrolls the screen itself, as an ordinary page, rather than a window fixed to the
   *  screen with a scroller inside: turned on its side and back, Safari moved that window and the taps landed above
   *  what was touched; a page scrolling itself turned cleanly (用户在 iPhone 上试了三种写法：C的旋转效果最好). On its
   *  side too (网页版's two columns, the left one held with sticky): switched there to a window fixed to the screen and
   *  back on turning upright, the page moved down and back (用户：闪来闪去，主要就是会向下). */
  const flow = $derived(touchScreen);
  $effect(() => {
    if (!flow) return;
    const root = document.documentElement;
    flowing++;
    root.classList.add('page-scroll');
    return () => {
      flowing--;
      if (!flowing) root.classList.remove('page-scroll');
    };
  });
  /** What scrolls the page: the screen itself, or the page's own scroller. */
  function scrollBox(): HTMLElement | undefined {
    if (!flow) return scroller;
    return (document.scrollingElement as HTMLElement | null) ?? undefined;
  }
  /** In macOS native fullscreen, hovering at the top slides the menu bar + Safari's toolbar down ~28-32px over the
   *  viewport without updating env(safe-area-inset-top) or visualViewport. Reserve 32px above the desktop header so
   *  the title and action buttons stay completely unclipped when the menu bar reveals. */
  const macFullscreen = $derived.by(() => {
    void screenW; void screenH;
    if (typeof window === 'undefined' || !desk) return false;
    // An iPad asking for the desktop site says it is a Mac (MacIntel) too; its full screen has no menu bar to slide down
    // (R17-13).
    if (touchScreen) return false;
    if (!/Mac/i.test(navigator.platform || navigator.userAgent)) return false;
    if (displayFullscreen) return true;
    const sw = window.screen.width, sh = window.screen.height;
    if (!sw || !sh) return false;
    const chrome = sh - window.innerHeight;
    return window.outerWidth >= sw - 2 && window.outerHeight >= sh - 2 && chrome >= 20 && chrome <= 180;
  });
  /** The visual viewport's offset is a Mac's (its fullscreen toolbar). On a phone it is where Safari left the view after
   *  a turn or a zoom, not room the page must leave: added to the top, it opened a band above the bar after turning the
   *  phone on its side and back (用户：iphone上横屏再竖屏之后，上面空出好大一块). */
  const effectiveTopInset = $derived(Math.max(desk && !touchScreen ? topInset : 0, macFullscreen ? 32 : 0));
  onMount(() => {
    const cleanups: (() => void)[] = [];
    const mql = window.matchMedia?.('(display-mode: fullscreen)');
    if (mql) {
      const sync = () => { displayFullscreen = mql.matches; };
      sync();
      mql.addEventListener('change', sync);
      cleanups.push(() => mql.removeEventListener('change', sync));
    }
    const view = window.visualViewport;
    if (view) {
      const measure = () => {
        visible = view.height;
        topInset = Math.max(0, Math.round(view.offsetTop));
      };
      measure();
      view.addEventListener('resize', measure);
      view.addEventListener('scroll', measure);
      /** A page scrolling itself, turned from its side back upright, was left by Safari about as far down as the status
       *  bar, the top of the page under the bar (用户：转过来之后莫名其妙的向下了一点): the bar grows by the status bar's
       *  height, and scroll anchoring keeps what was under it where it was, under the bar now. Near the top there is
       *  nothing to keep in place, so anchoring is off there (app.css, near-top); further down it keeps the place read.
       *  Put back at once as well, should Safari still leave it so: that put back made the status bar flash once
       *  (用户：D的iPhone状态栏会闪一下). A turn is a change between upright and on its side; left that little way down,
       *  the page goes back to the top at once. Further down it is where the user had scrolled to, and stays; so does a
       *  page a finger is on. */
      const root = document.documentElement;
      const nearTop = () => root.classList.toggle('near-top', window.scrollY <= TURN_SLACK);
      nearTop();
      let upright = window.innerHeight >= window.innerWidth;
      // A finger on the page, for a second and a half at most: a touch whose end never came (the screen turned under
      // it) left the page where Safari had put it (recorded on an iPhone).
      let touchedAt = 0;
      const touchDown = () => { touchedAt = performance.now(); };
      const touchUp = () => { touchedAt = 0; };
      const touching = () => touchedAt > 0 && performance.now() - touchedAt < 1500;
      const putBack = () => {
        if (!flow || touching() || (window.innerHeight >= window.innerWidth) === upright) return;
        if (window.scrollY > 0.5 && window.scrollY <= TURN_SLACK) window.scrollTo(0, 0);
      };
      const scrolled = () => { nearTop(); putBack(); };
      window.addEventListener('scroll', scrolled, { passive: true });
      window.addEventListener('touchstart', touchDown, { passive: true });
      window.addEventListener('touchend', touchUp, { passive: true });
      window.addEventListener('touchcancel', touchUp, { passive: true });
      // After a turn Safari settles the visual viewport a moment after its last event: read it again then.
      let settle: ReturnType<typeof setTimeout> | undefined;
      const turned = () => {
        putBack();
        clearTimeout(settle);
        settle = setTimeout(() => { putBack(); upright = window.innerHeight >= window.innerWidth; measure(); }, 350);
      };
      window.addEventListener('orientationchange', turned);
      window.addEventListener('resize', turned);
      // The keyboard put away changes what is seen of the page: measured again once it has gone.
      const typed = () => { clearTimeout(settle); settle = setTimeout(measure, 300); };
      document.addEventListener('focusout', typed);
      cleanups.push(() => {
        clearTimeout(settle);
        root.classList.remove('near-top');
        view.removeEventListener('resize', measure);
        view.removeEventListener('scroll', measure);
        window.removeEventListener('scroll', scrolled);
        window.removeEventListener('touchstart', touchDown);
        window.removeEventListener('touchend', touchUp);
        window.removeEventListener('touchcancel', touchUp);
        window.removeEventListener('orientationchange', turned);
        window.removeEventListener('resize', turned);
        document.removeEventListener('focusout', typed);
      });
    }
    return () => { for (const fn of cleanups) fn(); };
  });
  let asleep = $state(false);
  /** The clock the turns' timers and "6 分钟前" read: each second while the page shows. */
  let now = $state(Date.now());
  onMount(() => {
    const box = scrollBox();
    if (box) {
      const restore = hubRoute && hubRoute === keptHubRoute ? (savedHubScrolls.get(hubRoute) ?? kept) : kept;
      if (restore > 0) {
        if (hubRoute) pendingRestore = { route: hubRoute, top: restore, until: Date.now() + 600 };
        box.scrollTop = restore;
      }
    }
    // The sky stands still while the page is out of sight, and the clock with it.
    const visibility = () => { asleep = document.visibilityState !== 'visible'; now = Date.now(); };
    document.addEventListener('visibilitychange', visibility);
    const ticking = setInterval(() => { if (!asleep) now = Date.now(); }, 1000);
    return () => {
      if (hubRoute && hubRoute === keptHubRoute) savedHubScrolls.set(hubRoute, kept);
      document.removeEventListener('visibilitychange', visibility);
      clearInterval(ticking);
    };
  });
  /** The page's own scroll bar, where the system draws one (Windows, Linux, a Mac set to always show them): the bar's
   *  band stops short of it instead of covering its top (R16-03). */
  let scrollbarW = $state(0);
  /** The bar takes its band once it is held at the top: on a computer it first rises through the room left above it
   *  (14 points), and a band raised before then cut across it (R16-03). */
  function raise(top: number) {
    const bar = scroller?.querySelector<HTMLElement>(':scope > .frame > header.bar, header.bar');
    const room = bar ? parseFloat(getComputedStyle(bar).marginTop) || 0 : 0;
    const next = top > Math.max(6, room);
    if (next !== raised) raised = next;
    if (scroller) {
      // The screen's own scroll bar, on a phone or a tablet, is drawn over the page and takes no room.
      const width = flow ? 0 : scroller.offsetWidth - scroller.clientWidth;
      if (width !== scrollbarW) scrollbarW = width;
    }
  }
  // Not only on a scroll: the room above the bar changes when the window is made wider or narrower past the desk's width,
  // and the scroll bar's width with the zoom or the page growing past the window; the band then cut across the bar or
  // the scroll bar until the next scroll (R17-06).
  $effect(() => {
    const box = scroller;
    if (!box || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => raise(scrollBox()?.scrollTop ?? 0));
    observer.observe(box);
    if (box.firstElementChild) observer.observe(box.firstElementChild);
    return () => observer.disconnect();
  });
  // The screen's own scrolling, when the page scrolls it.
  $effect(() => {
    if (!flow) return;
    window.addEventListener('scroll', onscroll, { passive: true });
    return () => window.removeEventListener('scroll', onscroll);
  });
  function onscroll() {
    const box = scrollBox();
    if (!box) return;
    // Ignore shrink-clamped scroll events fired while switching routes or restoring a deeper saved scroll (`R13-13`).
    if (hubRoute && hubRoute !== keptHubRoute) return;
    if (pendingRestore && pendingRestore.route === keptHubRoute) {
      if (Math.abs(box.scrollTop - pendingRestore.top) <= 2) {
        kept = box.scrollTop;
        pendingRestore = null;
      }
      raise(box.scrollTop);
      return;
    }
    kept = box.scrollTop;
    if (hubRoute && hubRoute === keptHubRoute) savedHubScrolls.set(hubRoute, kept);
    raise(kept);
  }
  // The browser's bars take the sky's own edges (its top band and its foot are flat for them), in the computer's theme,
  // look and background.
  let stageBox: HTMLDivElement | undefined = $state();
  /** Over the page: where a tap's stars and the light on a curve are drawn (StageDrift), over the panes. */
  let tapLayer: HTMLCanvasElement | undefined = $state();
  const sketch = $derived(style.current === 'sketch');
  const activeTheme = $derived<'dark' | 'light' | 'sketch' | 'sketch-dark'>(
    stageLook.theme !== 'auto' ? stageLook.theme : sketch ? (panel.dark ? 'sketch-dark' : 'sketch') : panel.dark ? 'dark' : 'light',
  );
  let lookOpen = $state(false);
  let lookWrap: HTMLDivElement | undefined = $state();
  let lookBtn: HTMLButtonElement | undefined = $state();
  let lookMenuEl: HTMLDivElement | undefined = $state();
  let lookPos = $state<{ top: number; left: number } | null>(null);
  let barWidth = $state(typeof window === 'undefined' ? 1200 : window.innerWidth);
  const barTier = $derived<'wide' | 'mid' | 'narrow'>(barWidth >= 760 ? 'wide' : barWidth >= 440 ? 'mid' : 'narrow');
  /** 管理模式 in the bar beside the Hub's state where the bar has room for it; else a line under the bar, as the Hub
   *  out of reach is said on a narrow one. */
  const adminInBar = $derived(barTier === 'wide' && barWidth >= 880);
  let prevBarTier: 'wide' | 'mid' | 'narrow' | null = null;
  $effect(() => {
    const tier = barTier;
    if (prevBarTier !== null && prevBarTier !== tier) lookOpen = false;
    prevBarTier = tier;
  });
  function positionLookMenu() {
    if (!lookBtn) return;
    const btn = lookBtn.getBoundingClientRect();
    const vw = window.innerWidth;
    const margin = 8;
    const width = Math.min(lookMenuEl?.offsetWidth || 228, vw - margin * 2);
    const left = Math.max(margin, Math.min(btn.right - width, vw - margin - width));
    lookPos = { top: Math.round(btn.bottom + 8), left: Math.round(left) };
  }
  $effect(() => {
    if (!stageLook.drift && tapLayer) {
      const ctx = tapLayer.getContext('2d');
      if (ctx) {
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.clearRect(0, 0, tapLayer.width, tapLayer.height);
      }
    }
  });
  $effect(() => {
    if (!lookOpen) { lookPos = null; return; }
    void screenW; void screenH; void lookMenuEl;
    positionLookMenu();
    const frame = requestAnimationFrame(() => positionLookMenu());
    const onPointerDown = (event: PointerEvent) => {
      if (lookWrap && !lookWrap.contains(event.target as Node)) lookOpen = false;
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') lookOpen = false;
    };
    const onMove = () => positionLookMenu();
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    window.addEventListener('resize', onMove);
    window.addEventListener('orientationchange', onMove);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('resize', onMove);
      window.removeEventListener('orientationchange', onMove);
    };
  });
  const driftLook = $derived(sketch ? (panel.dark ? 'sketch-dark' : 'sketch-light') : panel.dark ? 'dark' : 'light');
  const pane = $derived(material === 'frosted' || material === 'glass' ? material : 'solid');
  $effect(() => {
    void panel.dark; void sketch; void pane;
    const box = stageBox;
    if (!box) return;
    const frame = requestAnimationFrame(() => {
      const css = getComputedStyle(box);
      paintEdges(css.getPropertyValue('--edge-top').trim(), css.getPropertyValue('--edge-bottom').trim(), css.getPropertyValue('--sky-mid').trim() || undefined);
    });
    return () => cancelAnimationFrame(frame);
  });

  // MARK: Live

  const working = $derived(sections?.working ?? (live.state === 'working'));
  /** Waking: for a moment after the page turned from resting to working. */
  const waking = $derived(live.woke > 0 && now - live.woke < 1600 && !panel.reduceMotion);
  /** A turn just done, said at the top for a few seconds; a tap lets it go. */
  let doneShown = $state<number | null>(null);
  $effect(() => {
    const done = live.done;
    if (!done || done.at <= doneSaid) return;
    doneSaid = done.at;
    doneShown = done.at;
    const timer = setTimeout(() => { if (doneShown === done.at) doneShown = null; }, 4500);
    return () => clearTimeout(timer);
  });
  /** When the computer was last read (resting, the bar says so: a reading on its way for long is no reading now). */
  const lastRead = $derived.by(() => {
    if (!live.readAt) return '';
    const d = new Date(live.readAt);
    return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  });

  // Keeping the screen on (a monitor by the desk): where the browser offers it, an https page (the public link; iOS 16.4
  // on). One lock at most, let go when the switch goes off or this page goes away (to the share page). On an http page
  // (the same network, Tailscale) the browser has no such thing: the sun is there all the same, fainter, and says so
  // when tapped, so the feature is known of (a looping silent video, the old way round it, is no longer to be relied
  // on in iOS's Safari and costs a phone's battery; not tried).
  const lockable = ScreenLock.offered();
  const screenLock = lockable ? ScreenLock.browser() : null;
  let awake = $state(false);
  /** What the switch just did, said under the bar for a moment (a phone has no tooltip to tell what a sun means). */
  let notice = $state<{ text: string; at: number; long: boolean } | null>(null);
  function say(text: string, long = false) {
    const at = Date.now();
    notice = { text, at, long };
    setTimeout(() => { if (notice?.at === at) notice = null; }, long ? 5200 : 3200);
  }
  /** Why the sun can't keep the screen on here. */
  const unoffered = () => t(typeof isSecureContext !== 'undefined' && !isSecureContext
    ? '保持亮屏要用 https 链接：用电脑上的 Cloudflare 临时链接或 https 的自有域名打开就能用'
    : '这个浏览器不支持保持亮屏（iPhone 需要 iOS 16.4 以上）');
  const refused = () => t(screenLock?.refusal === 'NotAllowedError'
    ? '没能保持亮屏：浏览器没有允许（低电量模式下会这样）' : '没能保持亮屏：这个浏览器不支持');
  /** Each turn of the switch; only the last says what it did (STAGE-19: switched off before the lock came, the page
   *  said the screen would stay on). */
  let switched = 0;
  function holdScreen(on: boolean) {
    if (!screenLock) { say(unoffered(), true); return; }
    awake = on;
    const turn = ++switched;
    void screenLock?.hold(on).then((held) => {
      if (turn !== switched) return;
      if (!on) say(t('已恢复自动锁屏'));
      else if (held) say(t('屏幕会保持常亮，离开这一页就恢复自动锁屏'));
      else { awake = false; say(refused()); }
    });
  }
  // The system lets go of it when the page is hidden: taken again when it comes back.
  // Refused on coming back (low power mode), the switch goes off rather than stay lit holding nothing (STAGE-10).
  $effect(() => { if (awake && !asleep) untrack(() => void screenLock?.resume().then((held) => { if (!held) { awake = false; say(refused()); } })); });
  onMount(() => () => screenLock?.dispose());

  // MARK: Summary

  const counted = $derived(summaryProviders(data));
  const valid = $derived(counted.filter((p) => p.available));
  const costs = $derived(valid.map((p) => p.cost).filter((c): c is number => c !== null));
  const partial = $derived(valid.length !== counted.length || valid.some((p) => p.unpriced > 0));
  const amount = $derived(costs.length ? currency.symbol + grouped(costs.reduce((a, b) => a + b, 0)) : '—');
  const tokenSum = $derived(valid.reduce((s, p) => s + p.tokens, 0));
  const requestSum = $derived(valid.reduce((s, p) => s + p.requests, 0));
  /** The share picture's cache hits: every tool's cache reads over every tool's cache-eligible input. */
  const cache = $derived.by(() => {
    const cached = valid.filter((p) => p.cache !== null), input = (p: (typeof valid)[number]) => p.cacheInputs ?? p.tokens;
    const weight = cached.reduce((s, p) => s + input(p), 0);
    return weight > 0 ? ((cached.reduce((s, p) => s + (p.cache ?? 0) * input(p), 0) / weight) * 100).toFixed(1) + '%' : '—';
  });
  const figures = $derived([
    { label: t('Token 用量'), value: valid.length ? tokens(tokenSum) : '—' },
    { label: t('请求'), value: valid.length ? requestSum.toLocaleString('en-US') : '—' },
    { label: t('缓存命中'), value: valid.length ? cache : '—' },
  ]);
  /** The monitor's headline and curve, as large as the layout lets them be. */
  const big = $derived(layout === 'desk' ? 80 : layout === 'side' ? 50 : 64);
  /** On a computer's screen and on its side the curve fills the monitor (as tall as what is beside it); upright, its own. */
  const chartHeight = $derived(layout === 'narrow' ? 196 : null);

  // MARK: Choices

  const chosenRange = $derived(rangeOptions.find((o) => o.checked)?.action?.[1] ?? data.rangeKey);
  const rangeChoices = $derived(rangeOptions.map((o) => ({ value: o.action?.[1] ?? '', label: o.label })));
  function pickRange(key: string) {
    const option = rangeOptions.find((o) => o.action?.[1] === key);
    if (option?.action) onrange(option.action);
  }
  const wantedGrouping = $derived(grouping ?? data.grouping ?? 'tool');
  const showingHistory = $derived(view === 'history');
  const fullHistory = $derived(desk && showingHistory);
  /** Show the shared totals band (STYLE-1) on Web Page, Hub Home, and Hub Device Page whenever normal stats are shown. */
  const showTotals = $derived((!sections || !!sections.statistics) && !sections?.emptyUsageOnly && !fullHistory);
  const firstLayout = untrack(() => layout);
  const firstRoute = untrack(() => hubRoute);
  $effect.pre(() => {
    if (layout !== firstLayout || hubRoute !== firstRoute || fullHistory) intro = false;
  });
  const webTrouble = $derived(live.trouble || !!problem);
  const webTone = $derived<'ok' | 'idle' | 'bad'>(webTrouble ? 'bad' : working ? 'ok' : 'idle');
  const webShortStatus = $derived(live.trouble ? t('连不上电脑') : working ? t('实时') : lastRead);
  const webFullStatus = $derived(
    problem
      ? t(problem)
      : live.trouble
        ? t('连不上电脑')
        : working
          ? t('实时')
          : lastRead
            ? t('最后读到 {time}', { time: lastRead })
            : t('正在读取…'),
  );
  // Whose figures the web page shows: the computer's own 查看设备 (UX-2). 单机 only for this computer by itself; the
  // computers merged say so, and another computer is named.
  const remoteName = $derived(
    data.deviceScope && data.deviceScope !== 'all' && data.deviceScope !== 'local' ? data.deviceName || t('另一台设备') : null,
  );
  const scopeBadge = $derived(remoteName ?? (data.devices ? t('合并 {n} 台', { n: data.devices + 1 }) : t('单机')));
  const badgeStatus = $derived(remoteName || data.devices ? `${scopeBadge} · ${webFullStatus}` : webFullStatus);
  const showingSessions = $derived(!showingHistory && !!sessions && (view === 'sessions' || !data.providers.length));
  const tabs = $derived([...(data.providers.length ? data.groupings ?? [] : []).map((g) => ({ value: g.key, label: g.label })),
    ...(sessions ? [{ value: 'sessions', label: t('会话') }] : []),
    ...(!sections ? [{ value: 'history', label: t('历史') }] : [])]);
  function pickTab(key: string) {
    if (key === 'sessions' || key === 'history') { onview(key); return; }
    onview('cards');
    if (key !== wantedGrouping) ongroup(key);
  }

  // MARK: Fixed semantic bands & detail drawer
  // Sections NEVER teleport between columns:
  // Band 1: Totals -> Band 2: Fleet (Hub Home) -> Band 3: Usage Breakdown (left sticky charts, right always-expanded
  // cards) -> Band 4 & 5: Full-width adaptive Subscriptions, API Services, and Other Services grids.
  const shownRows = $derived(entries.filter((e) => !e.separator && !e.section && e.label));
  const countedWithTokens = $derived(counted.filter((p) => p.available && p.tokens > 0).length);
  const entryKey = (e: Entry) => e.module ?? e.label;
  let inspectedKey = $state<string | null>(null);
  let inspectedAccount = $state<string | null>(null);
  let exhaustedOpen = $state(false);
  const inspectedEntry = $derived(inspectedKey ? (shownRows.find((e) => entryKey(e) === inspectedKey) ?? null) : null);
  function openDetail(entry: Entry, accountKey: string | null = null) {
    inspectedKey = entryKey(entry);
    inspectedAccount = accountKey;
  }
  function goHome() {
    inspectedKey = null;
    inspectedAccount = null;
    if (sections?.hubBar?.onhome) {
      sections.hubBar.onhome();
    } else if (!sections && view !== 'cards') {
      onview('cards');
    }
    scrollBox()?.scrollTo({ top: 0, behavior: panel.reduceMotion ? 'auto' : 'smooth' });
  }
  $effect(() => {
    void hubRoute;
    inspectedKey = null;
    inspectedAccount = null;
    exhaustedOpen = false;
  });
  $effect(() => {
    if ((sections?.exhaustedAlerts?.length ?? 0) <= 1 || desk) exhaustedOpen = false;
  });

  // MARK: Cards

  /** The cards rise in at the opening, with the page's first frame, and again whenever another range, grouping or 会话
   *  brings new ones. */
  let changed = $state(false);
  let firstShape: string | null = null;
  $effect(() => {
    const shape = `${data.rangeKey}/${data.grouping ?? 'tool'}/${showingSessions}`;
    if (firstShape === null) firstShape = shape;
    else if (shape !== firstShape) changed = true;
  });
  const entering = $derived(intro || changed);

  const cardList = $derived(data.cards ?? byUsage(data.providers));
  const SHOWN = 5;
  const whole = $derived(!data.cards || listOpen(data.grouping ?? ''));
  const listed = $derived(whole ? cardList : cardList.slice(0, SHOWN));
  const unlisted = $derived(cardList.length - listed.length);
  const folds = $derived(!!data.cards && !unlisted && cardList.length > SHOWN);

  // MARK: One grid
  /** On a computer's screen everything under the totals sits on one pair of equal columns with one gutter: the trend
   *  and the tools' shares side by side, then the cards two to a row, each row as tall as its tallest card (用户：感觉
   *  网页这样搞还是不好看。东一块西一块的). The trend fills its half: as tall as the shares beside it, never under 210. */
  let trendRoom = $state(0);
  /** Each card's share: a tool's of what Summary counts (as the share picture says it), a model's or a project's of
   *  the list. */
  const parts = $derived.by(() => {
    const out = new Map<string, number>();
    if (data.cards) {
      const sum = data.cards.reduce((s, p) => s + p.tokens, 0);
      for (const p of data.cards) out.set(p.id, sum > 0 ? p.tokens / sum : 0);
    } else {
      const sum = counted.reduce((s, p) => s + p.tokens, 0);
      for (const p of data.providers) out.set(p.id, sum > 0 ? (summaryPart(p)?.tokens ?? 0) / sum : 0);
    }
    return out;
  });
  // Tool cards are always expanded on 网页版 / Hub; no collapse state needed.

  // A card whose figures grew since the last reading of the same range and grouping glows for a moment.
  let before: { key: string; values: Map<string, number> } | null = null;
  let glowing = $state(new Set<string>());
  let glowTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    // R13-16: include deviceScope in baseline key so switching between Device page and Home never triggers growth glow.
    const key = `${data.rangeKey}/${data.grouping ?? 'tool'}/${data.deviceScope ?? 'all'}`;
    const values = new Map(cardList.map((p) => [p.id, p.tokens + (p.cost ?? 0) * 1e6]));
    untrack(() => {
      if (before?.key !== key && glowing.size) {
        clearTimeout(glowTimer);
        glowing = new Set();
      }
      if (before?.key === key && !panel.reduceMotion) {
        const grew = [...values].filter(([id, v]) => v > (before!.values.get(id) ?? Infinity)).map(([id]) => id);
        if (grew.length) {
          glowing = new Set(grew);
          clearTimeout(glowTimer);
          glowTimer = setTimeout(() => (glowing = new Set()), 1600);
        }
      }
      before = { key, values };
    });
  });

  // MARK: Sessions

  // For today's range, prefer the live tick's fresh 会话 entry (updated every 2-2.5s) over the 15s snapshot poll.
  const activeSessions = $derived(sessions && data.rangeKey === 'today' && live.sessionsEntry ? live.sessionsEntry : sessions);
  const sessionRows = $derived(activeSessions?.children.filter((c) => c.statusLight !== undefined) ?? []);
  const sessionKey = (s: Entry, i: number) => s.key ?? `${s.label}\u001f${i}`;
  const everySession = $derived(listOpen('sessions'));
  const sessionsListed = $derived(everySession ? sessionRows : sessionRows.slice(0, SHOWN));
  const sessionNotes = $derived(activeSessions?.children.filter((c) => c.statusLight === undefined && !c.separator && c.checked === undefined && !c.action) ?? []);

  /** A few stars in the sky, placed the same on every phone. */
  const STARS = Array.from({ length: 14 }, (_, i) => {
    const r = (n: number) => { const x = Math.sin(i * 12.9898 + n * 78.233) * 43758.5453; return x - Math.floor(x); };
    return { x: r(1) * 100, y: r(2) * 70, size: 1 + r(3) * 1.6, wait: r(4) * 6, length: 3 + r(5) * 4 };
  });
</script>

<svelte:window bind:innerWidth={screenW} bind:innerHeight={screenH} />

<div class="stage {layout} {pane}" class:hub-mode={!!sections} class:touch={touchScreen} class:flow class:light={!panel.dark} class:sketch class:wide class:hub-stack={!!sections?.stack} class:still={panel.reduceMotion} class:asleep class:working class:waking bind:this={stageBox}
  style:--visible-h={visible ? `${visible}px` : null}
  style:--vp-top={effectiveTopInset ? `${effectiveTopInset}px` : null}
  style:--scrollbar-w={scrollbarW ? `${scrollbarW}px` : null}>
  <div class="sky" aria-hidden="true">
    <!-- The lights fade out at the top and the foot, so the edges stay the flat colour the browser's bars take. -->
    <div class="lights">
      <div class="aurora one"></div>
      <div class="aurora two"></div>
      <div class="dots"></div>
      {#each STARS as star, i (i)}
        <span class="star" style:left="{star.x}%" style:top="{star.y}%" style:width="{star.size}px" style:height="{star.size}px"
          style:animation-delay="{star.wait}s" style:animation-duration="{star.length}s"></span>
      {/each}
    </div>
    <!-- Things floating in the sky, more and faster as the models write (StageDrift.svelte). -->
    <StageDrift floating={stageLook.drift} {live} look={driftLook} still={panel.reduceMotion} {asleep} burst={live.done && doneShown === live.done.at ? live.done.at : 0} overlay={tapLayer} />
  </div>
  <!-- What is fixed at the screen's edges, in the edges' colour: Safari 26 tints its bars from it. -->
  <div class="edge top" aria-hidden="true"></div>
  <div class="edge bottom" aria-hidden="true"></div>
  {#if waking}<div class="sweep" aria-hidden="true"></div>{/if}
  {#if live.done && doneShown === live.done.at}
    <div class="turn-done" role="status"><button class="done-body" onclick={() => (doneShown = null)}>
      <svg class="tick" width="30" height="30" viewBox="0 0 30 30" aria-hidden="true"><circle cx="15" cy="15" r="13" /><path d="M9 15.5 13.2 19.6 21.4 11" /></svg>
      <span class="done-text">
        <span class="done-title">{t('这一轮完成')}</span>
        <span class="done-detail">{live.done.title}{#if live.done.took} · {live.done.took}{/if}{#if live.done.cost} · {live.done.cost}{/if}</span>
      </span>
    </button></div>
  {/if}
  <div class="scroll" bind:this={scroller} {onscroll}>
    <div class="frame">
      {#snippet githubBarLink()}
        {#if barTier === 'wide'}
          <a
            class="github-link hub-icon-btn"
            href={PROJECT_URL}
            target="_blank"
            rel="noopener noreferrer"
            referrerpolicy="no-referrer"
            aria-label={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
            title={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
          >
            <GitHubMark size={18} />
          </a>
        {/if}
      {/snippet}
      {#snippet githubMenuRow()}
        {#if barTier !== 'wide'}
          <div class="look-row look-github-row">
            <a
              class="look-github-link"
              href={PROJECT_URL}
              target="_blank"
              rel="noopener noreferrer"
              referrerpolicy="no-referrer"
              aria-label={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
              title={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
              onclick={() => (lookOpen = false)}
            >
              <GitHubMark size={16} />
              <span class="look-github-text">{t('在 GitHub 上查看 Starmeter')}</span>
              <span class="look-github-ext" aria-hidden="true">↗</span>
            </a>
          </div>
        {/if}
      {/snippet}
      <header class="bar" class:raised={!wide && raised} bind:clientWidth={barWidth} data-tier={barTier}>
        {#if sections?.hubBar}
          {@const hb = sections.hubBar}
          <button type="button" class="brand hub-brand brand-home" onclick={goHome} aria-label={t('返回主页')}>
            <AppIcon size={desk ? 34 : 28} reading={reading} class="mark" />
            <span class="hub-word">Starmeter</span>
            <span
              class="mode-badge"
              class:with-dot={barTier !== 'wide'}
              class:bad={hb.statusTone === 'bad'}
              title={barTier !== 'wide' ? hb.statusText : undefined}
              aria-label={barTier !== 'wide' ? hb.statusText : undefined}
            >
              {#if barTier !== 'wide'}
                <i class="badge-dot {hb.statusTone}" aria-hidden="true"></i>
              {/if}
              Hub
            </span>
            {#if barTier !== 'wide'}
              <span class="sr-only" role="status">{hb.statusText}</span>
            {/if}
          </button>
          <div class="hub-bar-right">
            {@render hb.nav()}
            <!-- Where 实时 has no share button, its room goes beside the tabs, in the space before the Hub's state, so the
                 tabs stay where they are from page to page and no hole opens between the buttons (用户：按钮缺). -->
            {#if !hb.canShare}<span class="share-slot" aria-hidden="true"></span>{/if}
            {#if barTier === 'wide'}
              <span class="hub-health" class:bad={hb.statusTone === 'bad'} role="status">
                <i class="health-dot {hb.statusTone}" aria-hidden="true"></i>
                <span>{hb.statusText}</span>
              </span>
              {#if hb.admin && adminInBar}
                <span class="admin-chip" title={hb.adminRemembered ? t('记在这台设备上：可以移除设备，实时不会暂停；退出管理模式时一并忘掉') : t('这个标签页可以移除设备，实时不会暂停；关掉标签页就退出')}>
                  {t('管理模式')}
                  <button type="button" class="admin-leave" aria-label={t('退出管理模式')} title={t('退出管理模式')} onclick={() => hb.onleaveadmin?.()}>
                    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M2.5 2.5l5 5M7.5 2.5l-5 5" /></svg>
                  </button>
                </span>
              {/if}
              <label class="hub-lang" title={t('切换语言')}>
                {language.current === 'en' ? 'EN' : language.current === 'zh-Hant' ? '繁' : '中'}
                <select aria-label={t('切换语言')} value={language.current} onchange={(e) => hb.onlanguage(e.currentTarget.value)}>
                  {#each Object.entries(NAMES) as [key, name]}<option value={key}>{name}</option>{/each}
                </select>
              </label>
            {/if}
            <div class="look-wrap" bind:this={lookWrap}>
              <button
                type="button"
                class="look-btn hub-icon-btn"
                class:open={lookOpen}
                bind:this={lookBtn}
                aria-label={barTier === 'wide' ? t('外观') : t('显示')}
                title={barTier === 'wide' ? t('外观') : t('显示')}
                aria-expanded={lookOpen}
                aria-haspopup="dialog"
                onclick={() => (lookOpen = !lookOpen)}
              >
                {#if barTier === 'wide'}
                  <svg width="17" height="17" viewBox="0 0 20 20" class:light={!panel.dark && !sketch} aria-hidden="true">
                    <circle cx="10" cy="10" r="6.5" />
                    <path d="M10 3.5a6.5 6.5 0 0 1 0 13Z" />
                  </svg>
                {:else}
                  <svg class="sliders-svg" width="17" height="17" viewBox="0 0 20 20" aria-hidden="true">
                    <path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13" />
                    <circle cx="7" cy="5.5" r="1.7" />
                    <circle cx="13" cy="10" r="1.7" />
                    <circle cx="8.5" cy="14.5" r="1.7" />
                  </svg>
                {/if}
              </button>
              {#if lookOpen}
                <div
                  class="look-menu"
                  class:display-menu={barTier !== 'wide'}
                  bind:this={lookMenuEl}
                  role="dialog"
                  aria-label={barTier === 'wide' ? t('外观') : t('显示')}
                  style:top={lookPos ? `${lookPos.top}px` : undefined}
                  style:left={lookPos ? `${lookPos.left}px` : undefined}
                >
                  <div class="look-row" role="radiogroup" aria-label={t('主题')}>
                    <div class="look-head">
                      <span class="look-label">{t('主题')}</span>
                    </div>
                    <div class="look-choices theme-choices">
                      {#each [['dark', '深色'], ['light', '浅色'], ['sketch', '手绘'], ['sketch-dark', '黑板']] as const as [key, label] (key)}
                        <button type="button" class="look-choice" role="radio"
                          aria-checked={activeTheme === key}
                          onclick={() => setStageTheme(key)}>{t(label)}</button>
                      {/each}
                    </div>
                  </div>
                  <div class="look-row look-toggle-row">
                    <span class="look-label">{t('漂浮物')}</span>
                    <button type="button" class="look-switch" class:on={stageLook.drift} role="switch"
                      aria-checked={stageLook.drift} aria-label={t('漂浮物')}
                      onclick={() => setStageDrift(!stageLook.drift)}>
                      <span></span>
                    </button>
                  </div>
                  {#if barTier !== 'wide' || !lockable}
                    <div class="look-row look-awake-row">
                      {#if lockable}
                        <div class="look-toggle-inner">
                          <span class="look-label">{t('保持亮屏')}</span>
                          <button type="button" class="look-switch" class:on={awake} role="switch"
                            aria-checked={awake} aria-label={t('保持亮屏')}
                            onclick={() => holdScreen(!awake)}>
                            <span></span>
                          </button>
                        </div>
                      {:else}
                        <span class="look-label">{t('保持亮屏')}</span>
                        <p class="look-note">{unoffered()}</p>
                      {/if}
                    </div>
                  {/if}
                  {#if barTier !== 'wide'}
                    <div class="look-row look-lang-row" role="radiogroup" aria-label="语言 · Language">
                      <span class="look-label">语言 · Language</span>
                      <div class="look-choices lang-choices">
                        {#each Object.entries(NAMES) as [key, name] (key)}
                          <button type="button" class="look-choice" role="radio"
                            aria-checked={language.current === key}
                            onclick={() => hb.onlanguage(key)}>{name}</button>
                        {/each}
                      </div>
                    </div>
                  {/if}
                  {@render githubMenuRow()}
                </div>
              {/if}
            </div>
            {#if barTier === 'wide' && lockable}
              <button class="awake hub-icon-btn" class:on={awake} aria-pressed={awake} aria-label={t('保持亮屏')}
                title={awake ? t('屏幕保持常亮，点按恢复自动锁屏') : t('保持亮屏：屏幕不自动锁定')}
                onclick={() => holdScreen(!awake)}>
                <svg width="18" height="18" viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="3.4" /><path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M4.7 15.3l1.4-1.4M13.9 6.1l1.4-1.4" /></svg>
              </button>
            {/if}
            {#if hb.canShare}
              <button class="share hub-icon-btn share-btn" type="button" onclick={onshare} aria-label={t('分享用量图')}>
                <Icon name="square.and.arrow.up" size={18} />
              </button>
            {/if}
            {@render githubBarLink()}
          </div>
          {#if notice}{#key notice.at}<p class="notice" class:long={notice.long} role="status">{notice.text}</p>{/key}{/if}
        {:else}
          <button type="button" class="brand hub-brand brand-home" onclick={goHome} aria-label={t('返回主页')}>
            <AppIcon size={desk ? 34 : 28} reading={reading || live.trouble} class="mark" />
            <span class="hub-word">Starmeter</span>
            <span
              class="mode-badge"
              class:with-dot={!sections && barTier !== 'wide'}
              class:bad={!sections && webTrouble}
              title={sections ? undefined : barTier !== 'wide' ? badgeStatus : remoteName ?? undefined}
              aria-label={!sections && barTier !== 'wide' ? badgeStatus : undefined}
            >
              {#if !sections && barTier !== 'wide'}
                <i class="badge-dot {webTone}" aria-hidden="true"></i>
              {/if}
              <span class="badge-text">{sections ? 'Hub' : scopeBadge}</span>
            </span>
            {#if !sections && barTier !== 'wide'}
              <span class="sr-only" role="status">{badgeStatus}</span>
            {/if}
          </button>
          <div class="hub-bar-right">
            {#if sections?.toolbar}
              {@render sections.toolbar()}
            {:else if barTier === 'wide'}
              <span class="live" class:trouble={webTrouble} title={webFullStatus} role="status">
                {#key live.version}<span class="live-dot" aria-hidden="true"></span>{/key}
                <span class="num">{webShortStatus}</span>
              </span>
            {/if}
            <div class="look-wrap" bind:this={lookWrap}>
              <button
                type="button"
                class="look-btn hub-icon-btn"
                class:open={lookOpen}
                bind:this={lookBtn}
                aria-label={barTier === 'wide' ? t('外观') : t('显示')}
                title={barTier === 'wide' ? t('外观') : t('显示')}
                aria-expanded={lookOpen}
                aria-haspopup="dialog"
                onclick={() => (lookOpen = !lookOpen)}
              >
                {#if barTier === 'wide'}
                  <svg width="17" height="17" viewBox="0 0 20 20" class:light={!panel.dark && !sketch} aria-hidden="true">
                    <circle cx="10" cy="10" r="6.5" />
                    <path d="M10 3.5a6.5 6.5 0 0 1 0 13Z" />
                  </svg>
                {:else}
                  <svg class="sliders-svg" width="17" height="17" viewBox="0 0 20 20" aria-hidden="true">
                    <path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13" />
                    <circle cx="7" cy="5.5" r="1.7" />
                    <circle cx="13" cy="10" r="1.7" />
                    <circle cx="8.5" cy="14.5" r="1.7" />
                  </svg>
                {/if}
              </button>
              {#if lookOpen}
                <div
                  class="look-menu"
                  class:display-menu={barTier !== 'wide'}
                  bind:this={lookMenuEl}
                  role="dialog"
                  aria-label={barTier === 'wide' ? t('外观') : t('显示')}
                  style:top={lookPos ? `${lookPos.top}px` : undefined}
                  style:left={lookPos ? `${lookPos.left}px` : undefined}
                >
                  <div class="look-row" role="radiogroup" aria-label={t('主题')}>
                    <div class="look-head">
                      <span class="look-label">{t('主题')}</span>
                      {#if !sections}
                        <button type="button" class="look-auto" role="radio" aria-checked={stageLook.theme === 'auto'}
                          onclick={() => setStageTheme('auto')}>{t('跟随电脑')}</button>
                      {/if}
                    </div>
                    <div class="look-choices theme-choices">
                      {#each [['dark', '深色'], ['light', '浅色'], ['sketch', '手绘'], ['sketch-dark', '黑板']] as const as [key, label] (key)}
                        <button type="button" class="look-choice" role="radio"
                          aria-checked={sections ? activeTheme === key : stageLook.theme === key}
                          class:following={!sections && stageLook.theme === 'auto' && activeTheme === key}
                          onclick={() => setStageTheme(key)}>{t(label)}</button>
                      {/each}
                    </div>
                  </div>
                  <div class="look-row look-toggle-row">
                    <span class="look-label">{t('漂浮物')}</span>
                    <button type="button" class="look-switch" class:on={stageLook.drift} role="switch"
                      aria-checked={stageLook.drift} aria-label={t('漂浮物')}
                      onclick={() => setStageDrift(!stageLook.drift)}>
                      <span></span>
                    </button>
                  </div>
                  {#if barTier !== 'wide'}
                    <div class="look-row look-awake-row">
                      {#if lockable}
                        <div class="look-toggle-inner">
                          <span class="look-label">{t('保持亮屏')}</span>
                          <button type="button" class="look-switch" class:on={awake} role="switch"
                            aria-checked={awake} aria-label={t('保持亮屏')}
                            onclick={() => holdScreen(!awake)}>
                            <span></span>
                          </button>
                        </div>
                      {:else}
                        <span class="look-label">{t('保持亮屏')}</span>
                        <p class="look-note">{unoffered()}</p>
                      {/if}
                    </div>
                  {/if}
                  {#if !sections}
                    <div class="look-row look-lang-row" role="radiogroup" aria-label="语言 · Language">
                      <div class="look-head">
                        <span class="look-label">语言 · Language</span>
                        <button type="button" class="look-auto" role="radio" aria-checked={stageLook.language === 'auto'}
                          onclick={() => setStageLanguage('auto')}>{t('跟随电脑')}</button>
                      </div>
                      <div class="look-choices lang-choices">
                        {#each Object.entries(NAMES) as [key, name] (key)}
                          <button type="button" class="look-choice" role="radio"
                            aria-checked={stageLook.language === key}
                            class:following={stageLook.language === 'auto' && language.current === key}
                            onclick={() => setStageLanguage(key as Language)}>{name}</button>
                        {/each}
                      </div>
                    </div>
                  {/if}
                  {@render githubMenuRow()}
                </div>
              {/if}
            </div>
            {#if barTier === 'wide'}
              <button class="awake hub-icon-btn" class:on={awake} class:unoffered={!lockable} aria-pressed={awake} aria-label={t('保持亮屏')}
                title={!lockable ? unoffered() : awake ? t('屏幕保持常亮，点按恢复自动锁屏') : t('保持亮屏：屏幕不自动锁定')}
                onclick={() => holdScreen(!awake)}>
                <svg width="18" height="18" viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="3.4" /><path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M4.7 15.3l1.4-1.4M13.9 6.1l1.4-1.4" /></svg>
              </button>
            {/if}
            {#if !sections?.toolbar}
              <button class="share hub-icon-btn share-btn" type="button" onclick={onshare} aria-label={t('分享用量图')}>
                <Icon name="square.and.arrow.up" size={18} />
              </button>
              {@render githubBarLink()}
            {/if}
          </div>
          {#if notice}{#key notice.at}<p class="notice" class:long={notice.long} role="status">{notice.text}</p>{/key}{/if}
        {/if}
      </header>

      {#if sections?.hubBar && barTier !== 'wide' && sections.hubBar.statusTone === 'bad' && sections.hubBar.showCollapsedBanner}
        <div class="hub-offline-bar" role="status">
          <i aria-hidden="true"></i>
          <span>{sections.hubBar.statusText}</span>
        </div>
      {:else if sections?.hubBar?.admin && !adminInBar}
        <div class="hub-admin-bar" role="status" title={sections.hubBar.adminRemembered ? t('记在这台设备上：可以移除设备，实时不会暂停；退出管理模式时一并忘掉') : t('这个标签页可以移除设备，实时不会暂停；关掉标签页就退出')}>
          <span><b>{t('管理模式')}</b> · {t('可以移除设备，实时不会暂停')}</span>
          <button type="button" onclick={() => sections?.hubBar?.onleaveadmin?.()}>{t('退出管理')}</button>
        </div>
      {:else if !sections && barTier !== 'wide' && webTrouble}
        <div class="hub-offline-bar" role="status">
          <i aria-hidden="true"></i>
          <span>{problem ? t(problem) : t('连不上电脑')}</span>
        </div>
      {/if}

      {#if sections?.top}
        <section class="hub-top">{@render sections.top()}</section>
      {/if}
      {#if sections?.deviceHeader}
        <section class="hub-device-pair">
          <div class="device-head-col">{@render sections.deviceHeader()}</div>
          {#if sections.headline}
            <div class="device-now-col">{@render sections.headline()}</div>
          {/if}
        </section>
      {/if}
      {#if !sections || (sections.headline && !sections.deviceHeader)}
        <section class="lead" style:--big="{big}px">
          <div class="monitor-box">
            {#if sections?.headline}{@render sections.headline()}{:else}
            <StageMonitor {live} today={today ?? (data.rangeKey === 'today' ? data : null)} {now} {chartHeight} least={desk ? 280 : 64} {intro} />
            {/if}
          </div>
        </section>
      {/if}

      <section class="rest">
        {#if !sections || sections.activity}
          <div class="activity-box">{#if sections?.activity}{@render sections.activity()}{:else}<StageActivity {live} {now} carded={desk} />{/if}</div>
        {/if}

        {#snippet scopeChip()}
          {#if sections?.scopeLabel}<span class="devices">{sections.scopeLabel}</span>
          {:else if remoteName && !sections?.deviceHeader}<span class="devices">{remoteName}</span>
          {:else if data.devices && !sections?.deviceHeader}<span class="devices">{t('含 {n} 台设备', { n: data.devices + 1 })}</span>{/if}
        {/snippet}
        {#snippet statsHeader(withScope = false)}
          <div class="stats-head">
            <span class="stats-title">{sections?.statsTitle ?? t('统计')}</span>
            {#if sections?.statsHead}{@render sections.statsHead()}{/if}
            {#if withScope && summary}{@render scopeChip()}{/if}
          </div>
        {/snippet}
        {#snippet heroWords(inTile = false)}
          {#if summary}
            <div class="hero hero-words" class:reading>
              <div class="hero-label">
                <!-- The range these figures are of: while another range picked is read, still this one. -->
                <span class="range">{data.rangeLabel}</span>
                <span class="sep">·</span>
                <span>{partial ? t('已知 API 估算') : t('API 估算')}</span>
                {#if !inTile}{@render scopeChip()}{/if}
              </div>
              <div class="amount" data-tap="hop"><StageNumber value={amount} count={intro} /></div>
            </div>
          {/if}
        {/snippet}
        {#snippet kpiFigures()}
          {#if summary}
            <div class="figures" class:reading>
              {#each figures as figure, i (i)}
                <div class="figure" style:--order={i}>
                  <span class="figure-label">{figure.label}</span>
                  <span class="figure-value"><StageNumber value={figure.value} count={intro} delay={120 + i * 80} /></span>
                </div>
              {/each}
            </div>
          {/if}
        {/snippet}
        {#snippet rangeBar()}
          {#if rangeChoices.length > 1}
            <div class="ranges"><StagePills options={rangeChoices} chosen={chosenRange} label={t('统计范围')} onpick={pickRange} busy={reading} scroll bare /></div>
          {/if}
        {/snippet}
        {#snippet groupTabs()}
          {#if tabs.length > 1}
            <div class="tabs"><StagePills options={tabs} chosen={showingHistory ? 'history' : showingSessions ? 'sessions' : wantedGrouping} label={t('卡片分组')} onpick={pickTab} small scroll={!desk} /></div>
          {/if}
        {/snippet}

        {#if showTotals}
          <section class="hub-totals" class:hub-home-totals={hubSplit} class:stale={!!sections?.stale}>
            {#if desk}
              <!-- The heading and the ranges on one line; under them the amount and the three figures as four even tiles,
                   two over each of the page's columns (用户：整体的排版布局也不高级). -->
              <div class="totals-head">
                {@render statsHeader(true)}
                {@render rangeBar()}
              </div>
              {#if summary}
                <div class="stat-row">
                  <div class="stat-lead">{@render heroWords(true)}</div>
                  {@render kpiFigures()}
                </div>
              {/if}
            {:else}
              {@render statsHeader()}
              {@render heroWords()}
              {@render rangeBar()}
              {@render kpiFigures()}
            {/if}
          </section>
          {#if sections?.exhaustedAlerts?.length}
            {@const alerts = sections.exhaustedAlerts}
            {#if alerts.length === 1}
              <div class="exhausted-bar single" role="status">
                <button type="button" class="exhausted-single" title={alerts[0].text} onclick={() => openDetail(alerts[0].entry, alerts[0].accountKey ?? null)}>
                  <span class="exhausted-dot" aria-hidden="true"></span>
                  <span class="exhausted-text">{alerts[0].text}</span>
                  <svg class="exhausted-arrow" width="11" height="11" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
                </button>
              </div>
            {:else if !desk}
              <div class="exhausted-bar collapsible" class:open={exhaustedOpen} role="status">
                <button
                  type="button"
                  class="exhausted-summary"
                  aria-expanded={exhaustedOpen}
                  onclick={() => (exhaustedOpen = !exhaustedOpen)}
                >
                  <span class="exhausted-dot" aria-hidden="true"></span>
                  <span class="exhausted-text">{t('{n} 项订阅额度已用完', { n: alerts.length })}</span>
                  <svg class="exhausted-chevron" class:open={exhaustedOpen} width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 4.5L6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
                </button>
                {#if exhaustedOpen}
                  <div class="exhausted-menu">
                    {#each alerts as item (item.key)}
                      <button
                        type="button"
                        class="exhausted-row"
                        title={item.text}
                        onclick={() => { exhaustedOpen = false; openDetail(item.entry, item.accountKey ?? null); }}
                      >
                        <span class="exhausted-text">{item.text}</span>
                        <svg class="exhausted-arrow" width="11" height="11" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>
            {:else}
              <div class="exhausted-bar" role="status">
                <span class="exhausted-dot inline-dot" aria-hidden="true"></span>
                <div class="exhausted-items">
                  {#each alerts as item, idx (item.key)}
                    {#if idx > 0}<span class="exhausted-sep" aria-hidden="true">·</span>{/if}
                    <button type="button" class="exhausted-link" onclick={() => openDetail(item.entry, item.accountKey ?? null)}>
                      <span>{item.text}</span>
                      <svg class="exhausted-arrow" width="11" height="11" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
                    </button>
                  {/each}
                </div>
              </div>
            {/if}
          {/if}
        {/if}

        {#if sections?.fleet}
          <section class="hub-fleet" class:after-totals={hubSplit && !!sections.statistics}>{@render sections.fleet()}</section>
        {/if}

        {#if !sections || sections.statistics}
        <div class="stats" class:hub-breakdown={hubBreakdown} class:stale={!!sections?.stale} class:history-full={fullHistory} class:empty-only={!!sections?.emptyUsageOnly}>
          {#if sections?.emptyUsageOnly}
            <div class="usage-empty-pane">
              <div class="stats-head">
                <span class="stats-title">{sections.statsTitle ?? t('统计')}</span>
              </div>
              {#if !sections.hideRanges && rangeChoices.length > 1}
                <div class="ranges"><StagePills options={rangeChoices} chosen={chosenRange} label={t('统计范围')} onpick={pickRange} busy={reading} scroll bare /></div>
              {/if}
              <p class="usage-empty-card">{sections.emptyUsage ?? t('此时段暂无调用')}</p>
            </div>
          {:else}
            {@const sharing = summary && (hubBreakdown ? countedWithTokens >= 1 : countedWithTokens >= 2)}
            {#if !fullHistory}
              <div class="stats-a" class:paired={sharing}>
                {#if summary}
                  <div class="part figures-part">
                    <div class="trend" class:reading>
                      <div class="trend-head"><span>{t('{unit} Token', { unit: data.chartUnit })}</span><span class="span num">{data.chartSpan}</span></div>
                      <div class="trend-chart" bind:clientHeight={trendRoom}>
                        <div class="trend-fill">
                          <StageChart {data} height={desk ? Math.max(210, trendRoom) : 156} draw={intro} />
                        </div>
                      </div>
                    </div>
                  </div>
                  {#if sharing}
                    <div class="panel shares" class:reading>
                      <div class="panel-head"><span>{t('工具占比')}</span><span class="quiet">{t('按 Token')}</span></div>
                      <div class="shares-ring"><StageRing {data} draw={intro} size={desk ? 148 : 128} /></div>
                    </div>
                  {/if}
                {/if}
              </div>
            {/if}
            <!-- Keep one history instance across breakpoints so rotating retains its query and cursor. -->
            <div class:stats-b={!fullHistory}>
              <div class={fullHistory ? 'history-full-pane' : 'part cards'}>
                {#if fullHistory}
                  <div class="history-full-bar">
                    <div class="stats-head">{t('请求记录')}</div>
                    <div class="history-tabs"><StagePills options={tabs} chosen="history" label={t('卡片分组')} onpick={pickTab} small /></div>
                  </div>
                {:else if hubBreakdown || desk}
                  <div class="details-head">
                    <h3 class="details-title">{t('用量明细')}</h3>
                    {#if tabs.length > 1}
                      {@render groupTabs()}
                    {/if}
                  </div>
                {:else}
                  {@render groupTabs()}
                {/if}

                {#if showingHistory}
                  <StageHistory {desk} liveVersion={live.version} />
                {:else if showingSessions && sessions}
                  <div class="list">
                    {#each sessionsListed as s, i (sessionKey(s, i))}
                      <StageSession {s} order={i} enter={entering} open={sessionOpen(sessionKey(s, i))} ontoggle={() => toggleSession(sessionKey(s, i))} />
                    {/each}
                    {#if sessionRows.length > SHOWN}
                      <button class="more" onclick={() => (everySession ? closeList : openList)('sessions')}>
                        {everySession ? t('收起') : t('查看更多 {n} 个会话', { n: sessionRows.length - sessionsListed.length })}</button>
                    {/if}
                    {#each sessionNotes as note, i (i)}<p class="note">{note.label}</p>{/each}
                  </div>
                {:else}
                  {@render providerList()}
                {/if}
              </div>
            </div>
          {/if}
        </div>
        {#if shownRows.length && !fullHistory}
          <section class="services-band" class:stale={!!sections?.stale}>
            <StagePlans {entries} enter={intro} devicePrefix={!!sections?.deviceHeader} sectionTitle={sections?.latestTitle} onselect={openDetail} />
          </section>
        {/if}
        {/if}
        {#if sections?.deviceActivity}
          <section class="hub-device-activity" class:stale={!!sections?.stale}>{@render sections.deviceActivity()}</section>
        {/if}
        {#snippet providerList()}
          <div class="list cards-grid" class:held={regrouping} inert={regrouping} aria-busy={regrouping}>
            {#if !cardList.length}<p class="note center">{sections?.emptyUsage ?? t('此时段暂无调用')}</p>{/if}
            {#each listed as p, i (p.id)}
              <StageCard {p} part={parts.get(p.id) ?? 0} order={i} enter={entering} glow={glowing.has(p.id)} />
            {/each}
            {@render moreCards()}
          </div>
        {/snippet}
        {#snippet moreCards()}
          {#if unlisted || folds}
            <button class="more" onclick={() => (folds ? closeList : openList)(data.grouping ?? '')}>
              {folds ? t('收起') : t(data.grouping === 'project' ? '查看更多 {n} 个项目' : '查看更多 {n} 个模型', { n: unlisted })}</button>
          {/if}
        {/snippet}

        <footer class="foot">
          {#if sections}{@render sections.footer()}{:else}
          <p class="read-only">{live.interval >= 3
              ? t('只读：实时数字每 {n} 秒从电脑上的 Starmeter 读一次', { n: live.interval })
              : t('只读：实时数字每 {n} 秒从电脑上的 Starmeter 读一次，休息时每 2.5 秒', { n: live.interval })}</p>
          {/if}
        </footer>
      </section>
    </div>
  </div>
  <!-- A tap's stars and ring, over everything and in the way of nothing (StageDrift draws them). -->
  <canvas class="taps" bind:this={tapLayer} aria-hidden="true"></canvas>
  <StageDetailSheet entry={inspectedEntry} focusAccount={inspectedAccount} onclose={() => { inspectedKey = null; inspectedAccount = null; }} />
</div>

<style>
  .stage {
    --ink: rgba(240, 244, 255, 0.96);
    --ink-2: rgba(214, 222, 255, 0.68);
    --ink-3: rgba(214, 222, 255, 0.44);
    --glass: rgba(255, 255, 255, 0.055);
    --glass-strong: rgba(255, 255, 255, 0.1);
    --glass-edge: rgba(255, 255, 255, 0.11);
    --line: rgba(214, 222, 255, 0.18);
    --line-faint: rgba(214, 222, 255, 0.09);
    --lift: 0 10px 30px -18px rgba(0, 0, 0, 0.7);
    --pill: rgba(255, 255, 255, 0.16);
    --pill-glow: rgba(140, 170, 255, 0.25);
    --shine: rgba(255, 255, 255, 0.35);
    --bubble: rgba(18, 30, 72, 0.94);
    --star: rgb(165, 180, 252);
    --on-star: rgb(12, 22, 60);
    --warn: rgb(255, 178, 92);
    --good: rgb(74, 222, 128);
    --sky-top: var(--night-top);
    --sky-mid: var(--night-mid);
    --sky-low: var(--night-low);
    --dot: rgba(255, 255, 255, 0.07);
    --halo: rgba(196, 216, 255, 0.32);
    /* The edges' colours: the sky's top and its foot, flat, for the browser's bars to take. */
    --edge-top: var(--sky-top);
    --edge-bottom: var(--sky-low);
    /* Clears both iOS notch/Dynamic Island and macOS Safari fullscreen toolbar/menu-bar overlay. */
    --safe-top: max(env(safe-area-inset-top), var(--vp-top, 0px));
    /* One scale for the page, as the panel's: figures in the rounded face (Figure.svelte), at 600; words in the panel's
       own face (system, PingFang SC or TC by language; by hand in 手绘). */
    --text-face: inherit;
    --fig-l: 20px;
    --fig-m: 17px;
    --type-title: 15px;
    --type-head: 13px;
    --type-caption: 12px;
    --type-small: 11px;
    position: absolute;
    inset: 0;
    overflow: hidden;
    color: var(--ink);
    background: var(--edge-bottom);
    -webkit-tap-highlight-color: transparent;
  }
  .stage.light {
    --ink: rgba(14, 24, 66, 0.94);
    --ink-2: rgba(14, 24, 66, 0.62);
    --ink-3: rgba(14, 24, 66, 0.42);
    --glass: rgba(255, 255, 255, 0.66);
    --glass-strong: rgba(14, 29, 76, 0.07);
    --glass-edge: rgba(14, 29, 76, 0.08);
    --line: rgba(14, 29, 76, 0.16);
    --line-faint: rgba(14, 29, 76, 0.08);
    --lift: 0 12px 30px -20px rgba(40, 60, 140, 0.45);
    --pill: rgba(255, 255, 255, 0.96);
    --pill-glow: rgba(80, 100, 200, 0.18);
    --shine: rgba(120, 140, 255, 0.35);
    --bubble: rgba(255, 255, 255, 0.97);
    --star: rgb(88, 79, 227);
    --on-star: #fff;
    --warn: rgb(214, 104, 0);
    --good: rgb(22, 163, 74);
    --sky-top: #DCE3FF;
    --sky-mid: #EEF0FF;
    --sky-low: #F7F6FF;
    --dot: rgba(14, 29, 76, 0.07);
    --halo: rgba(120, 140, 255, 0.22);
  }

  /* MARK: The sky: brighter, and its light quicker, while the AI works; still while it rests. */
  .sky {
    position: absolute;
    inset: 0;
    overflow: hidden;
    /* Flat at the top (the status bar's band) and at the foot (the toolbar's), the night between. */
    background: linear-gradient(180deg, var(--edge-top) 0, var(--sky-top) 72px, var(--sky-mid) 48%, var(--sky-low) calc(100% - 90px), var(--edge-bottom) 100%);
    pointer-events: none;
  }
  .lights {
    position: absolute;
    inset: 0;
    mask-image: linear-gradient(180deg, transparent 0, transparent 40px, #000 150px, #000 calc(100% - 160px), transparent calc(100% - 60px));
    -webkit-mask-image: linear-gradient(180deg, transparent 0, transparent 40px, #000 150px, #000 calc(100% - 160px), transparent calc(100% - 60px));
  }
  .edge { position: absolute; left: 0; right: 0; z-index: 6; pointer-events: none; }
  .taps { position: absolute; inset: 0; width: 100%; height: 100%; z-index: 35; pointer-events: none; }
  /* A Home Screen web app on its side: iOS fills the notch's sides with one colour, the sky's top (app.css), and the sky
     is that one colour too (its stars and lights as ever), so page and sides are one (用户：横屏的时候，左右两侧颜色还是
     不好，没有原来的一体性强). */
  @media (orientation: landscape) {
    :global(:root.web-app) .sky { background: var(--bar-top, var(--edge-top)); }
    :global(:root.web-app) .edge { background: var(--bar-top, var(--edge-top)); }
    /* The lights over it fade out towards the sides, so the page's edges are that colour as the sides are, and no line
       shows where they meet (用户：还是有两根线). */
    :global(:root.web-app) .sky::after {
      content: '';
      position: absolute;
      inset: 0;
      background: linear-gradient(90deg, var(--bar-top, var(--edge-top)) 0, var(--bar-top, var(--edge-top)) 8px, transparent 96px, transparent calc(100% - 96px), var(--bar-top, var(--edge-top)) calc(100% - 8px), var(--bar-top, var(--edge-top)) 100%);
    }
  }
  .edge.top { top: 0; height: max(1px, env(safe-area-inset-top)); background: var(--edge-top); }
  /* Safari 26 bottom bar tinting uses the invisible .bar-tint.bottom sampler (first-frame.css).
     Keep height: 0 here so scrolling content uses 100% of the screen down through the iOS home-indicator zone
     instead of being clipped by an opaque safe-area slab in standalone Web App mode. */
  .edge.bottom { bottom: 0; height: 0; background: var(--edge-bottom); }
  .aurora {
    position: absolute;
    width: 120vmax;
    height: 120vmax;
    border-radius: 50%;
    will-change: transform;
    opacity: 0.7;
    transition: opacity 1.2s;
    animation: drift 38s ease-in-out infinite alternate;
  }
  .working .aurora { opacity: 1; }
  .aurora.one { left: -40vmax; top: -62vmax; background: radial-gradient(closest-side, rgba(120, 150, 255, 0.34), transparent); }
  .aurora.two { right: -55vmax; top: -20vmax; background: radial-gradient(closest-side, rgba(110, 230, 190, 0.14), transparent); animation-duration: 47s; animation-direction: alternate-reverse; }
  .light .aurora.one { background: radial-gradient(closest-side, rgba(150, 170, 255, 0.45), transparent); }
  .light .aurora.two { background: radial-gradient(closest-side, rgba(120, 220, 190, 0.3), transparent); }
  .stage:not(.working) .aurora { animation-play-state: paused; }
  @keyframes drift {
    from { transform: translate3d(0, 0, 0) rotate(0deg); }
    to { transform: translate3d(8vmax, 6vmax, 0) rotate(25deg); }
  }
  .dots {
    position: absolute;
    inset: 0;
    background-image: radial-gradient(circle, var(--dot) 1px, transparent 1.4px);
    background-size: 22px 22px;
    mask-image: radial-gradient(ellipse 90% 60% at 50% 15%, #000, transparent);
    -webkit-mask-image: radial-gradient(ellipse 90% 60% at 50% 15%, #000, transparent);
  }
  .star {
    position: absolute;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 0 6px rgba(200, 220, 255, 0.9);
    opacity: 0.2;
    animation: twinkle 4s ease-in-out infinite;
  }
  .light .star { display: none; }
  @keyframes twinkle { 50% { opacity: 0.85; } }
  .asleep .aurora, .asleep .star, .asleep :global(.tip), .asleep :global(.orbit), .asleep :global(.beat::after) { animation-play-state: paused; }
  .still .aurora, .still .star { animation: none; }
  /* Waking: a light runs down the page. */
  .sweep {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 60%;
    z-index: 30;
    pointer-events: none;
    background: radial-gradient(ellipse 70% 60% at 50% 50%, rgba(140, 255, 200, 0.28), transparent 70%);
    animation: sweep 1.5s cubic-bezier(0.3, 0.6, 0.2, 1) forwards;
  }
  .light .sweep { background: radial-gradient(ellipse 70% 60% at 50% 50%, rgba(40, 200, 130, 0.22), transparent 70%); }
  @keyframes sweep { from { transform: translateY(-60%); opacity: 0; } 25% { opacity: 1; } to { transform: translateY(170%); opacity: 0; } }

  /* MARK: A turn done */
  .turn-done {
    position: absolute;
    left: 50%;
    top: calc(12px + var(--safe-top));
    z-index: 40;
    transform: translateX(-50%);
    width: min(440px, calc(100% - 28px));
    border-radius: 20px;
    color: var(--ink);
    background: color-mix(in srgb, var(--sky-mid) 80%, transparent);
    backdrop-filter: blur(20px) saturate(1.6);
    -webkit-backdrop-filter: blur(20px) saturate(1.6);
    box-shadow: 0 14px 40px -10px rgba(0, 0, 0, 0.55), inset 0 0 0 1px color-mix(in srgb, var(--good) 45%, transparent);
    animation: drop-in 0.55s cubic-bezier(0.22, 1.3, 0.36, 1);
  }
  .done-body { width: 100%; display: flex; align-items: center; gap: 12px; padding: 12px 16px; text-align: left; }
  @keyframes drop-in { from { opacity: 0; transform: translate(-50%, -24px) scale(0.96); } }
  .tick circle { fill: var(--good); }
  .tick path { fill: none; stroke: #06281A; stroke-width: 2.6; stroke-linecap: round; stroke-linejoin: round; stroke-dasharray: 20; stroke-dashoffset: 20; animation: draw-tick 0.5s ease-out 0.25s forwards; }
  .still .tick path { animation: none; stroke-dashoffset: 0; }
  @keyframes draw-tick { to { stroke-dashoffset: 0; } }
  .done-text { min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .done-title { font-size: var(--type-title); font-weight: 600; }
  .done-detail { font-size: 12px; color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  /* MARK: Layout */
  .scroll {
    position: absolute;
    inset: 0;
    overflow-x: hidden;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
    /* No rubber band: pulled past its top the page used to drag the bar down with it (用户：在页面整体下拉的时候，fix住这里吧). */
    overscroll-behavior-y: none;
  }
  /* On a phone or a tablet the page scrolls the screen itself (flow, see the script; app.css lets the screen scroll):
     the page runs down past the stage, which is the screen's size, and what belongs to the screen (the sky, its edges,
     the taps, a turn done) is fixed to it. Clipped across, as the scroller was. */
  .stage.flow { overflow: visible; overflow-x: clip; }
  .flow .scroll { position: relative; inset: auto; overflow: visible; }
  .flow .sky, .flow .edge, .flow .taps, .flow .sweep, .flow .turn-done { position: fixed; }
  .frame {
    max-width: 600px;
    margin: 0 auto;
    /* The foot clears Safari's floating toolbar, which the page now runs on under. */
    padding: 0 max(18px, env(safe-area-inset-right)) calc(76px + env(safe-area-inset-bottom)) max(18px, env(safe-area-inset-left));
    display: flex;
    flex-direction: column;
  }
  /* Standalone Web App / PWA mode has no Safari floating bottom toolbar: keep only clean home-indicator breathing room. */
  @media (display-mode: standalone) {
    .frame { padding-bottom: calc(20px + env(safe-area-inset-bottom)); }
  }
  .lead, .rest { display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  .rest { margin-top: 18px; }
  .stats, .stats-a, .stats-b { display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  .stats { margin-top: 10px; }
  .stats.stale { opacity: 0.68; }
  .stats-head { display: flex; align-items: center; gap: 10px; min-width: 0; margin: 8px 2px -4px; font-size: 17px; font-weight: 600; letter-spacing: -0.01em; color: var(--ink); }
  .stats-title { flex: none; }

  /* A phone on its side: the monitor held still on the left, the rest scrolling on the right. */
  /* As tall as what is seen of the page, not the window's height under Safari's bars. */
  .side .scroll { overflow: hidden; bottom: auto; height: min(100%, var(--visible-h, 100dvh)); }
  .side .frame {
    max-width: none;
    height: 100%;
    box-sizing: border-box;
    padding: var(--safe-top) max(20px, env(safe-area-inset-right)) 0 max(20px, env(safe-area-inset-left));
    display: grid;
    grid-template-columns: minmax(320px, 56%) minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
    column-gap: 22px;
  }
  .side .bar { grid-column: 1; grid-row: 1; }
  /* The curve gives way first; past its least, the monitor scrolls rather than lose its foot. */
  .side .lead {
    grid-column: 1;
    grid-row: 2;
    padding-bottom: max(12px, env(safe-area-inset-bottom));
    min-height: 0;
    overflow-y: auto;
    scrollbar-width: none;
    display: grid;
    grid-template-rows: minmax(0, 1fr);
  }
  .side .lead::-webkit-scrollbar { display: none; }
  .side .monitor-box { grid-row: 1; grid-column: 1; min-height: 0; height: 100%; }
  .side .rest {
    grid-column: 2;
    grid-row: 1 / span 2;
    margin: 0;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
    padding: 14px 2px calc(24px + env(safe-area-inset-bottom));
    scrollbar-width: none;
  }
  .side .rest::-webkit-scrollbar { display: none; }
  /* On a phone or a tablet, on its side as upright, the page scrolls the screen (flow): turning it changes only the
     columns, never the kind of page. The bar and the monitor stay put on the left (sticky, over the whole page, so
     they span both rows); the rest runs down the right. */
  .flow.side .scroll { overflow: visible; height: auto; }
  .flow.side .frame { height: auto; min-height: var(--visible-h, 100svh); }
  .flow.side .bar { grid-row: 1 / span 2; align-self: start; position: sticky; top: var(--safe-top); z-index: 5; }
  .flow.side .lead {
    grid-row: 1 / span 2;
    align-self: start;
    position: sticky;
    top: calc(var(--safe-top) + 50px);
    margin-top: 50px;
    box-sizing: border-box;
    height: calc(var(--visible-h, 100svh) - var(--safe-top) - 50px);
  }
  .flow.side .rest { overflow: visible; }

  /* A computer's or a tablet's window: a page, the monitor large beside what is happening, the figures under both. */
  .desk .frame {
    /* One pair of columns down the whole page: the figures under the monitor keep its columns, one gutter from the top
       to the foot (用户：这都没对齐). */
    --columns: minmax(0, 1fr) minmax(0, 1fr);
    --gutter: 16px;
    max-width: 1320px;
    box-sizing: border-box;
    padding: 0 40px 40px;
    display: grid;
    grid-template-columns: var(--columns);
    column-gap: var(--gutter);
    align-items: start;
  }
  /* Preserve top safe-area inset on desktop so Safari fullscreen menu-bar reveal never clips the header under .edge.top. */
  .desk .bar { grid-column: 1 / -1; margin: 0 -40px; padding: var(--safe-top) 40px 0; height: 72px; }
  /* The monitor as tall as what is beside it, its curve filling it; what happened reaching down to the same line. Never
     taller than what is seen under the bar, though: with many sessions and long titles beside it the curve would grow
     past the screen's foot, its 1 分钟前 · 现在 out of sight. */
  .desk .lead {
    grid-column: 1;
    align-self: stretch;
    max-height: calc(var(--visible-h, 100dvh) - 72px - var(--safe-top) - 30px);
    display: flex;
    flex-direction: column;
    margin-top: 6px;
  }
  .desk .monitor-box { flex: 1; display: flex; flex-direction: column; }
  .desk .monitor-box > :global(.monitor),
  .desk .monitor-box > :global(.plot) { flex: 1; display: flex; flex-direction: column; }
  .desk .rest { display: contents; }
  .desk .activity-box {
    grid-column: 2;
    align-self: stretch;
    max-height: calc(var(--visible-h, 100dvh) - 72px - var(--safe-top) - 30px);
    min-height: 0;
    display: flex;
    flex-direction: column;
    margin-top: 6px;
  }
  .desk .activity-box > :global(.activity),
  .desk .activity-box > :global(.details) { flex: 1; min-height: 0; }
  .desk .activity-box :global(.feed) { flex: 1; }
  /* Hub Live view: chart, device list (multi-device) and activity each occupy a full-width row cleanly stacked vertically. */
  .hub-stack.desk .lead { grid-column: 1 / -1; max-height: none; align-self: auto; }
  .hub-stack.desk .activity-box { grid-column: 1 / -1; max-height: none; align-self: auto; margin-top: 18px; }
  .hub-stack.side .scroll { overflow-y: auto; bottom: 0; height: auto; }
  .hub-stack.side .frame {
    display: flex;
    flex-direction: column;
    height: auto;
    padding: 0 max(20px, env(safe-area-inset-right)) calc(36px + env(safe-area-inset-bottom)) max(20px, env(safe-area-inset-left));
  }
  .hub-stack.side .lead { overflow: visible; padding-bottom: 0; display: flex; flex-direction: column; }
  .hub-stack.side .rest { overflow: visible; padding: 0; margin-top: 18px; }
  /* Under the totals, one band down the page on the page's own two columns: the trend and the shares in a row as tall
     as each other, then the cards two to a row, every row as tall as its tallest card (用户：东一块西一块的). */
  .desk .stats { grid-column: 1 / -1; display: flex; flex-direction: column; gap: var(--gutter); margin-top: 12px; min-width: 0; }
  .desk .stats-a { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--gutter); align-items: stretch; }
  .desk .stats-a.paired { grid-template-columns: var(--columns); }
  .desk .stats-a > * { min-width: 0; }
  .desk .cards-grid { display: grid; grid-template-columns: var(--columns); gap: var(--gutter); align-items: stretch; }
  .desk .cards-grid > :is(.more, .note) { grid-column: 1 / -1; justify-self: center; }
  .desk .stats.history-full, .desk .stats.empty-only { margin-top: 22px; }
  .services-band { display: flex; flex-direction: column; min-width: 0; margin-top: 22px; }
  .services-band.stale { opacity: 0.68; }
  .desk .services-band { grid-column: 1 / -1; margin-top: 26px; }
  .hub-mode.narrow .frame { max-width: 960px; box-sizing: border-box; }
  .hub-mode.narrow .rest { margin-top: 8px; }
  .hub-offline-bar {
    display: flex;
    align-items: center;
    gap: 7px;
    margin-top: 6px;
    padding: 8px 14px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--warn) 14%, var(--glass));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--warn) 45%, var(--glass-edge));
    font-size: 12.5px;
    font-weight: 500;
    color: var(--warn);
  }
  .hub-offline-bar i { width: 7px; height: 7px; border-radius: 50%; background: var(--warn); flex: none; }
  .hub-admin-bar {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 6px;
    padding: 6px 6px 6px 14px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--star) 12%, var(--glass));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 40%, var(--glass-edge));
    font-size: 12.5px;
    color: var(--ink);
  }
  .hub-admin-bar span { flex: 1; min-width: 0; line-height: 1.4; }
  .hub-admin-bar b { font-weight: 600; color: var(--star); }
  .hub-admin-bar button {
    flex: none;
    height: 28px;
    padding: 0 12px;
    border: 0;
    border-radius: 99px;
    background: var(--glass-strong);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font: inherit;
    font-size: 12px;
    color: var(--ink);
    cursor: pointer;
  }
  .desk .hub-admin-bar { grid-column: 1 / -1; }
  .admin-chip {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    height: 28px;
    padding: 0 4px 0 11px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--star) 16%, var(--glass));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 45%, var(--glass-edge));
    color: var(--star);
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    flex: none;
  }
  .admin-leave {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .admin-leave svg { fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; }
  .admin-leave:hover { background: color-mix(in srgb, var(--star) 20%, transparent); }
  .desk .hub-offline-bar { grid-column: 1 / -1; }
  .hub-top { display: flex; flex-direction: column; gap: 12px; min-width: 0; margin-top: 6px; }
  .desk .hub-top { grid-column: 1 / -1; margin-bottom: 14px; }
  .hub-device-pair { display: flex; flex-direction: column; gap: 16px; min-width: 0; margin-top: 6px; }
  .device-head-col, .device-now-col { display: flex; flex-direction: column; min-width: 0; }
  .desk .hub-device-pair {
    grid-column: 1 / -1;
    gap: 16px;
    margin-top: 8px;
  }
  .hub-device-activity { display: flex; flex-direction: column; min-width: 0; margin-top: 18px; }
  .hub-device-activity.stale { opacity: 0.68; }
  .desk .hub-device-activity { grid-column: 1 / -1; margin-top: 22px; }
  .exhausted-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 13px;
    border-radius: 14px;
    background: color-mix(in srgb, rgb(255, 92, 92) 11%, var(--glass));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, rgb(255, 92, 92) 38%, var(--glass-edge));
    font-size: 12.5px;
    line-height: 1.4;
    color: var(--ink);
    min-width: 0;
  }
  .exhausted-bar.single,
  .exhausted-bar.collapsible {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 0;
    padding: 0;
    overflow: hidden;
  }
  .desk .exhausted-bar { grid-column: 1 / -1; margin-top: 10px; }
  .exhausted-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: rgb(255, 102, 102);
    flex: none;
  }
  .exhausted-dot.inline-dot { align-self: flex-start; margin-top: 6px; }
  .light .exhausted-dot { background: rgb(217, 56, 56); }
  .exhausted-single,
  .exhausted-summary {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-width: 0;
    padding: 9px 13px;
    color: var(--ink);
    font: inherit;
    font-weight: 550;
    text-align: left;
    cursor: pointer;
    transition: background-color 0.15s;
  }
  .exhausted-single:hover,
  .exhausted-summary:hover { background: color-mix(in srgb, var(--ink) 4%, transparent); }
  .exhausted-text {
    flex: 1 1 auto;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .exhausted-chevron {
    flex: none;
    color: var(--ink-2);
    transition: transform 0.18s ease;
  }
  .exhausted-chevron.open { transform: rotate(180deg); }
  .exhausted-menu {
    display: flex;
    flex-direction: column;
    border-top: 0.5px solid color-mix(in srgb, rgb(255, 92, 92) 24%, var(--line-faint));
  }
  .exhausted-row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-width: 0;
    padding: 9px 13px 9px 28px;
    color: var(--ink);
    font: inherit;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background-color 0.15s;
  }
  .exhausted-row + .exhausted-row {
    border-top: 0.5px solid color-mix(in srgb, rgb(255, 92, 92) 16%, var(--line-faint));
  }
  .exhausted-row:hover { background: color-mix(in srgb, var(--ink) 4%, transparent); }
  .exhausted-items {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px 8px;
    min-width: 0;
  }
  .exhausted-sep { color: var(--ink-3); user-select: none; }
  .exhausted-link {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 0;
    color: var(--ink);
    font: inherit;
    font-weight: 550;
    text-align: left;
    cursor: pointer;
    max-width: 100%;
    overflow-wrap: anywhere;
    transition: opacity 0.15s;
  }
  .exhausted-link:hover { opacity: 0.8; }
  .exhausted-arrow { flex: none; color: var(--ink-2); }
  .details-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    min-width: 0;
    margin: 0 2px -4px;
  }
  .details-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: var(--ink);
  }
  /* On a computer's screen every section's heading alike (统计, 设备, 用量明细, 最新状态). */
  .desk .details-title { font-size: 18px; font-weight: 650; letter-spacing: -0.01em; }
  /* The tabs take the rest of the line, right-aligned. Not flex: none: on a phone .tabs is a size container
     (phone-tabs), which has no width of its own, and 工具 / 模型 shrank to a sliver off the right edge. */
  .details-head :global(.tabs) { flex: 1 1 0; min-width: 0; justify-content: flex-end; margin-top: 0; height: auto; }
  .hub-totals { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  .hub-totals.stale { opacity: 0.68; }
  .desk .hub-totals { grid-column: 1 / -1; margin-top: 22px; gap: 14px; }
  .desk .hub-totals.hub-home-totals { margin-top: 8px; }
  .totals-head { display: flex; align-items: center; justify-content: space-between; gap: 16px; min-width: 0; }
  .totals-head .stats-head { flex: none; gap: 10px; }
  .desk .totals-head .ranges { flex: 0 1 auto; min-width: 0; }
  .desk .totals-head .ranges > :global(*) { flex: none; }
  /* Four even tiles, the amount the first: two over each of the page's columns, edges on its gutter. */
  .stat-row { display: grid; grid-template-columns: calc((100% - 3 * var(--gutter)) / 4) minmax(0, 1fr); gap: var(--gutter); align-items: stretch; }
  .stat-row .figures { gap: var(--gutter); }
  .stat-lead, .desk .stat-row .figure {
    box-sizing: border-box;
    padding: 16px 18px;
    border-radius: 18px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    min-width: 0;
  }
  .stat-lead { background: var(--glass-strong); }
  /* The amount's tile named as the others are, one quiet line (its range plain, not bold). */
  .stat-lead .hero-label { flex-wrap: nowrap; gap: 4px; font-size: 12px; white-space: nowrap; overflow: hidden; }
  .stat-lead .hero-label .range { color: inherit; font-weight: inherit; }
  .stat-lead .amount { margin-top: 6px; font-size: 28px; }
  .desk .stat-row .figure-label { font-size: 12px; }
  .desk .stat-row .figure-value { margin-top: 6px; font-size: 28px; line-height: 1.1; letter-spacing: -0.02em; }
  .hub-fleet { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .desk .hub-fleet { grid-column: 1 / -1; margin-top: 10px; }
  .desk .hub-fleet.after-totals { margin-top: 18px; }
  .desk .stats.hub-breakdown { margin-top: 18px; row-gap: 12px; }
  .desk .stats.history-full, .desk .stats.empty-only { display: block; }
  .usage-empty-pane { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  .usage-empty-card {
    margin: 0;
    padding: 18px 20px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    font-size: 13.5px;
    line-height: 1.5;
    color: var(--ink-2);
  }
  .history-full-pane { display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  .history-full-bar { display: flex; align-items: center; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  .history-tabs { display: flex; align-items: center; }
  .part { display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  .desk .figures-part { height: 100%; }
  .desk .trend { flex: 1; display: flex; flex-direction: column; }
  .desk .trend-chart { position: relative; flex: 1; min-height: 210px; }
  .desk .trend-fill { position: absolute; inset: 0; }
  .desk .shares { display: flex; flex-direction: column; }
  .desk .shares-ring { flex: 1; display: flex; flex-direction: column; justify-content: center; padding: 4px 0; }
  /* The ring and its legend one group in the middle of the card, the legend no wider than it reads (用户：问题很大). */
  .desk .shares-ring :global(.ring-block) { justify-content: center; gap: 36px; }
  .desk .shares-ring :global(.legend-room) { flex: 0 1 280px; }
  .desk .foot { grid-column: 1 / -1; margin-top: 30px; }

  /* MARK: The bar */
  .bar {
    position: sticky;
    top: 0;
    z-index: 5;
    display: flex;
    align-items: center;
    gap: 10px;
    height: 54px;
    margin: 0 -18px;
    padding: var(--safe-top) 18px 0;
  }
  /* Eased only where the room above it changes under the pointer: a Mac's fullscreen toolbar sliding in. On a phone the
     room is the status bar's, and it changes as the phone turns: eased, the bar slid down after the turn and settled
     (用户：横屏再恢复竖屏的时候上面那一栏会有个向下再向上的动作). */
  .desk:not(.touch) .bar { transition: padding-top 0.15s; }
  /* Scrolled, the bar is the status bar's own colour carried down: one band at the top of the screen. Solid: the
     status bar's own colour (Safari takes it from the samplers at the top edge, index.html) carried on down; see-through,
     what scrolled under it showed and the two read as different colours. Drawn under the bar from one edge of the window
     to the other: as wide as the page's column only, on a wide screen it was a darker box under the browser's toolbar
     (用户：最上面这一条的背景似乎也有问题). Fixed to the window's top, as tall as the bar, so the page grows no wider. */
  .bar::before {
    content: '';
    position: fixed;
    top: 0;
    left: 0;
    right: var(--scrollbar-w, 0px);
    z-index: -1;
    box-sizing: inherit;
    height: inherit;
    padding-top: inherit;
    pointer-events: none;
    /* Gone quickly as the bar leaves the top, so it doesn't linger above the bar coming down. */
    transition: background-color 0.12s, box-shadow 0.12s;
  }
  .bar.raised::before {
    background-color: var(--edge-top);
    box-shadow: 0 0.5px 0 var(--glass-edge);
    transition-duration: 0.3s;
  }
  /* TOP-ROOM-1: give desktop browsers breathing room below the address bar via sticky margin-top so the bar scrolls
     naturally into top: 0 at its exact 72px/54px height with zero layout jump and zero double-counting in macOS fullscreen. */
  .desk .bar { margin-top: max(0px, calc(14px - var(--safe-top))); }
  @media (hover: hover) and (pointer: fine) {
    .stage:not(.desk):not(.side) .bar { margin-top: max(0px, calc(8px - var(--safe-top))); }
  }
  .side .bar { position: relative; margin: 0; padding: 0; height: 50px; }
  .brand { flex: 1; min-width: 0; display: flex; align-items: center; gap: 10px; }
  .desk .brand { gap: 12px; }
  .brand.hub-brand { flex: 0 0 auto; gap: 8px; overflow: visible; }
  .brand-home { cursor: pointer; border-radius: 10px; transition: opacity 0.15s ease; }
  .brand-home:hover { opacity: 0.86; }
  .brand-home:active { opacity: 0.72; }
  .desk .brand.hub-brand { gap: 10px; }
  .hub-word { font-size: 19px; font-weight: 600; letter-spacing: -0.015em; white-space: nowrap; color: var(--ink); line-height: 1.2; }
  .desk .hub-word { font-size: 23px; font-weight: 700; letter-spacing: -0.02em; }
  .hub-bar-right {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
  }
  .bar[data-tier='narrow'] { gap: 6px; padding-left: 14px; padding-right: 14px; }
  .bar[data-tier='narrow'] .brand.hub-brand { gap: 5px; }
  .bar[data-tier='narrow'] .hub-word { font-size: 15px; font-weight: 600; }
  .bar[data-tier='narrow'] .mode-badge { padding: 1.5px 5.5px; font-size: 10px; }
  .bar[data-tier='narrow'] .hub-bar-right { gap: 5px; }
  @media (max-width: 359px) {
    .bar[data-tier='narrow'] { padding-left: 10px; padding-right: 10px; gap: 4px; }
    .bar[data-tier='narrow'] .hub-word { font-size: 13.5px; }
    .bar[data-tier='narrow'] .mode-badge { padding: 1px 4.5px; font-size: 9.5px; }
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
  .hub-health {
    display: inline-flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    min-width: 128px;
    color: var(--ink-2);
    font-size: 12px;
    white-space: nowrap;
  }
  .hub-health.bad { color: var(--warn); min-width: 0; }
  .health-dot, .badge-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .badge-dot { width: 6px; height: 6px; }
  .health-dot.ok, .badge-dot.ok { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }
  .health-dot.bad, .badge-dot.bad { background: var(--warn); box-shadow: none; }
  .hub-lang {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 32px;
    padding: 0 10px;
    box-sizing: border-box;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    border-radius: 99px;
    font-weight: 600;
    font-size: 12px;
    color: var(--ink);
    cursor: pointer;
    flex: none;
  }
  .hub-lang select { position: absolute; inset: 0; width: 100%; opacity: 0; cursor: pointer; }
  .hub-lang:focus-within { outline: 2px solid var(--star); outline-offset: 2px; }
  .mode-badge.with-dot { gap: 5px; }
  .mode-badge.bad { color: var(--warn); box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--warn) 55%, var(--line)); }
  .share-slot { width: 34px; height: 34px; flex: none; pointer-events: none; }
  .titles { position: relative; flex: 1; min-width: 0; height: 28px; overflow: hidden; }
  .side .titles { height: 26px; }
  .desk .titles { height: 34px; }
  .word, .compact {
    position: absolute;
    left: 0;
    top: 0;
    line-height: 28px;
    white-space: nowrap;
    transition: transform 0.4s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.3s;
  }
  .side .word, .side .compact { line-height: 26px; }
  .desk .word, .desk .compact { line-height: 34px; }
  .word { display: inline-flex; align-items: center; gap: 8px; font-size: 20px; font-weight: 600; letter-spacing: -0.015em; }
  .side .word { font-size: 19px; }
  .desk .word { font-size: 24px; font-weight: 700; letter-spacing: -0.02em; }
  .mode-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 2px 7px;
    border-radius: 6px;
    font-family: var(--text-face);
    font-size: 11px;
    font-weight: 600;
    line-height: 1.25;
    letter-spacing: 0.02em;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 1px var(--line);
    white-space: nowrap;
    flex: none;
  }
  .desk .mode-badge { padding: 2px 8px; font-size: 11.5px; }
  /* Another computer's name can be long: it gives way with an ellipsis (its whole name in the title). */
  .badge-text { max-width: 12em; overflow: hidden; text-overflow: ellipsis; }
  .bar[data-tier='narrow'] .badge-text { max-width: 7em; }
  .word.away { transform: translateY(-100%); opacity: 0; }
  /* The figure whole; the word after it (正在工作, the range) gives way with an ellipsis on a narrow bar. */
  .compact { display: flex; align-items: baseline; max-width: 100%; font-family: var(--rounded); font-size: var(--fig-m); font-weight: 600; transform: translateY(100%); opacity: 0; }
  .compact.shown { transform: none; opacity: 1; }
  .compact-range { min-width: 0; overflow: hidden; text-overflow: ellipsis; line-height: 1.3; margin-left: 8px; font-family: var(--text-face); font-size: var(--type-caption); font-weight: 500; color: var(--ink-2); }
  .live { flex: none; display: flex; align-items: center; gap: 6px; font-size: 12.5px; color: var(--ink-2); }
  /* Blinks at each reading: the page is in touch with the computer. */
  .live-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--good); animation: blink 0.9s ease-out; }
  @keyframes blink { from { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 80%, transparent); transform: scale(1.5); } to { box-shadow: 0 0 0 6px transparent; transform: scale(1); } }
  .trouble .live-dot { background: var(--warn); animation: none; }
  .stage:not(.working) .live-dot { background: var(--ink-3); }
  .awake, .look-btn, .share, .github-link {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--ink);
    text-decoration: none;
    cursor: pointer;
    transition: background-color 0.2s, transform 0.2s, color 0.2s;
  }
  .hub-icon-btn {
    width: 34px;
    height: 34px;
  }
  .share.hub-icon-btn { margin-right: 0; }
  .look-wrap { position: relative; flex: none; }
  .look-btn svg:not(.sliders-svg) { fill: none; stroke: currentColor; stroke-width: 1.5; transition: transform 0.25s ease; }
  .look-btn svg:not(.sliders-svg) path { fill: currentColor; stroke: none; }
  .look-btn svg.light { transform: rotate(180deg); }
  .look-btn.open { background: var(--glass-strong); }
  .look-btn .sliders-svg { fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; }
  .look-btn .sliders-svg circle { fill: var(--sky-top); stroke: currentColor; stroke-width: 1.5; }
  .look-menu {
    position: fixed;
    z-index: 40;
    min-width: 224px;
    max-width: calc(100vw - 16px);
    max-height: calc(100dvh - 76px);
    overflow-y: auto;
    box-sizing: border-box;
    padding: 12px 14px;
    border-radius: 18px;
    background: var(--bubble);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), 0 16px 38px rgba(0, 0, 0, 0.32);
    backdrop-filter: blur(22px);
    -webkit-backdrop-filter: blur(22px);
    display: flex;
    flex-direction: column;
    gap: 12px;
    color: var(--ink);
  }
  .look-menu.display-menu { min-width: min(268px, calc(100vw - 16px)); }
  .look-awake-row, .look-lang-row, .look-github-row { padding-top: 8px; border-top: 1px solid var(--line-faint); }
  .look-github-link {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 6px;
    margin: -3px -6px;
    border-radius: 10px;
    color: var(--ink);
    text-decoration: none;
    font-size: 12.5px;
    font-weight: 500;
    line-height: 1.3;
    transition: background-color 0.15s;
  }
  .look-github-link:hover { background: var(--glass-strong); }
  .look-github-link:focus-visible { outline: 2px solid var(--star); outline-offset: 2px; }
  .look-github-text { flex: 1; min-width: 0; white-space: nowrap; }
  .look-github-ext { flex: none; font-size: 12px; color: var(--ink-3); }
  .look-toggle-inner { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .look-note { margin: 0; font-size: 11px; line-height: 1.45; color: var(--ink-3); }
  .lang-choices .look-choice { font-size: 11.5px; padding: 0 6px; }
  /* HUB-DISP-5 & STYLE-2: both Web Page and Hub shrink top-bar icon buttons from 34px to 28px below 360px. */
  @media (max-width: 359px) {
    .awake,
    .look-btn,
    .share,
    .share-slot { width: 28px; height: 28px; }
    .stage:not(.hub-mode) .compact { font-size: 15px; }
    .stage:not(.hub-mode) .compact-range { display: none; }
  }
  .look-row { display: flex; flex-direction: column; gap: 7px; }
  .look-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .look-auto {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 500;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--line);
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 0.2s, color 0.2s;
  }
  .look-auto[aria-checked='true'] {
    background: var(--pill);
    box-shadow: 0 1px 6px var(--pill-glow);
    color: var(--ink);
    font-weight: 600;
  }
  .look-toggle-row { flex-direction: row; align-items: center; justify-content: space-between; padding-top: 8px; border-top: 1px solid var(--line-faint); }
  .look-label { font-size: 12px; font-weight: 500; color: var(--ink-2); }
  .look-choices {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 3px;
    padding: 3px;
    border-radius: 999px;
    background: var(--glass-strong);
    box-shadow: inset 0 0 0 0.5px var(--line);
  }
  .look-choice {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 500;
    text-align: center;
    color: var(--ink-2);
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 0.2s, color 0.2s;
  }
  /* The web page's theme: four, the blackboard (手绘 in the dark) among them (UX-18). */
  .theme-choices { grid-template-columns: repeat(4, minmax(0, 1fr)); }
  .theme-choices .look-choice { padding: 0 4px; }
  /* Following the computer: the look it gives, outlined, so it shows which is in effect (UX-18). */
  .look-choice.following { box-shadow: inset 0 0 0 1px var(--line-strong, var(--line)); color: var(--ink); }
  .look-choice[aria-checked='true'] {
    background: var(--pill);
    box-shadow: 0 1px 6px var(--pill-glow);
    color: var(--ink);
    font-weight: 600;
  }
  .look-switch {
    position: relative;
    width: 38px;
    height: 22px;
    padding: 2px;
    border-radius: 999px;
    background: var(--line);
    cursor: pointer;
    transition: background-color 0.2s;
  }
  .look-switch.on { background: var(--star); }
  .look-switch span {
    display: block;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
    transition: transform 0.2s cubic-bezier(0.22, 1, 0.36, 1);
  }
  .look-switch.on span { transform: translateX(16px); }
  .awake:active, .look-btn:active, .share:active, .github-link:active { background: var(--glass-strong); transform: scale(0.92); }
  @media (hover: hover) {
    .awake:hover, .look-btn:hover, .share:hover, .github-link:hover { background: var(--glass-strong); }
  }
  .share { margin-right: -6px; }
  .awake svg { fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
  .awake svg circle { fill: none; }
  .awake.on { color: #FFD66B; background: rgba(255, 214, 107, 0.16); }
  :global(.light) .awake.on, .sketch .awake.on { color: #E8590C; background: rgba(232, 89, 12, 0.12); }
  /* Not to be had on this page (http): there, fainter, and saying why when tapped. */
  .awake.unoffered { opacity: 0.5; }
  /* What 保持亮屏 just did, under the bar for a moment. */
  .notice {
    position: absolute;
    z-index: 7;
    right: 0;
    top: calc(100% + 4px);
    max-width: min(92vw, 380px);
    margin: 0;
    padding: 7px 14px;
    border-radius: 999px;
    font-size: var(--type-caption);
    line-height: 1.35;
    text-align: center;
    color: var(--ink);
    background: var(--bubble);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    animation: notice 3.2s ease-out both;
  }
  :global(.light) .notice { background: rgba(255, 255, 255, 0.94); }
  @keyframes notice { 0% { opacity: 0; transform: translateY(-6px); } 8%, 85% { opacity: 1; transform: none; } 100% { opacity: 0; } }
  .notice.long { border-radius: 16px; animation-duration: 5.2s; }
  .still .notice { animation: none; }
  .awake.on svg circle { fill: currentColor; }

  /* MARK: The figures for a range */
  .ranges {
    margin: 0 -18px;
    mask-image: linear-gradient(90deg, transparent, #000 18px, #000 calc(100% - 28px), transparent);
    -webkit-mask-image: linear-gradient(90deg, transparent, #000 18px, #000 calc(100% - 28px), transparent);
  }
  .ranges :global(.pills) { max-width: none; width: 100%; padding: 3px 18px; }
  .side .ranges, .desk .ranges { margin: 0; mask-image: none; -webkit-mask-image: none; }
  .side .ranges :global(.pills), .desk .ranges :global(.pills) { padding: 3px 0; }
  .hero-words { transition: opacity 0.35s; }
  .hero { position: relative; padding: 0; transition: opacity 0.35s; }
  .reading { opacity: 0.45; }
  .hero-label { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-size: 13px; color: var(--ink-2); }
  .range { color: var(--ink); font-weight: 600; }
  .sep { opacity: 0.5; }
  .devices { padding: 1px 8px; border-radius: 999px; font-size: 11px; background: var(--glass-strong); }
  /* Tapped (StageDrift): a little hop, as the monitor's figure does. */
  .amount:global(.tapped) { transform-origin: 0 100%; animation: hop 0.42s cubic-bezier(0.3, 1.5, 0.5, 1); }
  @keyframes hop { 40% { transform: translateY(-4px) scale(1.035); } }
  .amount {
    margin: 2px 0 0 -1px;
    font-family: var(--rounded);
    font-size: 34px;
    font-weight: 600;
    letter-spacing: -0.02em;
    color: var(--ink);
    line-height: 1.1;
  }
  .figures { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; margin-top: 0; transition: opacity 0.35s; }
  .figure {
    padding: 10px 12px 11px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    min-width: 0;
  }
  .figure-label { display: block; font-size: 11px; color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .figure-value { display: block; margin-top: 3px; font-family: var(--rounded); font-size: var(--fig-l); font-weight: 600; color: var(--ink); }

  /* MARK: Panels */
  .trend, .panel {
    padding: 14px 14px 12px;
    border-radius: 22px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    transition: opacity 0.35s;
  }
  .trend-head, .panel-head { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; margin-bottom: 8px; font-size: var(--type-head); font-weight: 600; }
  .span, .quiet { font-size: 11px; font-weight: 500; color: var(--ink-3); }
  .tabs { display: flex; justify-content: center; margin-top: 4px; }
  .narrow .tabs, .side .tabs { container: phone-tabs / inline-size; }
  @container phone-tabs (max-width: 350px) {
    .tabs :global(.small .choice) { padding-inline: 6px; }
  }
  @container phone-tabs (max-width: 270px) {
    .tabs :global(.small .choice) { padding-inline: 4px; }
  }
  /* A computer's screen: 统计's heading in a row of its own, the ranges under it and the cards' tabs beside them in rows
     as tall as each other, so what follows starts on one line in both columns. */
  .desk .stats-head { display: flex; align-items: center; height: 30px; margin: 0 2px; font-size: 18px; font-weight: 650; letter-spacing: -0.01em; color: var(--ink); }
  .desk .ranges, .desk .tabs { display: flex; align-items: center; }
  .desk .ranges { height: 38px; }
  .desk .ranges > :global(*) { flex: 1; min-width: 0; }
  .desk .tabs { justify-content: flex-end; margin-top: 0; height: 38px; }
  .desk .figures { margin-top: 0; }
  .desk .figure { box-sizing: border-box; display: flex; flex-direction: column; justify-content: center; }
  .note { margin: -6px 0 0; font-size: 11.5px; color: var(--ink-3); text-align: center; }
  .note.center { margin: 8px 0; }
  .list { display: flex; flex-direction: column; gap: 10px; transition: opacity 0.3s; }
  .list.held { opacity: 0.35; }
  .more {
    align-self: center;
    height: 34px;
    padding: 0 18px;
    border-radius: 999px;
    font-size: 13px;
    font-weight: 600;
    color: var(--star);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .plans-head { margin: 10px 2px -4px; font-size: var(--type-head); font-weight: 600; color: var(--ink-2); }
  .foot { margin-top: 18px; display: flex; flex-direction: column; align-items: center; gap: 10px; }
  .read-only { margin: 0; font-size: 11.5px; line-height: 1.5; color: var(--ink-3); text-align: center; max-width: 34em; }
  @media (hover: hover) {
    .more:hover { background: var(--glass-strong); }
    .stage :global(.session .head:hover) { opacity: 0.86; }
  }

  /* MARK: The computer's background as the panes' material. 实色 (the default): panes of their own faint tint, as above.
     磨砂: frosted panes, the sky blurred through them. 玻璃: clear glass, a bright rim and a light along its top edge. */
  .stage.frosted { --glass: rgba(255, 255, 255, 0.09); --glass-edge: rgba(255, 255, 255, 0.14); --pane-blur: blur(14px) saturate(1.4); }
  .stage.frosted.light { --glass: rgba(255, 255, 255, 0.5); --glass-edge: rgba(255, 255, 255, 0.7); }
  .stage.glass {
    --glass: rgba(255, 255, 255, 0.03);
    --glass-edge: rgba(255, 255, 255, 0.24);
    --pane-blur: blur(8px) saturate(1.8);
    --lift: inset 0 1px 0 rgba(255, 255, 255, 0.2), 0 18px 40px -22px rgba(0, 0, 0, 0.75);
  }
  .stage.glass.light {
    --glass: rgba(255, 255, 255, 0.26);
    --glass-edge: rgba(255, 255, 255, 0.8);
    --lift: inset 0 1px 0 rgba(255, 255, 255, 0.95), 0 14px 32px -20px rgba(40, 60, 140, 0.35);
  }
  .stage:is(.frosted, .glass) :is(.trend, .panel, .figure, .turn-done, .usage-empty-card),
  .stage:is(.frosted, .glass) :global(:is(.card, .session, .plan, .tile, .feed, .fleet-table, .device-row.compact, .device-card, .fleet-empty, .events-card, .now-card, .confirm-card, .plot-body, .details .rows)) {
    backdrop-filter: var(--pane-blur);
    -webkit-backdrop-filter: var(--pane-blur);
  }

  /* MARK: 手绘, as the panel draws it (sketch.css): coloured markers on dotted ivory paper by day, coloured chalk on a
     blackboard by night, in the hand's letters (the page inherits them); panes outlined by hand, of the paper itself; the
     lines (curves, rings, bars) wobble a little, the words never do; the lit choice ringed in coral. */
  .stage.sketch {
    --sky-top: var(--paper);
    --sky-mid: var(--paper);
    --sky-low: var(--paper);
    --ink: var(--label);
    --ink-2: var(--secondary);
    --ink-3: var(--tertiary);
    /* The paper again under each pane, nearly opaque: what floats behind stays out from under the words. */
    --glass: color-mix(in srgb, var(--paper) 80%, transparent);
    --glass-strong: var(--hover);
    --glass-edge: var(--separator);
    --line: var(--separator);
    --line-faint: var(--track);
    --lift: 0 0 0 0 transparent;
    --pill: transparent;
    --pill-glow: transparent;
    --shine: rgba(240, 86, 90, 0.22);
    --bubble: var(--paper);
    --star: var(--accent);
    --on-star: var(--on-accent);
    --good: #37b24d;
    --warn: #e8590c;
    --halo: transparent;
  }
  .stage.sketch:not(.light) { --good: #8ce99a; --warn: #ffa94d; }
  .stage.sketch .sky {
    background-color: var(--paper);
    background-image: var(--grain), var(--glow), var(--shade), radial-gradient(circle, var(--dots) 0.75px, transparent 1.1px);
    background-size: 180px 180px, 100% 100%, 100% 100%, 15px 15px;
  }
  .stage.sketch .lights, .stage.sketch .sweep { display: none; }
  .stage.sketch :is(.trend, .panel, .figure, .turn-done, .look-menu, .usage-empty-card),
  .stage.sketch :global(:is(.card, .session, .plan, .tile, .feed, .fleet-table, .device-row.compact, .device-card, .fleet-empty, .events-card, .now-card, .confirm-card, .plot-body, .details .rows)) {
    box-shadow: inset 0 0 0 1.3px var(--separator);
    border-radius: 18px 7px 17px 8px / 8px 17px 7px 18px;
  }
  .stage.sketch .mode-badge {
    background: transparent;
    box-shadow: inset 0 0 0 1.2px var(--separator);
    border-radius: 8px 4px 7px 5px / 5px 7px 4px 8px;
  }
  .stage.sketch .look-choices {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--separator);
  }
  /* 手绘 with the computer's 磨砂 or 玻璃 (sketch.css has its papers): the panes laid on the paper as sheets of their own.
     磨砂: patches of heavy cold-pressed paper, lighter than the page, its tooth and clouds, what floats behind blurred
     away. 玻璃: tracing paper, what floats behind seen softly through it, fine fibres, a sheen across it, its top edge
     catching the light and the sheet's shadow under it. */
  .stage.sketch.frosted { --glass: var(--frost-pane); --pane-blur: blur(10px) saturate(1.15); }
  .stage.sketch.glass { --glass: var(--trace-pane); --pane-blur: blur(1.5px); }
  .stage.sketch.frosted :is(.trend, .panel, .figure, .turn-done, .usage-empty-card),
  .stage.sketch.frosted :global(:is(.card, .session, .plan, .tile, .feed, .fleet-table, .device-row.compact, .device-card, .fleet-empty, .events-card, .now-card, .confirm-card, .plot-body, .details .rows)) {
    background-image: var(--tooth), var(--mottle);
    background-size: 160px 160px, 320px 320px;
  }
  .stage.sketch.glass :is(.trend, .panel, .figure, .turn-done, .usage-empty-card),
  .stage.sketch.glass :global(:is(.card, .session, .plan, .tile, .feed, .fleet-table, .device-row.compact, .device-card, .fleet-empty, .events-card, .now-card, .confirm-card, .plot-body, .details .rows)) {
    background-image: var(--sheen), var(--fibres);
    background-size: 100% 100%, 360px 360px;
    box-shadow: inset 0 0 0 1.3px var(--separator), inset 0 1px 0 var(--sheen-edge), var(--sheet-shadow);
  }
  .stage.sketch .look-choice[aria-checked='true'],
  .stage.sketch .look-auto[aria-checked='true'] { box-shadow: inset 0 0 0 1.4px var(--coral); }
  .stage.sketch .turn-done { background: var(--paper); }
  .stage.sketch .bar.raised::before { background-color: var(--paper); box-shadow: inset 0 -1px var(--separator); }
  /* The wobble filter on what stands still only (worked out again whenever what it covers is drawn): the live chart draws
     its lines twice by hand itself, and the trend's end stops breathing. */
  .stage.sketch :global(:is(.chart svg, .ring svg, .dial svg, .bar .fill, .model-fill, .window-fill)) { filter: url(#hand); }
  .stage.sketch :global(.chart .pulse) { animation: none; }
  .stage.sketch :global(.pills .pill) {
    background: transparent;
    box-shadow: inset 0 0 0 1.4px var(--coral);
    border-radius: 255px 15px 225px 15px / 15px 225px 15px 255px;
    filter: url(#hand);
  }
  /* The figures in the picture's pens: the headline blue, today green, the minute violet; each card's amount its tool's. */
  .stage.sketch :global(.monitor .big) { color: var(--accent); filter: none; }
  /* No speed yet: a quiet dash in the figures' face, never a pen's colour (it read as a bar). */
  .stage.sketch :global(.monitor .big.unknown) { color: var(--ink-3); }
  .stage.sketch :global(.tick-value[data-figure='today']) { color: #37b24d; }
  .stage.sketch:not(.light) :global(.tick-value[data-figure='today']) { color: #8ce99a; }
  .stage.sketch :global(.card .amount) { color: var(--tint); }
  .stage.sketch .amount :global(.drawn) {
    text-decoration: underline var(--highlight);
    text-decoration-thickness: 0.42em;
    text-underline-offset: -0.34em;
    text-decoration-skip-ink: none;
  }
</style>
