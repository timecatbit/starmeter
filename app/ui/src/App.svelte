<script lang="ts">
  // The panel: which page is on screen (the homepage, a row's page, the module grid), actions and their optimistic
  // display, the window's size, the pinned live mode and the rolling figures.
  import { onMount, tick, untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import { backend, inTauri, keyless, onHub, onPhone, shell } from './lib/backend';
  import Icon from './components/Icon.svelte';
  import { automatic, entryKey, isModule, keepsPanelOpen, opening, passive, sessionsEntry, without } from './lib/detail';
  import { currency } from './lib/format';
  import { PanelInteraction } from './lib/interaction';
  import { GAP, LiveFeed } from './lib/live';
  import { font, width as measure } from './lib/measure';
  import { pageIn, pageOut } from './lib/motion';
  import { answer as answerQuestion, ask, show as showQuestion } from './lib/ask.svelte';
  import { chooseLanguage, language, localize, reads, restoreLanguage, source, t } from './lib/i18n.svelte';
  import { chooseUpdateHints, markUpdatesSeen, pendingUpdates, updateHints } from './lib/updateHints.svelte';
  import { chooseStyle, followStyle, restoreStyle, style } from './lib/style.svelte';
  import { phone, phoneStatus } from './lib/phone.svelte';
  import { keepTheme, keptTheme, paintEdges } from './lib/edges';
  import { chooseShortcut, restoreShortcut, shortcut } from './lib/shortcut.svelte';
  import { composing, grabWindow, panel, watchTyping } from './lib/ui.svelte';
  import type { Dashboard as DashboardData, Entry, ShellInfo, Snapshot } from './lib/types';
  import Dashboard from './components/Dashboard.svelte';
  import DetailPage from './components/DetailPage.svelte';
  import Guide, { type GuideState } from './components/Guide.svelte';
  import PhonePage from './components/PhonePage.svelte';
  import PhoneStage from './components/PhoneStage.svelte';
  import StageWaiting from './components/StageWaiting.svelte';
  import HomePage from './components/HomePage.svelte';
  import { foldSection, unfoldSection } from './lib/expanded.svelte';
  import InlineAsk from './components/InlineAsk.svelte';
  import ModulesPage from './components/ModulesPage.svelte';
  import SharePage from './components/SharePage.svelte';
  import ToolPage from './components/ToolPage.svelte';

  const interaction = new PanelInteraction();
  /** The action being carried out, for its row's spinner: the interaction itself isn't reactive, and an action that
   *  redraws nothing (立即刷新 among them) left the row still, with no sign it had been pressed. */
  let busyNow = $state<string[] | null>(null);
  const syncBusy = () => { busyNow = interaction.active ? [...interaction.active] : null; };
  let version = $state(0);
  // Single displayed() clone shared between snapshot and pending updates (PERF-4).
  const rawSnapshot: Snapshot | null = $derived.by(() => { void version; return interaction.displayed(); });
  // As the panel shows it: in the language chosen, with the 语言 row in 通用.
  const snapshot: Snapshot | null = $derived(rawSnapshot && localize(rawSnapshot));
  let info = $state<ShellInfo>({ platform: 'browser', mode: 'browser', version: '', maxHeight: 900, modules: false });

  // MARK: Where the panel is

  let managerOnly = $state(false);
  let settingsFromHome = $state(false);
  let pagePath = $state<string[]>([]);
  let pageOpen = $state(new Set<string>());
  /** The next change's direction: 1 into a page, -1 back, 0 none (a refresh, a reopen). */
  let dir = $state(0);
  let homeScroll = $state(0), gridScroll = $state(0), pageScroll = $state(0), savedHome = 0;
  let leading = $state(new Set<string>());
  const sourceChecks = new Map<string, number>();

  const pageEntry = $derived.by(() => {
    if (!snapshot || !pagePath.length) return null;
    let list = (managerOnly ? snapshot.moduleOptions : snapshot.entries) ?? [], found: Entry | null = null;
    for (const key of pagePath) {
      const entry = list.find((e) => entryKey(e) === key && e.children.length);
      if (!entry) return null;
      found = entry; list = entry.children;
    }
    return found;
  });
  // A page whose row has gone (a module turned off, a key removed) gives way to its list.
  $effect(() => { if (pagePath.length && snapshot && !pageEntry) { pagePath = []; pageOpen = new Set(); } });
  // The updates looked at, from the mark or the 工具更新 row itself: the pill gives way to a dot.
  $effect(() => { if (pending && pageEntry && (pageEntry.module === 'updates' || pageEntry.label === 'Starmeter')) untrack(() => markUpdatesSeen(pending.key)); });
  /** The share page: the picture previewed before it is copied or saved. */
  let sharing = $state(false);
  /** 在手机上看: its page, over whatever opened it. */
  let phoneOpen = $state(false);
  /** The range last picked, ticked in the menus at once: the core keeps the old one ticked, with its figures, until the
   *  new one has been read, and a pick that seemed not to take was picked again (or away and back, and lost). */
  let pickedRange = $state<string | null>(null);
  const rangeOptions = $derived.by(() => {
    const options = snapshot?.rangeOptions ?? [];
    return pickedRange ? options.map((o) => ({ ...o, checked: o.action?.[1] === pickedRange })) : options;
  });
  // A new range shows once it is read through (用户：切换时间段时有机会看到旧的信息，等刷新完成后再展示): the range itself, no
  // source still on its way (a range's figures come in source by source), and read since the pick, or in the minute
  // before it (the range menu has the ranges read ahead while it is open). Until then the old figures stay, dimmed. A
  // reading that never completes (a source failing) is shown after ten seconds as it is.
  const FRESH = 60_000;
  const LONGEST = 10_000;
  let pickedAt = 0;
  let waitedOut = $state(0);
  /** The engine's clock as its readings show it (the newest read time seen): a range read since the pick is judged by
   *  it, never by this device's clock, which may differ from the computer's (a phone's, by a minute or more). */
  let engineSeen = 0;
  let pickedEngine = 0;
  $effect(() => { const at = snapshot?.dashboard?.fetchedAt; if (at && at > engineSeen) engineSeen = at; });
  const unsynced = (d: DashboardData) => d.providers.some((p) => !p.available && reads(p.status, '待同步'));
  const readThrough = (d: DashboardData) => d.rangeKey === pickedRange && !unsynced(d)
    && (d.fetchedAt == null || !pickedEngine || d.fetchedAt * 1000 >= pickedEngine - FRESH);
  const waiting = $derived(!!pickedRange && !!snapshot?.dashboard && !readThrough(snapshot.dashboard) && waitedOut < pickedAt);
  $effect(() => { if (pickedRange && snapshot?.dashboard && (readThrough(snapshot.dashboard) || waitedOut >= pickedAt)) pickedRange = null; });
  /** The grouping last picked (工具, 模型, 项目): its tab lit from the click on, whatever the snapshots in between say (the
   *  range being read, the grouping picked before it), and the cards below held, dimmed and out of reach, until that
   *  grouping's own come; ten seconds at most, as a range (GROUP-PICK, GROUP-FLASH). */
  let pickedGroup = $state<string | null>(null);
  let groupPickedAt = 0;
  let groupWaitedOut = $state(0);
  const groupShown = (d: DashboardData) => d.grouping ?? 'tool';
  /** The range menu open: the ranges in it are read ahead, so the one picked is most likely read already. */
  function prefetchRanges() {
    if (onPhone) return;
    void backend.action(['prefetch-ranges']).catch(() => {});
  }
  /** On a phone: why the figures on screen are not fresh, until a reading comes through. */
  let phoneProblem = $state<string | null>(null);
  /** On a self-hosted Starmeter Hub: true when no token is saved yet or the Hub returned 401. */
  let hubAuthNeeded = $state(false);
  let hubAuthError = $state<string | null>(null);
  let hubTokenInput = $state('');
  let hubSubmitting = $state(false);
  async function submitHubToken(event?: Event) {
    event?.preventDefault();
    const cleaned = hubTokenInput.trim();
    if (!cleaned || hubSubmitting) return;
    hubSubmitting = true;
    hubAuthError = null;
    try {
      const mod = await import('./lib/hubBackend');
      mod.setHubToken(cleaned);
      await reload();
      if (!hubAuthNeeded) hubTokenInput = '';
    } finally {
      hubSubmitting = false;
    }
  }
  async function hubLogout() {
    const mod = await import('./lib/hubBackend');
    mod.clearHubToken();
    hubAuthError = null;
    await reload();
  }
  // A phone sees 网页版 only. It once could choose the computer's homepage instead (电脑版), kept in the address
  // (…&v=panel), a cookie and the page's storage: that choice is let go of, nobody kept on a page with no way back.
  if (onPhone && !onHub) {
    try {
      const fragment = new URLSearchParams(location.hash.slice(1));
      if (fragment.has('v')) { fragment.delete('v'); history.replaceState(history.state, '', '#' + fragment.toString()); }
      localStorage.removeItem('starmeter-phone-look');
      document.cookie = 'starmeter-phone-look=; max-age=0; path=/; samesite=strict';
    } catch { /* nothing kept */ }
  }
  /** The phone page can't show the panel: its link has no key, or the first reading already failed (the key no longer
   *  the server's, the computer out of reach). Said in the panel's place, not as a line under an empty one. */
  const phoneGate = $derived(keyless || hubAuthNeeded || (onPhone && !snapshot && !!phoneProblem));
  /** A tool's page, opened from its card: its usage and its settings. */
  let toolId = $state<string | null>(null);
  const tool = $derived(toolId ? snapshot?.dashboard?.providers.find((p) => p.id === toolId) ?? null : null);
  /** A newer version waiting (updateHints.svelte.ts), judged on the engine's own words, before any translation. */
  const pending = $derived(rawSnapshot ? pendingUpdates(rawSnapshot.entries) : null);
  const updateMark = $derived(pending && updateHints.on && !onPhone ? { count: pending.count, own: pending.own, fresh: pending.key !== updateHints.seen } : null);
  /** What the mark says on hover: Starmeter's new version, the tools with one, or both. */
  const updateSaid = $derived.by(() => {
    if (!updateMark) return '';
    const tools = updateMark.count - (updateMark.own ? 1 : 0);
    const parts = [updateMark.own ? t('Starmeter 有新版本 {v}', { v: updateMark.own }) : '', tools ? t('{n} 个工具可更新', { n: tools }) : ''];
    return parts.filter(Boolean).join(' · ');
  });
  /** The mark beside Starmeter: always 工具更新, Starmeter's own new version first in it with the tools' (用户选的方案 A:
   *  Starmeter's page no longer stands in for the tools'); its homepage row only when 工具更新 isn't on the homepage. */
  function openUpdates() {
    if (!pending || !snapshot) return;
    markUpdatesSeen(pending.key);
    const target = snapshot.entries.find((e) => e.module === 'updates')
      ?? snapshot.entries.find((e) => e.label === 'Starmeter' && e.children.length);
    if (target) push(target);
  }

  // MARK: The window

  let pinned = $state(false);
  // 会话 sits beside 工具 / 模型 / 项目 when its module is on the homepage, instead of among the other rows, and 实时
  // (what the AI is doing now) last. Pinning turns to 实时 (a pinned panel is for watching work as it happens) and
  // unpinning turns back, unless another was picked meanwhile. Not kept from one opening to the next: the panel opens
  // on the homepage's 工具 (homeOnTools).
  const sessions = $derived(snapshot ? sessionsEntry(snapshot.entries) : null);
  type View = 'cards' | 'sessions' | 'live' | 'history';
  let view = $state<View>('cards');
  let viewBeforePin: View | null = null;
  function chooseView(next: View) {
    view = next;
    viewBeforePin = null;
  }
  /** Opened from the star or the shortcut: the homepage, its cards by tool, whatever was shown when it last closed
   *  (another tab or grouping, a row's or a tool's page, the settings, the share page; the user: 电脑上默认点开主页，直接
   *  看工具，无论上次停留在哪里). Picked again while it is open, a tab or grouping holds until it closes. The grouping is
   *  the computer's own (set-group, kept in its preferences: the cards are read for it), so it is set back to 工具 when it
   *  is another; a phone's 网页版 keeps its own. */
  function homeOnTools(silent = false) {
    const shown = snapshot?.dashboard;
    if (shown && groupShown(shown) !== 'tool' && interaction.latest('set-group') === null) {
      if (silent) pickedGroup = null;
      perform(['set-group', 'tool']);
    }
  }
  /** The size the user gave the pinned panel at its edges: the homepage and the pages take it (the module grid keeps
   *  its own) until unpinned. */
  let free = $state<{ width: number; height: number } | null>(null);
  let wanted = $state({ home: 400, page: 300, grid: 400, share: 600, tool: 500, phone: 420 });
  const grid = $derived(managerOnly && !pageEntry && !sharing && !toolId && !phoneOpen);
  /** On a phone (在手机上看): the page fills the screen's width, between 320 and 480. */
  let screenWidth = $state(typeof window === 'undefined' ? 360 : window.innerWidth);
  const phoneWidth = $derived(Math.min(480, Math.max(320, screenWidth)));
  const panelWidth = $derived(onPhone || keyless ? phoneWidth : grid ? 588 : free?.width ?? 360);
  // Pinned, the homepage keeps the size the panel was given (fitted, or the user's); every other page fits its own
  // content (a share page its picture, a tool's or a row's page its rows), unless the user sizes it at its edges while
  // on it, which holds until they leave it.
  const onPage = $derived(!grid && !!(phoneOpen || sharing || toolId || pageEntry));
  let pageHeight = $state<number | null>(null);
  let shrinkTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => { void viewKey; pageHeight = null; clearTimeout(shrinkTimer); });
  // Pinned, the homepage is never shorter than its top down to the heatmap, whatever size it was given.
  let floorHeight = $state(0);
  const homeFloor = $derived(Math.max(220, Math.round(8 + floorHeight + 8)));
  let lastMinHeight = -1;
  $effect(() => {
    if (!pinned) { lastMinHeight = -1; return; }
    const target = onPage || grid ? 220 : homeFloor;
    if (target === lastMinHeight) return;
    lastMinHeight = target;
    void shell.setMinHeight(target);
  });
  const panelHeight = $derived(free && !grid && !onPage ? Math.max(free.height, homeFloor)
    : free && onPage && pageHeight !== null ? pageHeight
    : Math.min(phoneOpen ? wanted.phone : sharing ? wanted.share : toolId ? wanted.tool : pageEntry ? wanted.page : managerOnly ? wanted.grid : wanted.home, info.maxHeight));
  $effect(() => { panel.width = onPhone ? phoneWidth : free?.width ?? 360; });
  let lastSize = '';
  let resizeFrame = 0;
  /** Updates wanted.page, holding a brief shrink while an interactive action is still running (e.g. moving from step 1
   *  URL to step 2 Key in configure-hub / configure-webdav) so the window does not twitch closed and pop back open. */
  function setPageHeight(h: number) {
    clearTimeout(shrinkTimer);
    if (h < wanted.page && busyNow && !ask.current) {
      shrinkTimer = setTimeout(() => { wanted.page = h; }, 80);
      return;
    }
    wanted.page = h;
  }
  /** The latest size asked of the shell, for an opening to wait on. */
  let sizing: Promise<void> = Promise.resolve();
  $effect(() => {
    const w = panelWidth, h = Math.round(panelHeight), resizable = pinned && !grid;
    const size = `${w}x${h}${resizable ? ' resizable' : ''}`;
    // Always cancel any pending frame first so an A -> B -> A change never fires a stale resize for B.
    cancelAnimationFrame(resizeFrame);
    if (size === lastSize) return;
    // Coalesce rapid same-transition size changes (e.g. viewKey width change + Scroller's real height 1 frame later)
    // into a single shell.resize call so entering settings/detail pages never triggers two back-to-back animations (PERF-11).
    resizeFrame = requestAnimationFrame(() => {
      if (size === lastSize) return;
      lastSize = size;
      sizing = shell.resize(w, h, !panel.reduceMotion, resizable).catch(() => {});
    });
  });

  // MARK: Theme and background

  // 实色 (the default), 磨砂 or 玻璃; the shell says whether a material shows (not on Linux, not with Reduce
  // Transparency), and otherwise the page paints the solid colour.
  let glass = $state(false);
  let lastLook = '';
  $effect(() => {
    // A phone keeps the computer's theme for its next load: until the computer answers, that one, not the phone's own.
    if (onPhone && snapshot?.theme) keepTheme(snapshot.theme);
    const theme = snapshot?.theme ?? (onPhone ? keptTheme() : 'system'), material = snapshot?.appearance ?? 'solid';
    panel.theme = theme;
    if (theme === 'system') delete document.documentElement.dataset.theme; else document.documentElement.dataset.theme = theme;
    // Deduplicate setLook IPC so every 2s snapshot tick does not call AppKit set_material on the main thread (PERF-4).
    const key = `${theme}:${material}`;
    if (key === lastLook) return;
    lastLook = key;
    void shell.setLook(theme, material).then((shown) => (glass = shown));
  });
  /** The material under the window where it shows (for 手绘's papers, sketch.css); a phone's page has none under it. */
  const windowMaterial = $derived(glass && !onPhone ? (snapshot?.appearance ?? 'solid') : 'solid');

  // MARK: The figures on screen: they roll from the last reading to the next, and a new range draws its trend in

  let shown = $state<DashboardData | null>(null);
  let pickedDevice = $state<string | null>(null);
  $effect(() => {
    void version;
    if (!pickedDevice) return;
    if ((snapshot?.dashboard?.deviceScope ?? 'all') === pickedDevice && interaction.latest('set-device-scope') === null) {
      pickedDevice = null;
    }
  });
  const regroupWaited = $derived(!!pickedGroup && groupWaitedOut < groupPickedAt);
  /** The reading come in isn't the grouping picked (one picked before it, on its way): the cards on screen stay as
   *  they are, so a grouping between is never drawn (GROUP-FLASH). */
  const groupHeld = $derived(regroupWaited && !!snapshot?.dashboard && groupShown(snapshot.dashboard) !== pickedGroup);
  /** The cards on screen aren't the grouping picked, held as they are (the grouping picked not come in yet, or come in
   *  while a range picked is still read): dimmed and out of reach. */
  const regrouping = $derived(regroupWaited && !!shown && groupShown(shown) !== pickedGroup);
  $effect(() => {
    void version;
    if (!pickedGroup) return;
    // Let go once the grouping picked is the one on screen and the one read, with no other on its way: come in while a
    // range picked is still read, the cards on screen are the old range's, still the grouping before it (GROUP-PICK);
    // its action done while the reading in hand is still the one before (工具, 模型, 工具), the cards of that reading
    // would be drawn the moment it is let go, until the next reading came (R7-1).
    const drawn = !!shown && groupShown(shown) === pickedGroup && !!snapshot?.dashboard
      && groupShown(snapshot.dashboard) === pickedGroup && interaction.latest('set-group') === null;
    if (drawn || groupWaitedOut >= groupPickedAt) pickedGroup = null;
  });
  let reveal = $state(1);
  let glows = $state<Record<string, number>>({});
  let summaryGlow = $state(0);
  let motion = 0, revealing = 0;

  // 网页版's view: declared after the figures on screen (`shown`), which it reads.
  /** 网页版's figures to show: with none from the computer yet (SwiftBar's plugin not written, no tool on the homepage)
   *  网页版 waits in its own sky, saying what for (StageWaiting.svelte). */
  const stageReady = $derived.by(() => onPhone && !!(waiting || groupHeld ? shown : snapshot?.dashboard));
  const viewKey = $derived(phoneOpen ? 'phone' : sharing ? 'share' : toolId ? 'tool:' + toolId : pageEntry ? (managerOnly ? 'grid:' : 'home:') + pagePath.join('/') : managerOnly ? 'grid' : stageReady ? 'stage' : onPhone && snapshot ? 'waiting' : 'home');
  /** 网页版 on screen (or waiting for its figures): the whole screen is its, both ways up; the other pages keep the
   *  panel's width in the middle. */
  const stageShown = $derived(viewKey === 'stage' || viewKey === 'waiting');
  /** On a phone, the computer not yet answered: the window lets the last load's sky show through. */
  // A link that can't open the panel (its key gone) is said in the panel's place, not 网页版 waiting.
  const awaitingStage = $derived(onPhone && !snapshot && !phoneGate);
  // On a phone, the browser's bars take the page's colour (网页版 paints its own sky's edges): a page of the panel's
  // (the share page, a row's page), its background in the theme and look the computer chose.
  $effect(() => {
    // Waiting for the computer's first answer, the colours of the last load stay (first-frame.js painted them, and they
    // are kept): neither painted over nor kept as the panel's (STAGE-9).
    if (!onPhone || stageShown || awaitingStage || !windowBox) return;
    void panel.dark; void style.current; void snapshot?.theme;
    const box = windowBox;
    const frame = requestAnimationFrame(() => {
      const cs = getComputedStyle(box);
      // Dark standard solid pages use a linear-gradient shorthand whose backgroundColor is rgba(0, 0, 0, 0): paint the
      // night sky's actual edges instead of transparent (R10-7).
      if (cs.backgroundImage !== 'none' && cs.backgroundColor === 'rgba(0, 0, 0, 0)') {
        const root = getComputedStyle(document.documentElement);
        const top = root.getPropertyValue('--night-top').trim() || '#1F3A7A';
        const mid = root.getPropertyValue('--night-mid').trim() || '#0E1D4C';
        const low = root.getPropertyValue('--night-low').trim() || '#050A24';
        paintEdges(top, low, mid);
      } else {
        paintEdges(cs.backgroundColor, cs.backgroundColor);
      }
    });
    return () => cancelAnimationFrame(frame);
  });

  function mix(a: DashboardData, b: DashboardData, t: number): DashboardData {
    const lerp = (x: number, y: number) => x + (y - x) * t;
    const blendList = (list: DashboardData['providers'], old: DashboardData['providers']) => list.map((p) => {
      const o = old.find((q) => q.id === p.id);
      if (!o) return p;
      const series = (x: number[], y: number[]) => (x.length === y.length ? y.map((v, i) => lerp(x[i], v)) : y);
      return { ...p, tokens: lerp(o.tokens, p.tokens), output: lerp(o.output, p.output), requests: Math.round(lerp(o.requests, p.requests)),
        cost: o.cost !== null && p.cost !== null ? lerp(o.cost, p.cost) : p.cost, credits: o.credits !== null && p.credits !== null ? lerp(o.credits, p.credits) : p.credits,
        history: series(o.history, p.history),
        counted: o.counted && p.counted ? { ...p.counted, tokens: lerp(o.counted.tokens, p.counted.tokens), requests: Math.round(lerp(o.counted.requests, p.counted.requests)),
          history: series(o.counted.history, p.counted.history), cost: o.counted.cost !== null && p.counted.cost !== null ? lerp(o.counted.cost, p.counted.cost) : p.counted.cost } : p.counted,
        models: p.models.map((m) => { const n = o.models.find((x) => x.name === m.name); return n ? { ...m, tokens: lerp(n.tokens, m.tokens), share: lerp(n.share, m.share) } : m; }) };
    });
    return { ...b, providers: blendList(b.providers, a.providers), cards: b.cards ? blendList(b.cards, a.cards ?? []) : b.cards };
  }
  const readings = (d: DashboardData) => [...d.providers, ...(d.cards ?? [])].flatMap((p) => [p.tokens, p.cost ?? 0, p.requests, p.output, ...p.history]).join(',');
  const summaryTotal = (d: DashboardData) => d.providers.reduce((s, p) => s + (p.summaryIncluded === false ? 0 : (p.counted?.tokens ?? p.tokens)), 0);

  function present(next: DashboardData | null | undefined) {
    if (!next) { shown = null; return; }
    const old = shown;
    cancelAnimationFrame(motion);
    // The new range's trend draws in on a frame of its own: a reading arriving meanwhile (which restarts the roll) must
    // not stop it, or the curve stays clipped away with only its axes showing.
    if (old && old.rangeKey !== next.rangeKey && !panel.reduceMotion) {
      cancelAnimationFrame(revealing);
      const start = performance.now();
      const step = (now: number) => { const t = Math.min(1, (now - start) / 600); reveal = 1 - Math.pow(1 - t, 3); if (t < 1) revealing = requestAnimationFrame(step); };
      reveal = 0;
      revealing = requestAnimationFrame(step);
    }
    // 网页版 rolls its own figures (StageNumber) and lights its own cards: the panel's blend frame by frame is not drawn.
    if (!old || old.rangeKey !== next.rangeKey || old.grouping !== next.grouping || (old.deviceScope ?? 'all') !== (next.deviceScope ?? 'all') || panel.reduceMotion || onPhone) { shown = next; glows = {}; summaryGlow = 0; return; }
    const grew: Record<string, number> = {};
    for (const p of next.cards ?? next.providers) {
      const before = (old.cards ?? old.providers).find((q) => q.id === p.id);
      if (before && (p.tokens > before.tokens || (p.cost ?? 0) > (before.cost ?? 0) + 0.0001 || (p.credits ?? 0) > (before.credits ?? 0))) grew[p.id] = 1;
    }
    const summaryGrew = summaryTotal(next) > summaryTotal(old);
    const rolling = readings(old) !== readings(next);
    if (!rolling && !Object.keys(grew).length && !summaryGrew) { shown = next; return; }
    const grewIds = Object.keys(grew);
    const hasGlow = grewIds.length > 0 || summaryGrew;
    if (!rolling && !hasGlow) { shown = next; return; }
    const start = performance.now(), duration = hasGlow ? 1600 : 700;
    let lastFrame = 0;
    const step = (now: number) => {
      const elapsed = now - start;
      if (elapsed < duration && lastFrame && now - lastFrame < 30) { motion = requestAnimationFrame(step); return; }
      lastFrame = now;
      const t = Math.min(1, elapsed / 700), fade = Math.max(0, 1 - elapsed / 1600) ** 2;
      shown = rolling && t < 1 ? mix(old, next, 1 - Math.pow(1 - t, 3)) : next;
      if (hasGlow) {
        glows = Object.fromEntries(grewIds.map((id) => [id, fade]));
        summaryGlow = summaryGrew ? fade : 0;
      }
      if (elapsed < duration) motion = requestAnimationFrame(step); else { shown = next; glows = {}; summaryGlow = 0; }
    };
    motion = requestAnimationFrame(step);
  }
  $effect(() => {
    const next = snapshot?.dashboard;
    currency.unit = next?.currency ?? null;
    // Waiting for a picked range, the figures on screen stay as they are; the new reading comes in whole. So, for a
    // grouping picked, until the reading is that grouping's.
    if ((waiting || groupHeld) && shown) return;
    untrack(() => present(next ?? null));
  });

  // MARK: Pinned

  let feed = $state<LiveFeed | null>(null);
  /** Unpinned at this moment: the live chart zooms back out to the trend, then lets go of the feed. */
  let leaving = $state<number | null>(null);
  let liveStamp = $state<string | null>(null);
  let liveTimer: ReturnType<typeof setInterval> | undefined;
  const pinInterval = $derived(Math.max(1, snapshot?.pinInterval ?? 2));

  function setPinned(value: boolean, animate = true) {
    if (value === pinned) {
      if (!value && !animate) { feed = null; leaving = null; }
      return;
    }
    pinned = value;
    panel.pinned = value;
    // Unpinned, the panel goes back under the star at its pages' own size, and to the cards it showed. Pinned from the
    // homepage, it turns to 实时 and fits the dashboard: down to just above the subscriptions, whatever is chosen.
    fitting = false;
    if (!value) {
      free = null;
      if (viewBeforePin !== null) view = viewBeforePin;
      viewBeforePin = null;
    } else if (!free && !managerOnly && !pageEntry && !sharing && !toolId) {
      if (view !== 'live') { viewBeforePin = view; view = 'live'; }
      homeScroll = 0;
      fitting = true;
    }
    void shell.setPinned(value);
    clearInterval(liveTimer);
    if (value) {
      // Pinned again while the chart still zooms out: it zooms back in on the line it has (STAGE-16: a new feed was
      // dropped for the old one, which then let go, and the panel stayed pinned with the trend).
      const back = leaving !== null && feed !== null;
      leaving = null;
      if (!back) {
        const next = new LiveFeed();
        void pinFeed(next);
      }
      schedule();
    } else {
      liveStamp = null;
      // Zooms back out on screen; a closed panel just lets go.
      if (animate && feed && !panel.reduceMotion) leaving = Date.now();
      else { feed = null; leaving = null; }
    }
  }
  /** Pinned: the live line begins with the last minutes the app kept (recent_readings), as 网页版's does, then this
   *  reading, so the line, its speed and each tool's line are whole at once rather than starting from nothing. Asked
   *  for at most 0.4 s (the trend stays on screen meanwhile); a gap in them, or since the last of them, is a gap. The
   *  minutes kept are today's: a range that doesn't run to now (昨天) has none of them, its line begins flat (STAGE-17:
   *  today's rises were drawn on yesterday's line for its first minute). */
  async function pinFeed(live: LiveFeed) {
    let last = 0;
    if (snapshot?.dashboard?.rangeKey !== 'yesterday') try {
      const recent = await Promise.race([backend.recent(), new Promise<null>((resolve) => setTimeout(() => resolve(null), 400))]);
      if (recent?.history.length && snapshot?.dashboard) last = live.replay(snapshot.dashboard, recent.history, recent.at * 1000 - Date.now(), GAP);
    } catch { /* from this reading on, as before */ }
    if (!pinned || feed) return;
    const now = Date.now();
    if (snapshot?.dashboard) live.add(snapshot.dashboard, now, last > 0 && now - last > GAP);
    feed = live;
  }
  /** Pinned from the homepage, the panel follows the dashboard's height (the tab chosen, a session or card opened, the
   *  rest shown) down to just above the subscriptions, within the screen, until the user sizes it at its edges. */
  let fitting = $state(false);
  let dashboardHeight = $state(0);
  $effect(() => {
    if (!pinned || !fitting || grid || pageEntry || sharing || toolId || dashboardHeight <= 0) return;
    const height = Math.min(info.maxHeight, Math.max(homeFloor, Math.round(8 + dashboardHeight + 10)));
    const now = untrack(() => free);
    if (now?.height !== height) free = { width: now?.width ?? 360, height };
  });
  /** The grabber and the corner show while the pointer moves over a pinned panel and fade once it rests (the corner
   *  still resizes when faded); they stay while the corner is held. */
  let chromeShown = $state(true);
  let chromeTimer: ReturnType<typeof setTimeout> | undefined;
  /** Shows the grabber and the corner; they fade after `rest` ms, or (null) stay until told otherwise. */
  function showChrome(rest: number | null = 2500) {
    chromeShown = true;
    clearTimeout(chromeTimer);
    if (rest !== null) chromeTimer = setTimeout(() => { if (!cornerFrom) chromeShown = false; }, rest);
  }
  $effect(() => { if (pinned) untrack(() => showChrome(3500)); });

  /** A question waits a frame for its row to show it before the panel's own sheet does. */
  let sheetReady = $state(false);
  $effect(() => {
    void ask.current;
    sheetReady = false;
    const frame = requestAnimationFrame(() => (sheetReady = true));
    return () => cancelAnimationFrame(frame);
  });

  // The corner handle: the size follows the pointer, the top left stays (the window's own edges resize it too).
  let cornerFrom: { x: number; y: number; width: number; height: number } | null = null;
  let cornerFrame = 0;
  function cornerDown(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    panel.arranged = true;
    if (!onPage) fitting = false;
    panel.hint = null;
    cornerFrom = { x: event.clientX, y: event.clientY, width: panelWidth, height: Math.round(panelHeight) };
  }
  function cornerMove(event: PointerEvent) {
    if (!cornerFrom) return;
    const width = Math.round(Math.min(480, Math.max(360, cornerFrom.width + event.clientX - cornerFrom.x)));
    const height = Math.round(Math.max(onPage ? 220 : homeFloor, cornerFrom.height + event.clientY - cornerFrom.y));
    cancelAnimationFrame(cornerFrame);
    cornerFrame = requestAnimationFrame(() => void shell.sizeTo(width, height));
  }
  function cornerUp() { cornerFrom = null; showChrome(); }

  function schedule() {
    clearInterval(liveTimer);
    liveTimer = setInterval(() => {
      if (!pinned || panel.menuOpen) return;
      perform(['refresh-live']);
    }, pinInterval * 1000);
  }
  $effect(() => {
    const ms = pinInterval * 1000;
    if (feed) feed.intervalMs = ms;
    if (pinned) schedule();
  });

  // MARK: Data

  let deferred = false;

  /** A button held down keeps its look: a data refresh waits until the press ends. */
  let pressing = false;
  /** A reading that answered during a press or with a menu open, taken once they end (with the picks it was asked at). */
  let held: { answer: Snapshot; mine: number } | null = null;

  /** Counts the range and grouping picks: a reading asked before the last pick (a phone's slow reading of the range it
   *  had before) is left unused when it answers, so it never takes the page back. Readings between picks all count,
   *  however they overlap. */
  let picks = 0;
  async function reload() {
    // A redraw while a native menu is open would close it; it waits until the menu does, or the press ends.
    if (panel.menuOpen || pressing) { deferred = true; return; }
    const mine = picks;
    let answer: Snapshot;
    try {
      answer = await backend.snapshot();
    } catch (error) {
      if (mine !== picks) return;
      if (onHub && error instanceof Error && error.name === 'HubAuthError') {
        hubAuthNeeded = true;
        hubAuthError = (error as { rejected?: boolean }).rejected ? error.message : null;
        phoneProblem = null;
        return;
      }
      // On a phone a computer out of reach is said on the page, not only in the console.
      if (onPhone) { phoneProblem = error instanceof Error ? error.message : String(error); return; }
      console.error('snapshot failed', error);
      return;
    }
    if (mine !== picks) return;
    // Asked before a press, answered during it: the new figures could move the row under the pointer (a card above it
    // filling in its models), and the release would land elsewhere, the click lost. They wait for the press to end.
    if (pressing || panel.menuOpen) { held = { answer, mine }; return; }
    take(answer);
  }
  function take(answer: Snapshot) {
    interaction.source = answer;
    phoneProblem = null;
    hubAuthNeeded = false;
    hubAuthError = null;
    // A phone follows the computer's look (标准, 手绘) as it follows its theme and background.
    if (onPhone) followStyle(answer.style);
    if (pinned && interaction.source.dashboard) {
      feed?.add(interaction.source.dashboard);
      const now = new Date();
      liveStamp = t('实时') + ' ' + [now.getHours(), now.getMinutes(), now.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':');
    }
    version++;
  }
  // A native menu (the range, the share style) swallows the button coming up, so its closing ends the press too;
  // otherwise the new range would wait for the next click to show.
  $effect(() => {
    if (panel.menuOpen) return;
    pressing = false;
    released();
  });
  /** The press or the menu over: the reading that waited is taken, or the one put off asked for, after the click the
   *  release makes, so the click goes to what was pressed. */
  function released() {
    setTimeout(() => {
      if (pressing || panel.menuOpen) return;
      const waiting = held;
      held = null;
      if (waiting && waiting.mine === picks) take(waiting.answer);
      if (deferred) { deferred = false; void reload(); }
    }, 0);
  }

  // 新手指引: once, the first time the panel opens on its homepage (the web view keeps that it was seen); again from
  // 通用 → 新手指引. In a browser (the fixtures, the screenshots) only when the address asks: ?guide shows it
  // every time, ?firstrun as the app does.
  const address = typeof location === 'undefined' ? new URLSearchParams() : new URLSearchParams(location.search);
  const firstRuns = inTauri || address.has('firstrun');
  let guiding = $state(false);
  let guideWanted = $state(!inTauri && address.has('guide'));
  /** What the tour has to show: no tool on the homepage yet, tools still being read, or usage. */
  const guideState = $derived.by((): GuideState => {
    const providers = snapshot?.dashboard?.providers ?? [];
    if (!providers.length) return 'empty';
    return providers.every((p) => !p.available) ? 'loading' : 'ready';
  });
  /** The modules of the plan and API rows (the 订阅用量 and API groups of 主页模块), by their Chinese names. */
  const planKeys = $derived.by(() => {
    const keys = new Set<string>();
    let inside = false;
    for (const e of snapshot?.moduleOptions ?? []) {
      if (e.section) { const name = source(e).label; inside = name === '订阅用量' || name === 'API'; continue; }
      if (inside && e.action?.[0] === 'set-module' && e.action[1]) keys.add(e.action[1]);
    }
    return keys;
  });
  let windowBox: HTMLDivElement | undefined = $state();
  // Ready once the homepage is there; a yes or no, so the readings that keep arriving on a first run (each a new
  // snapshot) don't put the tour off again and again.
  const guideReady = $derived(guideWanted && !guiding && !!snapshot?.dashboard && !managerOnly && !onPage);
  $effect(() => {
    if (!guideReady) return;
    // A moment for the homepage to draw (and the page change to finish) before its parts are lit.
    // Shown is seen: a panel closed halfway, or the other panel (the app's or SwiftBar's), doesn't bring it back.
    const timer = setTimeout(() => { guideWanted = false; guiding = true; void shell.markGuideShown(); }, panel.reduceMotion ? 0 : 420);
    return () => clearTimeout(timer);
  });
  function endGuide() {
    guiding = false;
    void shell.markGuideShown();
  }

  function perform(action: string[]) {
    if (action[0] === 'set-range' || action[0] === 'set-group' || action[0] === 'set-device-scope') picks++;
    // Clicking another user action while an inline prompt is open cancels the pending prompt cleanly instead of
    // leaving the new action silently queued behind it (e.g. clicking 选择同步文件夹… right after 连接自建 Hub…).
    if (ask.current && !automatic(action) && action[0] !== 'refresh-live') {
      answerQuestion(ask.current.question.kind === 'confirm' ? false : null);
    }
    // 新手指引 from 通用: back to the homepage, then the tour.
    if (action[0] === 'show-guide') { startOver(false); dir = -1; guideWanted = true; return; }
    // 选择工具… opens the module grid in place.
    if (action[0] === 'panel-modules') { openSettings(); return; }
    // The language is the panel's own choice: no engine action, the page redraws in it at once.
    if (action[0] === 'set-language') { chooseLanguage(action[1]); return; }
    // So is the look (外观 → 风格: 标准 or 手绘).
    if (action[0] === 'set-style') { chooseStyle(action[1]); return; }
    // And whether the homepage tells of updates (提醒 → 主页提示工具更新); the notifications are the engine's, as before.
    if (action[0] === 'set-update-hints') { chooseUpdateHints(action[1] === 'true'); version++; return; }
    // So is the global shortcut: registered by the shell, kept only when the system let us have it.
    if (action[0] === 'set-shortcut') {
      void chooseShortcut(action[1]).then((ok) => {
        if (!ok) showQuestion({ kind: 'notice', id: 0, title: t('快捷键已被占用'), detail: t('这个组合键已被系统或其他程序占用，换一个试试。') }, null);
        // Redrawn either way: a refused choice slides back to the one kept.
        version++;
      });
      return;
    }
    if (action[0] === 'set-collapse') {
      const fn = action[1] === 'true' ? foldSection : unfoldSection;
      for (const section of ['home-plans', 'home-apis', 'home-services']) fn(section);
    }
    if (action[0] === 'set-range') {
      pickedRange = action[1] === snapshot?.dashboard?.rangeKey && !waiting ? null : action[1];
      pickedAt = Date.now();
      pickedEngine = engineSeen * 1000;
      const at = pickedAt;
      setTimeout(() => { waitedOut = Math.max(waitedOut, at); }, LONGEST);
    }
    if (action[0] === 'set-group') {
      pickedGroup = action[1];
      groupPickedAt = Date.now();
      const at = groupPickedAt;
      setTimeout(() => { groupWaitedOut = Math.max(groupWaitedOut, at); }, LONGEST);
    }
    if (action[0] === 'set-device-scope') {
      pickedDevice = action[1];
    }
    const submitted = interaction.submit(action);
    syncBusy();
    switch (submitted) {
      case 'start': void dispatch(action); break;
      case 'queued': version++; break;
    }
  }

  async function dispatch(action: string[]) {
    const keep = keepsPanelOpen(action, info.mode === 'swiftbar');
    // A dialog or another app takes over: the panel steps aside first.
    if (!keep) await shell.close(false);
    else if (!passive(action)) version++;
    let failed = false;
    try {
      const receipt = await backend.action(action);
      failed = receipt.status === 'failed';
      interaction.finish(receipt.preferences);
      // The saved preferences show at once (恢复默认顺序's order among them), not when the next snapshot comes (ORDER-3).
      if (receipt.preferences) version++;
      if (failed && !automatic(action)) console.warn('action failed', action, receipt.message);
    } catch (error) {
      interaction.finish();
      console.error('action failed', action, error);
    }
    await reload();
    const next = interaction.next();
    syncBusy();
    if (next) void dispatch(next);
  }

  // MARK: Pages

  /** A question answered under its row goes with its page: leaving the page (back, Esc, a swipe, another page) is the
   *  same as 取消. One the homepage or the grid asked, at the panel's foot, stays. */
  function leavePage() {
    if (ask.current && ask.placed > 0) answerQuestion(null);
    // A field on the page left lets go of the focus: Return while the page slides out does nothing there, and the panel
    // goes back to its own level (R12-7).
    const field = document.activeElement;
    if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) field.blur();
  }

  function push(entry: Entry) {
    leavePage();
    const check = entry.onOpenAction;
    if (check?.length === 2 && Date.now() - (sourceChecks.get(check[1]) ?? 0) >= 5000) {
      sourceChecks.set(check[1], Date.now());
      // Let the slide-in transition finish before triggering a background refresh + reload (PERF-11).
      setTimeout(() => perform(check), panel.reduceMotion ? 0 : 320);
    }
    if (!managerOnly) savedHome = homeScroll;
    panel.hint = null;
    dir = 1;
    pagePath = [entryKey(entry)];
    pageOpen = opening(entry);
    pageScroll = 0;
  }

  function back() {
    leavePage();
    panel.hint = null;
    if (sharing || toolId || phoneOpen) {
      dir = -1;
      sharing = false;
      toolId = null;
      phoneOpen = false;
      homeScroll = savedHome;
      return;
    }
    if (!pagePath.length) {
      if (settingsFromHome && managerOnly) finishModules();
      else void shell.close(true);
      return;
    }
    dir = -1;
    pagePath = [];
    pageOpen = new Set();
    if (!managerOnly) homeScroll = savedHome;
  }

  function openSettings() {
    panel.hint = null;
    savedHome = homeScroll;
    leading = new Set((snapshot?.moduleOptions ?? []).filter((e) => isModule(e) && e.checked).map(entryKey));
    dir = 1;
    managerOnly = true;
    settingsFromHome = true;
    pagePath = [];
    gridScroll = 0;
  }

  function finishModules() {
    if (!settingsFromHome) { void shell.close(true); return; }
    panel.hint = null;
    dir = -1;
    settingsFromHome = false;
    managerOnly = false;
    pagePath = [];
    homeScroll = savedHome;
  }

  /** What a row without a page does: open the app or the link, or run its action. */
  function open(entry: Entry) {
    if (entry.href) { void shell.openLink(entry.href); return; }
    if (entry.action) perform(entry.action);
  }

  function activate(entry: Entry) {
    if (entry.children.length) { push(entry); return; }
    open(entry);
  }

  function choose(entry: Entry) {
    if (entry.action) perform(entry.action);
  }

  /** A tool's card: the panel slides to its page. */
  function openTool(id: string) {
    panel.hint = null;
    savedHome = homeScroll;
    dir = 1;
    toolScroll = 0;
    toolId = id;
  }
  let toolScroll = $state(0);
  // A tool that has left the homepage (its module turned off) gives way to it.
  $effect(() => { if (toolId && snapshot?.dashboard && !tool) toolId = null; });

  /** The share button: the panel slides to the share page, as to a row's page. */
  function openShare() {
    if (!snapshot?.dashboard) return;
    panel.hint = null;
    savedHome = homeScroll;
    dir = 1;
    sharing = true;
  }

  /** 在手机上看, from its button beside 分享用量图: its page slides in over the homepage. */
  function openPhone() {
    panel.hint = null;
    savedHome = homeScroll;
    dir = 1;
    phoneOpen = true;
  }

  // MARK: Opening and closing

  /** The page the panel opens on, without sliding: the homepage, or the module grid. */
  function startOver(modules: boolean) {
    panel.hint = null;
    phoneOpen = false;
    sharing = false;
    toolId = null;
    managerOnly = modules;
    settingsFromHome = false;
    pagePath = [];
    pageOpen = new Set();
    dir = 0;
    homeScroll = 0;
    gridScroll = 0;
    if (modules) leading = new Set((snapshot?.moduleOptions ?? []).filter((e) => isModule(e) && e.checked).map(entryKey));
  }

  function opened(modules: boolean, maxHeight?: number) {
    panel.shown = true;
    if (maxHeight) info = { ...info, maxHeight };
    startOver(modules);
    // A press the closing cut short never came up: no press is on as the panel opens, and its reading is fresh.
    pressing = false;
    held = null;
    // On the homepage's 工具 (a star's click on an open panel closes it, unpinning it: this is never a pinned one);
    // a phone keeps its own grouping (R10-6). Submit refresh-view before homeOnTools() so an automatic refresh-view is
    // not dropped behind set-group (R10-6).
    const home = !modules && !pinned && !onPhone;
    if (!onPhone) {
      // Whether 在手机上看 is on, for the dot on its button.
      void phoneStatus();
      if (!modules) perform(['refresh-view']);
    }
    if (home) { view = 'cards'; viewBeforePin = null; homeOnTools(); }
    void reload().then(() => { if (home && panel.shown && !pinned) homeOnTools(); });
    // A shortcut another app held: tried again each time the panel opens, so quitting that app is enough.
    if (shortcut.taken) void restoreShortcut();
    if (!modules && firstRuns) void shell.guideShown().then((shown) => {
      if (shown) return;
      // Seen before this panel kept it in the shared folder (its own storage said so): noted there, not shown again.
      let before = false;
      try { before = localStorage.getItem('starmeter.guide') === '1'; } catch { /* not known */ }
      if (before) void shell.markGuideShown();
      else guideWanted = true;
    });
    void revealWhenDrawn();
  }

  // The shell knows when a menu is open or the window is away from the default homepage 工具 view: on macOS, hiding
  // the panel freezes the last painted surface, so marking it stale lets the next open reveal only after the clean
  // 工具 homepage has painted (eliminating any visible jump from 模型/项目/会话/实时 back to 工具).
  const awayFromHomeTools = $derived(
    panel.menuOpen || phoneOpen || sharing || !!toolId || !!pageEntry || managerOnly || pinned || view !== 'cards'
    || (!!shown && groupShown(shown) !== 'tool'),
  );
  let lastStale: boolean | null = null;
  $effect(() => {
    const dirty = awayFromHomeTools;
    if (dirty === lastStale) return;
    lastStale = dirty;
    void shell.menuOpen(dirty);
  });

  const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  /** Opening on another page than the closed panel drew (the module grid, or back to 工具 from another tab), the shell
   *  keeps the window clear until the window has the page's size and the page has drawn into it. */
  async function revealWhenDrawn() {
    if (!inTauri) return;
    await tick();
    await nextFrame();
    for (let i = 0; i < 30; i++) {
      await sizing;
      const sized = Math.abs(window.innerWidth - panelWidth) <= 1 && Math.abs(window.innerHeight - Math.round(panelHeight)) <= 1;
      const onHomeTools = managerOnly || pinned || onPhone || !shown || groupShown(shown) === 'tool';
      if (sized && (onHomeTools || i >= 14)) break;
      await nextFrame();
    }
    // Two frames: the first runs before the frame with the page is painted, the second after it, so the window is shown
    // with the page drawn rather than the surface it froze on as it hid (MENU-4).
    await nextFrame();
    await nextFrame();
    void shell.shown();
  }

  /** Closed: back to the homepage's 工具 immediately while hidden, so the next opening lands straight on 工具 without
   *  flashing the previous tab/grouping or visibly jumping back. */
  function closed() {
    panel.shown = false;
    phoneOpen = false;
    // A tour left halfway was still seen: it starts again only from 通用 → 新手指引.
    guiding = false;
    guideWanted = false;
    setPinned(false, false);
    if (ask.current) answerQuestion(ask.current.question.kind === 'confirm' ? false : null);
    free = null;
    startOver(false);
    if (!onPhone) {
      view = 'cards';
      viewBeforePin = null;
      homeOnTools(true);
    }
    (document.activeElement as HTMLElement | null)?.blur?.();
  }

  function keydown(event: KeyboardEvent) {
    // Esc that drops an input method's letters (the domain typed with 拼音 on) stays on the page.
    if (event.key === 'Escape' && !composing(event)) { event.preventDefault(); back(); }
  }

  // Right-click does nothing inside the panel (no web page menu): the gear opens the settings, and a hidden way in
  // with no way back out only surprised.
  function contextmenu(event: MouseEvent) {
    event.preventDefault();
  }

  onMount(() => {
    // The browser preview's desktop behind the panel; a phone's page is the screen itself.
    if (!inTauri && !onPhone && !keyless) document.body.classList.add('preview');
    const down = () => { pressing = true; document.documentElement.classList.remove('keyboard'); };
    // Focus rings belong to moving through the panel with Tab.
    const tabbing = (event: KeyboardEvent) => { if (event.key === 'Tab') document.documentElement.classList.add('keyboard'); };
    window.addEventListener('keydown', tabbing, true);
    const up = () => { pressing = false; released(); };
    window.addEventListener('pointerdown', down, true);
    window.addEventListener('pointerup', up, true);
    window.addEventListener('pointercancel', up, true);
    const stopTyping = watchTyping();
    // A phone link without its key reads nothing: there is no computer behind it to ask (PHONE-13).
    const stops = [...(keyless ? [] : [backend.onSnapshot(() => void reload())]), shell.onOpened(opened), shell.onClosed(closed),
      shell.onResized((width, height) => {
        if (!pinned) return;
        // On a page the height is that page's; the width is the panel's everywhere.
        if (onPage) { pageHeight = height; free = { width, height: free?.height ?? height }; }
        else { fitting = false; free = { width, height }; }
      }),
      shell.onAsk((question) => showQuestion(question, interaction.active ?? null)),
      // Pinned and not in front, the page hears no pointer: the shell tells when it comes over the panel or leaves.
      // The shell says only in and out (not every move): in, they stay until the pointer leaves.
      shell.onHover((inside) => { if (!pinned) return; if (inside) showChrome(null); else if (!cornerFrom) showChrome(700); })];
    // The shell starts with no global shortcut; the one chosen is handed over again, and the language for its menu.
    void restoreShortcut();
    restoreLanguage();
    if (inTauri) restoreStyle();
    void shell.info().then((value) => {
      info = value;
      // A phone link without its key reads nothing (PHONE-13).
      if (keyless) return;
      // Started hidden (the app's start, at login): the figures are read, the panel is not taken as opened; the app
      // says when it is (STAGE-11).
      if (value.visible === false) void reload();
      else opened(value.modules);
    });
    return () => {
      stops.forEach((stop) => stop());
      stopTyping();
      clearInterval(liveTimer);
      window.removeEventListener('pointerdown', down, true);
      window.removeEventListener('pointerup', up, true);
      window.removeEventListener('pointercancel', up, true);
      window.removeEventListener('keydown', tabbing, true);
    };
  });

  const hint = $derived(panel.hint ? (() => {
    const text = panel.hint!.text, width = measure(text, font(11)) + 24;
    return { text, left: Math.min(Math.max(8, panel.hint!.x + panel.hint!.width / 2 - width / 2), panelWidth - width - 8), top: panel.hint!.y + panel.hint!.height + 4 };
  })() : null);
</script>

<svelte:window onkeydown={keydown} onresize={() => { if (onPhone || keyless) screenWidth = window.innerWidth; }} />

<div class="window" bind:this={windowBox} data-material={windowMaterial} class:solid={!glass} class:browser={!inTauri && !onPhone && !keyless} class:phone={onPhone || keyless} class:staged={stageShown || awaitingStage} oncontextmenu={contextmenu} role="application" aria-label={t('AI 用量面板')}
  onpointermove={() => { if (pinned) showChrome(); }} onpointerleave={() => { if (pinned && !cornerFrom) showChrome(700); }}
  style:width={inTauri ? '100vw' : onPhone || keyless ? null : `${panelWidth}px`} style:height={inTauri ? '100vh' : onPhone || keyless ? null : `${panelHeight}px`}>
  {#if hubAuthNeeded}
    <!-- Optional password gate when the Hub operator explicitly set STARMETER_HUB_VIEW_TOKEN. -->
    <div class="phone-gate hub-gate" role="dialog" aria-label="Starmeter Hub">
      <div class="hub-gate-dots" aria-hidden="true"></div>
      <button class="hub-lang-toggle" type="button" onclick={() => chooseLanguage(language.current === 'zh' ? 'zh-Hant' : language.current === 'zh-Hant' ? 'en' : 'zh')}>
        {language.current === 'en' ? 'EN' : language.current === 'zh-Hant' ? '繁' : '中'}
      </button>
      <div class="hub-gate-card">
        <span class="gate-glyph"><Icon name="server.rack" size={28} /></span>
        <h1 class="gate-title">Starmeter Hub</h1>
        <p class="gate-detail">{t('此 Hub 开启了访问密码，请输入密码查看看板。')}</p>
        <form class="hub-form" onsubmit={submitHubToken}>
          <input class="hub-input" type="password" bind:value={hubTokenInput} placeholder={t('输入访问密码')} autocomplete="current-password" />
          <button class="hub-btn" type="submit" disabled={hubSubmitting || !hubTokenInput.trim()}>{t('登录')}</button>
        </form>
        {#if hubAuthError}<p class="hub-err" role="alert">{t(hubAuthError)}</p>{/if}
        <p class="hub-tip">{t('未设访问密码时浏览器可直接打开；密码由服务端 STARMETER_HUB_VIEW_TOKEN 设置')}</p>
      </div>
    </div>
  {:else if phoneGate}
    <!-- A phone/Hub link that can't open the panel: why, and where the right one comes from, in the panel's place. -->
    <div class="phone-gate" class:hub-gate={onHub} role="status">
      {#if onHub}<div class="hub-gate-dots" aria-hidden="true"></div>{/if}
      <div class:hub-gate-card={onHub}>
        <span class="gate-glyph"><Icon name={onHub ? 'server.rack' : 'iphone'} size={30} /></span>
        <h1 class="gate-title">{t(onHub ? '连不上自建 Hub' : keyless ? '链接不完整' : '链接打不开')}</h1>
        <p class="gate-detail">{t(onHub ? (phoneProblem ?? '请检查 Hub 服务状态后重试。') : keyless ? '手机查看的链接要带上 # 后面的口令。请在电脑的“在手机上看”里扫码，或点二维码下的链接复制。' : phoneProblem ?? '')}</p>
      </div>
    </div>
  {:else}
  {#key viewKey}
    <!-- On a phone the pages keep the panel's width in the middle of the screen; 网页版 has all of it. -->
    <div class="view" class:centred={onPhone && !stageShown} style:--page-width={onPhone ? `${panelWidth}px` : null} in:pageIn={{ dir }} out:pageOut={{ dir }}>
      {#if phoneOpen}
        <PhonePage onback={back} onheight={(h) => (wanted.phone = h)} />
      {:else if sharing && snapshot?.dashboard}
        <SharePage dashboard={snapshot.dashboard} project={snapshot.project ?? { name: 'Starmeter', url: 'https://github.com/timecatbit/starmeter' }}
          {rangeOptions} onrange={perform} onback={back} onheight={(h) => (wanted.share = h)} />
      {:else if toolId && tool && snapshot?.dashboard}
        <ToolPage p={tool} dashboard={snapshot.dashboard} busy={busyNow} bind:scrollTop={toolScroll} onback={back}
          onopen={open} onchoose={choose} onheight={(h) => (wanted.tool = h)} />
      {:else if snapshot && pageEntry}
        <DetailPage page={pageEntry} open={pageOpen} busy={busyNow} bind:scrollTop={pageScroll} onback={back}
          onopen={open} onchoose={choose} ontoggled={(next) => (pageOpen = next)} onheight={setPageHeight} />
      {:else if snapshot && managerOnly}
        <ModulesPage entries={snapshot.moduleOptions ?? []} {leading} fromHome={settingsFromHome} bind:scrollTop={gridScroll}
          onback={finishModules} ondone={finishModules} onaction={perform} onopen={push} onheight={(h) => (wanted.grid = h)} />
      {:else if snapshot && stageReady}
        <!-- 网页版: the figures as they came in (held, as the panel holds them, while a range picked is read). -->
        <PhoneStage data={(waiting || groupHeld ? shown : snapshot.dashboard)!} {rangeOptions} reading={waiting} grouping={pickedGroup} {regrouping} {sessions} view={view === 'live' ? 'cards' : view}
          entries={without(snapshot.entries, sessions)} problem={phoneProblem} material={snapshot.appearance} onrange={perform} ongroup={(key) => perform(['set-group', key])}
          ondevice={(scope) => perform(['set-device-scope', scope])} deviceScope={pickedDevice ?? (waiting || groupHeld ? shown : snapshot.dashboard)?.deviceScope ?? 'all'}
          onhublogout={onHub && (snapshot?.dashboard?.hubAuthProtected || snapshot?.dashboard?.hubCanDelete) ? hubLogout : undefined} onview={chooseView} onshare={openShare} />
      {:else if snapshot && onPhone}
        <StageWaiting />
      {:else if snapshot}
        <HomePage entries={shown ? without(snapshot.entries, sessions) : snapshot.entries} dashboard={shown ? dashboardView : null} collapsible={shown?.allowCollapse === true && !onPhone} bind:scrollTop={homeScroll} onactivate={activate}
          onmove={perform} onheight={(h) => (wanted.home = h)} />
      {/if}
    </div>
  {/key}
  {/if}
  {#if onPhone && phoneProblem && !phoneGate}
    <p class="phone-problem" class:staged={stageShown} role="status">{t(phoneProblem)}</p>
  {/if}
  {#if hint}
    <span class="hint-bubble" role="tooltip" style:left="{hint.left}px" style:top="{hint.top}px">{hint.text}</span>
  {/if}
  {#if pinned && !grid}
    <!-- Pinned: a grabber says the top moves the panel; a thick corner, as iOS draws one, resizes it. -->
    <span class="grabber" class:faded={!chromeShown} transition:fade={{ duration: panel.reduceMotion ? 0 : 200 }} aria-hidden="true"></span>
    <!-- The grabber and a little around it move the window on every page, whatever the page has scrolled under it
         (the homepage sits 8pt in, its own strip below that). It ends above the header's buttons, at 11 and 14pt. -->
    <div class="strip" onmousedown={grabWindow} aria-hidden="true"></div>
    <span class="corner" class:faded={!chromeShown} role="separator" aria-label={t('拖动调整大小')} transition:fade={{ duration: panel.reduceMotion ? 0 : 200 }}
      onpointerdown={cornerDown} onpointermove={cornerMove} onpointerup={cornerUp} onpointercancel={cornerUp}>
      <!-- Its bend shares the window corner's centre (13pt in from both edges), 5pt inside the edge. -->
      <svg width="30" height="30" viewBox="0 0 30 30" aria-hidden="true"><path d="M25 8V17A8 8 0 0 1 17 25H8" /></svg>
    </span>
  {/if}
  {#if guiding && windowBox}
    <Guide container={windowBox} stage={guideState} rowKeys={planKeys} onfinish={endGuide}
      onmodules={() => { endGuide(); openSettings(); }} />
  {/if}
  {#if ask.current && sheetReady && ask.placed === 0}
    <!-- A question no row on screen asked (from the homepage or the grid): the panel shows it at its foot. -->
    <div class="ask-sheet"><InlineAsk question={ask.current.question} sheet /></div>
  {/if}
</div>

{#snippet dashboardView()}
  {#if shown && snapshot}
    <Dashboard data={shown} {rangeOptions} reading={waiting} onprefetch={prefetchRanges} {updateMark} {updateSaid} onupdates={openUpdates} {reveal} {glows} {summaryGlow} live={pinned || leaving !== null ? feed : null} {leaving} onleft={() => { if (pinned) return; leaving = null; feed = null; }} {liveStamp} {pinned}
      {pinInterval} onrange={perform} ondevice={(scope) => perform(['set-device-scope', scope])} deviceScope={pickedDevice ?? shown.deviceScope ?? null} onshare={openShare} onphone={openPhone} phoneOn={!!phone.view}
      onpin={() => { panel.hint = null; setPinned(!pinned); if (pinned) perform(['refresh-live']); }} onsettings={openSettings}
      onopentool={openTool} grouping={pickedGroup} {regrouping} ongroup={(key) => perform(['set-group', key])} {sessions} {view} onview={chooseView} busy={busyNow}
      onsize={(h) => (dashboardHeight = h)} onfloor={(h) => (floorHeight = h)} ontoggle={(id, expanded) => perform(['set-expanded', id, expanded ? 'true' : 'false'])}
      onopen={open} onchoose={choose} readonly={onPhone} />
  {/if}
{/snippet}

<style>
  .window {
    position: relative;
    overflow: hidden;
    border-radius: 13px;
    box-sizing: border-box;
  }
  .window::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: 13px;
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--separator) 35%, transparent);
    pointer-events: none;
  }
  .window.solid { background: var(--solid); }
  /* By night (standard style, solid): 网页版's sky, flat at the top, the night between, as the phone draws it; what floats
     on it (menus, a lifted row, a bubble) in a blue of that sky rather than grey. 手绘 keeps its blackboard. */
  :global(:root[data-theme='dark']:not([data-style='sketch'])) .window.solid:not(.staged) {
    --solid: #182D68;
    background: linear-gradient(180deg, var(--night-top) 72px, var(--night-mid) 48%, var(--night-low) calc(100% - 90px));
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light']):not([data-style='sketch'])) .window.solid:not(.staged) {
      --solid: #182D68;
      background: linear-gradient(180deg, var(--night-top) 72px, var(--night-mid) 48%, var(--night-low) calc(100% - 90px));
    }
  }
  /* 磨砂 and 玻璃 by night: the same sky and the same blue for what floats, laid over the material so it still shows
     through, thick on 磨砂 and thin on 玻璃 (用户：深色模式的磨砂和玻璃颜色需要对齐实色模式). */
  .window[data-material='frosted'] { --veil: 80%; }
  .window[data-material='glass'] { --veil: 56%; }
  :global(:root[data-theme='dark']:not([data-style='sketch'])) .window:is([data-material='frosted'], [data-material='glass']):not(.staged) {
    --solid: #182D68;
    background: linear-gradient(180deg, color-mix(in srgb, var(--night-top) var(--veil), transparent) 72px,
      color-mix(in srgb, var(--night-mid) var(--veil), transparent) 48%, color-mix(in srgb, var(--night-low) var(--veil), transparent) calc(100% - 90px));
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light']):not([data-style='sketch'])) .window:is([data-material='frosted'], [data-material='glass']):not(.staged) {
      --solid: #182D68;
      background: linear-gradient(180deg, color-mix(in srgb, var(--night-top) var(--veil), transparent) 72px,
        color-mix(in srgb, var(--night-mid) var(--veil), transparent) 48%, color-mix(in srgb, var(--night-low) var(--veil), transparent) calc(100% - 90px));
    }
  }
  /* On a phone the page is the screen, under the browser's bars too (viewport-fit=cover): no edge, no shadow. */
  .window.phone { position: fixed; inset: 0; border-radius: 0; background: var(--solid); }
  .phone-gate {
    position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px;
    padding: 0 32px calc(40px + env(safe-area-inset-bottom)); text-align: center; color: var(--secondary);
  }
  .gate-title { margin: 6px 0 0; font-size: 18px; font-weight: 600; color: var(--label); }
  .gate-detail { margin: 0; max-width: 320px; font-size: 14px; line-height: 1.55; }
  .hub-gate {
    overflow: hidden;
    background:
      radial-gradient(900px 520px at 50% -10%, rgba(112, 146, 255, 0.24), transparent 64%),
      linear-gradient(180deg, var(--night-top, #1c3272) 0%, var(--night-mid, #101f56) 52%, var(--night-low, #08102e) 100%);
    color: rgba(214, 222, 255, 0.78);
  }
  .hub-gate-dots {
    position: absolute;
    inset: 0;
    pointer-events: none;
    opacity: 0.45;
    background-image: radial-gradient(rgba(214, 226, 255, 0.26) 1px, transparent 1px);
    background-size: 22px 22px;
    mask-image: radial-gradient(ellipse 70% 65% at 50% 45%, #000 10%, transparent 100%);
    -webkit-mask-image: radial-gradient(ellipse 70% 65% at 50% 45%, #000 10%, transparent 100%);
  }
  .hub-gate-card {
    position: relative;
    z-index: 1;
    width: min(400px, 100%);
    padding: 32px 28px 28px;
    border-radius: 22px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    background: rgba(12, 22, 62, 0.56);
    border: 1px solid rgba(214, 226, 255, 0.14);
    backdrop-filter: blur(22px) saturate(1.4);
    -webkit-backdrop-filter: blur(22px) saturate(1.4);
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.45), inset 0 1px 0 rgba(255, 255, 255, 0.08);
  }
  .hub-gate .gate-glyph {
    width: 52px;
    height: 52px;
    border-radius: 15px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: rgba(129, 140, 248, 0.16);
    border: 1px solid rgba(165, 180, 252, 0.28);
    color: rgba(240, 244, 255, 0.96);
  }
  .hub-gate .gate-title { margin-top: 4px; color: rgba(244, 247, 255, 0.98); letter-spacing: -0.01em; }
  .hub-gate .gate-detail { color: rgba(214, 222, 255, 0.74); }
  .hub-form { display: flex; gap: 8px; width: 100%; margin-top: 8px; }
  .hub-input {
    flex: 1; min-width: 0; height: 40px; padding: 0 13px; border-radius: 11px;
    border: 1px solid rgba(214, 222, 255, 0.2); background: rgba(7, 13, 38, 0.68);
    color: rgba(244, 247, 255, 0.96); font: inherit; font-size: 14px; outline: none;
  }
  .hub-input::placeholder { color: rgba(196, 208, 248, 0.45); }
  .hub-input:focus { border-color: rgb(165, 180, 252); box-shadow: 0 0 0 3px rgba(140, 170, 255, 0.22); }
  .hub-btn {
    height: 40px; padding: 0 18px; border-radius: 11px; border: 0; cursor: pointer;
    background: linear-gradient(180deg, #919dff 0%, #7584f7 100%);
    color: #091133; font: inherit; font-size: 14px; font-weight: 650;
    transition: filter 0.15s, opacity 0.15s;
  }
  .hub-btn:hover:not(:disabled) { filter: brightness(1.08); }
  .hub-btn:disabled { opacity: 0.45; cursor: default; }
  .hub-err { margin: 4px 0 0; font-size: 13px; color: rgb(255, 168, 136); }
  .hub-tip { margin: 8px 0 0; max-width: 340px; font-size: 11.5px; line-height: 1.5; color: rgba(206, 218, 255, 0.52); }
  .window.phone::after { display: none; }
  .window.staged { background: transparent; }
  .view.centred { left: 50%; right: auto; width: var(--page-width); margin-left: calc(var(--page-width) / -2); }
  .window.browser {
    margin: 24px;
    box-shadow: 0 18px 50px rgba(0, 0, 0, 0.22), 0 0 0 0.5px rgba(0, 0, 0, 0.12);
    transition: height 0.3s var(--page-curve), width 0.3s var(--page-curve);
  }
  .window.browser:not(.solid) {
    background: color-mix(in srgb, var(--solid) 82%, transparent);
    backdrop-filter: blur(30px) saturate(1.6);
  }
  .view {
    position: absolute;
    inset: 0;
  }
  .ask-sheet {
    position: absolute;
    left: 8px;
    right: 8px;
    bottom: 8px;
    z-index: 12;
  }
  .grabber, .corner svg { transition: opacity 0.35s; }
  .grabber.faded, .corner.faded svg { opacity: 0; }
  .grabber {
    position: absolute;
    left: 50%;
    top: 4px;
    width: 34px;
    height: 4px;
    margin-left: -17px;
    border-radius: 2px;
    background: var(--knob);
    pointer-events: none;
  }
  .strip {
    position: absolute;
    left: 0;
    top: 0;
    width: 100%;
    height: 11px;
    z-index: 4;
    cursor: grab;
  }
  .strip:active { cursor: grabbing; }
  .corner {
    position: absolute;
    right: 0;
    bottom: 0;
    width: 30px;
    height: 30px;
    z-index: 5;
    cursor: nwse-resize;
    touch-action: none;
  }
  .corner path {
    fill: none;
    stroke: var(--knob);
    stroke-width: 4;
    stroke-linecap: round;
    transition: stroke 0.15s;
  }
  .corner:hover path, .corner:active path { stroke: var(--secondary); }
  .hint-bubble {
    position: absolute;
    z-index: 10;
    padding: 4px 12px;
    border-radius: 6px;
    background: var(--solid);
    box-shadow: 0 0 0 0.5px var(--separator), 0 2px 8px rgba(0, 0, 0, 0.12);
    font-size: 11px;
    white-space: nowrap;
    pointer-events: none;
  }
  .phone-problem {
    position: fixed;
    left: 12px;
    right: 12px;
    bottom: calc(12px + env(safe-area-inset-bottom));
    margin: 0;
    padding: 9px 12px;
    border-radius: 10px;
    font-size: 12px;
    line-height: 1.45;
    color: var(--label);
    background: color-mix(in srgb, var(--orange) 22%, var(--solid));
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.12);
  }
  /* Over 网页版: a pane of its glass, tinted by the warning, within the notch's safe area. */
  .hub-lang-toggle {
    position: absolute; top: 18px; right: 18px; z-index: 2;
    padding: 5px 12px; border-radius: 999px; font: inherit; font-size: 12px; font-weight: 600;
    color: rgba(240, 244, 255, 0.88); background: rgba(255, 255, 255, 0.09);
    border: 1px solid rgba(255, 255, 255, 0.18); backdrop-filter: blur(12px);
    -webkit-backdrop-filter: blur(12px); cursor: pointer;
    transition: background 0.15s, color 0.15s;
  }
  .hub-lang-toggle:hover { color: #fff; background: rgba(255, 255, 255, 0.16); }
  .phone-problem.staged {
    left: max(16px, env(safe-area-inset-left));
    right: max(16px, env(safe-area-inset-right));
    max-width: 560px;
    margin: 0 auto;
    padding: 11px 14px;
    border-radius: 16px;
    color: #fff;
    background: rgba(150, 80, 20, 0.72);
    backdrop-filter: blur(16px) saturate(1.4);
    -webkit-backdrop-filter: blur(16px) saturate(1.4);
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.3), inset 0 0 0 0.5px rgba(255, 255, 255, 0.18);
    z-index: 20;
  }
</style>
