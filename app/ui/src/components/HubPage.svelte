<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { HubReader, newestVersion, olderVersion, relativeTime, toolName, type HubRoute, type HubStatus } from '../lib/hubStatus.svelte';
  import { usageShare } from '../lib/detail';
  import { acceptHashToken, applyHubEntryTimes, checkHubAdminKey, clearHubToken, deleteHubDevice, followHubAdminElsewhere, hasHubToken, prepareHubSnapshot, setHubAdminKey, setHubToken, hubAdminRemembered } from '../lib/hubBackend';
  import { language, chooseLanguage, NAMES, localize, reads, shown, t } from '../lib/i18n.svelte';
  import { paintEdges } from '../lib/edges';
  import { PROJECT_URL } from '../lib/project';
  import { applyStageTheme, stageLook } from '../lib/stageLook.svelte';
  import { panel } from '../lib/ui.svelte';
  import PhoneStage from './PhoneStage.svelte';
  import type { Dashboard, Entry } from '../lib/types';
  import AppIcon from './AppIcon.svelte';
  import GitHubMark from './GitHubMark.svelte';
  import MoreButton from './MoreButton.svelte';
  import HubDevices from './HubDevices.svelte';
  import HubDeviceHeader from './HubDeviceHeader.svelte';
  import HubDeviceNow from './HubDeviceNow.svelte';
  import HubLive from './HubLive.svelte';
  import SharePage from './SharePage.svelte';
  import Icon from './Icon.svelte';

  const reader = new HubReader();
  let visible = $state(false), resume = $state(0), seenResume = -1;
  // The board is open to anyone, and a live page left open kept every device reporting every 2 s for good. Ten minutes
  // without a click, a touch, a key, a scroll or the pointer moving, it pauses (the devices back to every 10 s); any of
  // them resumes it (UX-30). A tab holding the upload key is the Hub's owner's, watching on purpose: it never pauses (the
  // user: 有 Key 就不暂停).
  const LIVE_IDLE_MS = 10 * 60_000;
  let liveWake = $state(0);
  function wakeLive() {
    reader.livePaused = false;
    liveWake++;
  }
  onMount(() => {
    let lastTouch = Date.now();
    const touched = () => {
      lastTouch = Date.now();
      if (reader.livePaused) wakeLive();
    };
    const check = setInterval(() => {
      if (!reader.livePaused && reader.watching && !status?.hubCanDelete && Date.now() - lastTouch > LIVE_IDLE_MS) reader.livePaused = true;
    }, 15_000);
    const kinds = ['pointerdown', 'pointermove', 'keydown', 'wheel', 'touchstart'] as const;
    for (const kind of kinds) window.addEventListener(kind, touched, { passive: true });
    return () => {
      clearInterval(check);
      for (const kind of kinds) window.removeEventListener(kind, touched);
    };
  });
  let route = $state<HubRoute>('home');
  let deviceId = $state('');
  let from = $state<'home' | 'live'>('home');
  let restoreScroll = $state(false);
  let pushedFrom: 'home' | 'live' | null = null;
  let lastHash = '';
  let focusVersion = $state(0);
  let lastFocusedRoute = '';

  let homeRange = $state('today'), homeGroup = $state('tool');
  let deviceRange = $state('today'), deviceGroup = $state('tool');
  const range = $derived(route === 'device' ? deviceRange : homeRange);
  const group = $derived(route === 'device' ? deviceGroup : homeGroup);
  type DeviceHistoryState = { pushedFrom?: 'home' | 'live'; devRange?: string; devGroup?: string; homeRange?: string; homeGroup?: string };

  function setActiveRange(next: string) {
    const st = (history.state ?? {}) as DeviceHistoryState;
    if (route === 'device') {
      deviceRange = next;
      history.replaceState({ ...st, devRange: next, devGroup: deviceGroup }, '', location.href);
    } else {
      homeRange = next;
      history.replaceState({ ...st, homeRange: next, homeGroup }, '', location.href);
    }
  }

  function setActiveGroup(next: string) {
    const st = (history.state ?? {}) as DeviceHistoryState;
    if (route === 'device') {
      deviceGroup = next;
      history.replaceState({ ...st, devRange: deviceRange, devGroup: next }, '', location.href);
    } else {
      homeGroup = next;
      history.replaceState({ ...st, homeRange, homeGroup: next }, '', location.href);
    }
  }
  let password = $state(''), sharing = $state(false), problem = $state('');
  let confirmRemove = $state(false), removing = $state(false);
  let notice = $state<{ text: string; at: number } | null>(null);
  /** A device runs a newer Starmeter than this Hub: said to whoever manages the Hub (its key in this tab), with how to
   *  update it, since a Hub doesn't update itself. Closed, it stays closed for that version in this tab. */
  const HUB_UPDATE_DOC = `${PROJECT_URL}/blob/main/docker/hub/README.md#%E6%9B%B4%E6%96%B0-hub`;
  let hubUpdateClosed = $state(readClosedUpdate());
  function readClosedUpdate() { try { return sessionStorage.getItem('starmeter.hubUpdateClosed') ?? ''; } catch { return ''; } }
  const hubUpdate = $derived.by(() => {
    if (!status?.hubCanDelete || !status.hubVersion) return '';
    const newest = newestVersion(status.devices);
    // Closed for a version, it stays closed for it and any before it (a device on the newest one removed, the next
    // newest is no news); a newer release says it again.
    return newest && olderVersion(status.hubVersion, newest) && (!hubUpdateClosed || olderVersion(hubUpdateClosed, newest)) ? newest : '';
  });
  function closeHubUpdate() {
    const version = hubUpdate;
    hubUpdateClosed = version;
    try { sessionStorage.setItem('starmeter.hubUpdateClosed', version); } catch { /* the tab forgets it */ }
  }
  let eventsExpanded = $state(false);
  let recoveringFromTrouble = $state(false);

  $effect(() => {
    void route;
    void deviceId;
    eventsExpanded = false;
  });

  $effect(() => {
    if (reader.trouble) {
      recoveringFromTrouble = true;
    } else if (recoveringFromTrouble && !reader.fetching && !reader.statsTrouble) {
      recoveringFromTrouble = false;
    }
  });

  const snap = $derived(reader.snapshot ? localize(prepareHubSnapshot(reader.snapshot)) : null);
  const data = $derived(snap?.dashboard);
  const rangeOptions = $derived(reader.rangeOptions.map((o) => ({ ...o, label: shown(o.label), checked: o.action?.[1] === range })));
  const status = $derived(reader.status);
  // The key put in while 实时 was paused: it goes on at once.
  $effect(() => { if (status?.hubCanDelete && reader.livePaused) untrack(wakeLive); });
  const hubEntries = $derived(
    snap ? applyHubEntryTimes(snap.entries, status?.now ?? Date.now() / 1000, language.current) : [],
  );
  const machines = $derived(status?.devices ?? []);
  const selected = $derived(route === 'device' ? machines.find((d) => d.id === deviceId) : undefined);
  const displayName = $derived(selected ? (data?.deviceScope === selected.id && data.deviceName ? data.deviceName : selected.name) : '');
  const fleetWorking = $derived(machines.filter((d) => d.online && d.state === 'working').length);
  const onlineCount = $derived(machines.filter((d) => d.online).length);
  const working = $derived(
    route === 'device' ? (selected?.online && selected.state === 'working' ? 1 : 0) : fleetWorking,
  );
  const showHomeUsage = $derived(
    !!status && (machines.length > 0 || !!data?.providers.some((p) => p.available && p.tokens > 0)),
  );
  /** Wait for initial snapshot on Hub Home so refresh paints Totals + Devices together without a `—` flash. */
  const homeReady = $derived(!!status && (!!data || machines.length === 0 || reader.statsTrouble));
  const waiting: Dashboard = { date: '', dates: [], providers: [], rangeKey: '', rangeLabel: '', chartUnit: '', chartSpan: '', chartStatus: '' };
  const displayedRange = $derived(data?.rangeKey ?? range);
  const homeScopeLabel = $derived(machines.length > 1 ? t('含 {n} 台设备', { n: machines.length }) : undefined);
  const stale = $derived(reader.trouble);

  const deviceRow = $derived(route === 'device' && selected ? data?.deviceList?.find((r) => r.id === selected.id) : undefined);
  const deviceUsageEmpty = $derived(
    route === 'device'
      && !!selected
      && (selected.lastUsage <= 0
        || deviceRow?.fresh === false
        || (!!data && !data.providers.some((p) => p.available && (p.tokens > 0 || p.requests > 0 || (p.credits ?? 0) > 0)))),
  );

  const emptyDeviceUsage = $derived.by(() => {
    if (route !== 'device' || !selected) return undefined;
    const rangeKey = data?.rangeKey || range;
    const rangeName = data?.rangeLabel || rangeOptions.find((o) => o.checked)?.label || t('今天');
    if (selected.lastUsage <= 0) return t('这台设备还没上传过用量');
    if (deviceRow && deviceRow.fresh === false && status) {
      // R13-18: use the same relativeTime as the device header so sync age never contradicts itself.
      const rel = relativeTime(selected.lastUsage, status.now, t, language.current) || t('刚刚');
      if (rangeKey === 'today') return t('这台设备 {time}最后同步，今天的数据未计入', { time: rel });
      return t('这台设备 {time}最后同步，{range}的数据未计入', { time: rel, range: rangeName });
    }
    if (rangeKey === 'today') return t('这台设备在今天没有调用');
    if (rangeKey === 'yesterday') return t('这台设备在昨天没有调用');
    return t('这台设备在{range}没有调用', { range: rangeName });
  });

  function showNotice(text: string) {
    const at = Date.now();
    notice = { text, at };
    setTimeout(() => {
      if (notice?.at === at) notice = null;
    }, 4500);
  }

  function buildHash(nextRoute: HubRoute, id = '', nextFrom: 'home' | 'live' = 'home'): string {
    const cur = new URLSearchParams(location.hash.slice(1));
    const next = new URLSearchParams();
    const l = cur.get('l');
    if (l) next.set('l', l);
    if (nextRoute === 'live') {
      next.set('view', 'live');
    } else if (nextRoute === 'device' && id) {
      next.set('device', id);
      if (nextFrom === 'live') next.set('from', 'live');
    }
    const qs = next.toString();
    return location.pathname + location.search + (qs ? '#' + qs : '');
  }

  function fromHash(fromPop = false) {
    if (acceptHashToken()) liveWake++;
    lastHash = location.hash;
    const hash = new URLSearchParams(location.hash.slice(1));
    const viewParam = hash.get('view');
    const devParam = hash.get('device') ?? '';

    // Legacy URL compatibility (`DESIGN.md` §3.1): `#view=live&device=<id>` redirects to `#device=<id>&from=live`.
    if (viewParam === 'live' && devParam) {
      const canonical = buildHash('device', devParam, 'live');
      history.replaceState(history.state, '', canonical);
      lastHash = location.hash;
      route = 'device';
      deviceId = devParam;
      from = 'live';
    } else if (devParam) {
      route = 'device';
      deviceId = devParam;
      from = hash.get('from') === 'live' ? 'live' : 'home';
    } else if (viewParam === 'live') {
      route = 'live';
      deviceId = '';
      from = 'live';
    } else {
      route = 'home';
      deviceId = '';
      from = 'home';
    }

    if (fromPop && route !== 'device') {
      restoreScroll = true;
    }
    // R13-15 & HUB-UX-R1: read pushedFrom and per-view filter state from history.state so Overview filters survive
    // reload-on-detail + Back/Forward while fresh new-tab opens keep default today/tool.
    const st = typeof history !== 'undefined' ? (history.state as DeviceHistoryState | null) : null;
    pushedFrom = route === 'device' ? (st?.pushedFrom ?? null) : null;
    if (st?.homeRange) homeRange = st.homeRange;
    if (st?.homeGroup) homeGroup = st.homeGroup;
    if (route === 'device') {
      deviceRange = st?.devRange ?? homeRange;
      deviceGroup = st?.devGroup ?? homeGroup;
    }
    sharing = false;
    confirmRemove = false;
    problem = '';

    const routeKey = route === 'device' ? `device:${deviceId}` : route;
    if (lastFocusedRoute && routeKey !== lastFocusedRoute) {
      lastFocusedRoute = routeKey;
      focusVersion++;
    } else if (!lastFocusedRoute) {
      lastFocusedRoute = routeKey;
    }
  }

  function goTab(target: 'home' | 'live') {
    pushedFrom = null;
    restoreScroll = false;
    if (route === target) {
      const scroller = document.querySelector<HTMLElement>('.stage .scroll');
      if (scroller) scroller.scrollTop = 0;
      // A phone's page scrolls the screen itself (PhoneStage.svelte, flow).
      if (document.documentElement.classList.contains('page-scroll')) window.scrollTo(0, 0);
      return;
    }
    history.pushState({ homeRange, homeGroup }, '', buildHash(target));
    fromHash();
  }

  function openDevice(id: string, source: 'home' | 'live') {
    if (route === 'home') {
      const cur = (history.state ?? {}) as DeviceHistoryState;
      history.replaceState({ ...cur, homeRange, homeGroup }, '', location.href);
    }
    pushedFrom = source;
    restoreScroll = false;
    deviceRange = homeRange;
    deviceGroup = homeGroup;
    history.pushState(
      { pushedFrom: source, devRange: homeRange, devGroup: homeGroup, homeRange, homeGroup },
      '',
      buildHash('device', id, source),
    );
    fromHash();
  }

  function switchDevice(id: string) {
    restoreScroll = false;
    history.replaceState(history.state, '', buildHash('device', id, from));
    fromHash();
  }

  function goBack() {
    restoreScroll = true;
    if (pushedFrom === from) {
      history.back();
      return;
    }
    pushedFrom = null;
    history.replaceState({ homeRange, homeGroup }, '', buildHash(from));
    fromHash();
  }

  function lang(next: string) {
    chooseLanguage(next);
    const hash = new URLSearchParams(location.hash.slice(1));
    hash.set('l', next);
    history.replaceState(history.state, '', location.pathname + location.search + '#' + hash);
  }

  /** An admin's upload key typed on a device page (UX-10): kept for this tab when the Hub then lets it manage devices,
   *  else dropped and the page reads on as before. */
  /** 退出管理模式: the key forgotten in this tab; the board reads on as a visitor's, its 实时 pausing again. */
  function leaveAdmin() {
    adminRound++;
    setHubAdminKey('');
    adminRemembered = false;
    adminPending = undefined;
    resume++;
  }
  /** Each way out of admin mode (退出管理模式, 退出登录, another tab's) ends the key checks still on their way: one the
   *  Hub then says yes to keeps nothing and signs nothing back in (R17-12). */
  let adminRound = 0;

  /** Remembered on this device too when asked (用户：上报key可以记住吗？…加上，默认不勾). Read again with each status:
   *  the key can go on its own (the Hub turned it down, another tab left admin mode). */
  let adminRemembered = $state(hubAdminRemembered());
  $effect(() => { void status; adminRemembered = hubAdminRemembered(); });
  /** A key just taken, until the next status says so itself: the bar's 管理模式 and the live page's note in step, not
   *  one before the other (R16-07). */
  let adminPending = $state.raw<HubStatus | null | undefined>(undefined);
  const admin = $derived(!!status?.hubCanDelete || (adminPending !== undefined && adminPending === status));
  $effect(() => { if (adminPending !== undefined && adminPending !== status) adminPending = undefined; });
  /** Checked with the key alone first, and kept only once the Hub says it can manage devices: a wrong key never stands
   *  in for the password, nor stays on this device (R16-02). 'unreachable' when the Hub didn't answer, so the page
   *  doesn't call a right key wrong (R16-07). */
  async function becomeAdmin(key: string, remember = false): Promise<'ok' | 'wrong' | 'unreachable' | 'dropped'> {
    const round = adminRound;
    const verdict = await checkHubAdminKey(key);
    if (round !== adminRound) return 'dropped';
    if (verdict !== 'ok') return verdict;
    setHubAdminKey(key, remember);
    adminRemembered = remember;
    adminPending = status;
    resume++;
    return 'ok';
  }
  onMount(() => {
    const elsewhere = (event: StorageEvent) => {
      if (!followHubAdminElsewhere(event)) return;
      adminRound++;
      adminRemembered = false;
      adminPending = undefined;
      resume++;
    };
    addEventListener('storage', elsewhere);
    return () => removeEventListener('storage', elsewhere);
  });

  function resetAuth(token: string) {
    adminRound++;
    clearHubToken();
    if (token) setHubToken(token);
    adminRemembered = false;
    adminPending = undefined;
    password = '';
    reader.clearCache();
    reader.status = null;
    reader.snapshot = null;
    reader.auth = null;
    resume++;
  }

  async function confirmDeleteDevice() {
    if (!selected || removing) return;
    const removedName = displayName || selected.name;
    const targetFrom = from;
    const targetPage = focusVersion;
    const round = adminRound;
    removing = true;
    problem = '';
    try {
      await deleteHubDevice(selected.id);
      reader.clearCache();
      if (round !== adminRound) return;
      // Browser Back and a switch to another device can both win the race with the delete.
      if (targetPage === focusVersion) {
        confirmRemove = false;
        const canPopBack = pushedFrom === targetFrom;
        pushedFrom = null;
        restoreScroll = false;
        if (canPopBack) {
          history.back();
        } else {
          history.replaceState({ homeRange, homeGroup }, '', buildHash(targetFrom));
          fromHash();
        }
      }
      resume++;
      showNotice(t('已移除 {name}', { name: removedName }));
    } catch {
      if (round !== adminRound || targetPage !== focusVersion) return;
      confirmRemove = false;
      problem = t('删除设备失败，请确认使用的是上报 Key');
    } finally {
      removing = false;
    }
  }

  $effect(() => {
    const effective = stageLook.theme === 'auto' ? 'dark' : stageLook.theme;
    applyStageTheme(effective);
    // The login page is always the night sky, whatever the theme chosen: its bars too.
    if (reader.auth !== null) paintEdges('#1A2D64', '#050A24', '#0D1942');
    else if (effective === 'dark') paintEdges('#1F3A7A', '#050A24', '#0E1D4C');
    else if (effective === 'light') paintEdges('#DCE3FF', '#F7F6FF', '#EEF0FF');
  });

  $effect(() => {
    if (typeof document === 'undefined') return;
    document.title = route === 'device' && displayName ? `${displayName} · Starmeter Hub` : 'Starmeter Hub';
  });

  $effect(() => {
    const version = focusVersion;
    const curRoute = route;
    if (version <= 0 || curRoute === 'device') return;
    const frame = requestAnimationFrame(() => {
      const target = curRoute === 'live'
        ? document.querySelector<HTMLElement>('section.plot h2')
        : document.querySelector<HTMLElement>('.stats-title, .fleet-head h2');
      if (target) {
        if (!target.hasAttribute('tabindex')) target.setAttribute('tabindex', '-1');
        target.focus({ preventScroll: true });
      }
    });
    return () => cancelAnimationFrame(frame);
  });

  let confirmCancelBtn: HTMLButtonElement | undefined = $state();
  let returnFocusTo: HTMLElement | null = null;
  $effect(() => {
    if (!confirmRemove) return;
    // R13-19: move focus into the confirmation dialog when it opens and restore it on close.
    returnFocusTo = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const frame = requestAnimationFrame(() => confirmCancelBtn?.focus({ preventScroll: true }));
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !removing) confirmRemove = false;
    };
    document.addEventListener('keydown', onKey);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener('keydown', onKey);
      const prev = returnFocusTo;
      returnFocusTo = null;
      if (prev && prev.isConnected) prev.focus({ preventScroll: true });
    };
  });

  onMount(() => {
    fromHash();
    const visibility = () => { visible = !document.hidden; if (visible) resume++; };
    const onHash = () => {
      if (location.hash === lastHash) return;
      fromHash(false);
      resume++;
    };
    // R13-14: in-app back / browser popstate is navigation, not returning from background, so don't send `fresh=1`.
    const onPop = () => { fromHash(true); };
    visibility();
    document.addEventListener('visibilitychange', visibility);
    window.addEventListener('hashchange', onHash);
    window.addEventListener('popstate', onPop);
    return () => {
      document.removeEventListener('visibilitychange', visibility);
      window.removeEventListener('hashchange', onHash);
      window.removeEventListener('popstate', onPop);
    };
  });

  $effect(() => {
    // Sharing from a live page reads the statistics it shares: 实时's are the overview's, a device's its own.
    const [rt, dev, r, g, epoch, devLive] = [
      shareFromLive && route === 'live' ? 'home' : route, deviceId, range, group, resume, isDeviceLive && !shareFromLive,
    ] as const;
    void liveWake;
    if (!visible) return;
    const fresh = seenResume !== epoch;
    seenResume = epoch;
    return untrack(() => reader.start(rt, dev, r, g, fresh, devLive, shareFromLive && !reader.snapshot));
  });

  $effect(() => {
    if (status?.liveInterval === 0) {
      if (route === 'live') {
        history.replaceState({ homeRange, homeGroup }, '', buildHash('home'));
        fromHash();
      } else if (route === 'device' && from === 'live') {
        history.replaceState({ homeRange, homeGroup }, '', buildHash('device', deviceId, 'home'));
        fromHash();
      }
    }
  });

  const isDeviceLive = $derived(route === 'device' && from === 'live');
  const isDeviceStats = $derived(route === 'device' && from !== 'live');
  const deviceEvents = $derived(isDeviceLive && selected ? reader.events.filter((e) => e.device === selected.id) : []);
  const showDeviceActivity = $derived(
    isDeviceLive
      && !!status
      && !!selected
      && (deviceEvents.length > 0 || (status.liveInterval > 0 && selected.online && (selected.live === 'on' || selected.live === 'starting'))),
  );

  const STALE_VALUE_RE = /(截至|刷新失败|刷新失敗|待更新|待同步|过期|過期|离线|離線|未发现|未發現|打开|打開|已标记|已標記|\bas of\b|failed|stale|pending|offline|not found|open\s)/i;
  /** A window named the week, in any language (本周, 本週, This week). */
  const weeklyWindow = (label: string) => {
    const name = label.trim();
    return reads(name, '本周') || reads(name, '每周') || /^weekly$/i.test(name);
  };
  const SUB_MODULES = new Set([
    'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription',
    'grok-subscription', 'kimi-subscription', 'minimax', 'minimax-subscription', 'qoder-subscription',
  ]);
  const FRESH_ALERT_MAX_AGE = 600;

  /** The service's name without 订阅, read from what the engine wrote (English says "ChatGPT plan"), in the language
   *  chosen. */
  function cleanServiceName(e: Entry): string {
    const label = e.source?.label ?? e.label;
    return shown(label.replace(/\s*(订阅|訂閱|Subscription)$/i, '').trim() || label);
  }

  function gaugeAlertText(name: string, gaugeLabel: string, group?: string): string {
    const cleanGauge = gaugeLabel.trim();
    if (!group && weeklyWindow(cleanGauge)) {
      return t('{name} 本周额度已用完', { name });
    }
    const win = group ? `${group} ${cleanGauge}` : cleanGauge;
    return t('{name} {window} 额度已用完', { name, window: win });
  }

  function parseExactPercent(value?: string): number | null {
    if (!value) return null;
    const shares = [...value.matchAll(/(\d+(?:\.\d+)?)(?=%)/g)].map((m) => Number(m[1]));
    return shares.length ? Math.max(...shares) : null;
  }

  function reportersOf(reportedBy?: string[], children?: Entry[]): string[] | undefined {
    if (reportedBy && reportedBy.length > 0) return reportedBy;
    const row = (children ?? []).find((c) => /^(上报设备|上報裝置|Reported by)$/i.test(c.source?.label ?? c.label) && c.value);
    if (!row?.value) return undefined;
    const parsed = row.value.split(/\s*[·,、]\s*/).map((s) => s.trim()).filter(Boolean);
    return parsed.length ? parsed : undefined;
  }

  /** Lightweight confirmed exhausted-subscription alerts for Hub Overview (`HUB-UX-04`, `HUB-UX-R3`, `HUB-UX-R4`).
   *  Requires exact confirmed exhaustion (>= 100% / >= 1), fresh reading (<= 10 min), and at least one online reporting
   *  device. Stale, unknown, offline-only, or network-recovering readings stay quiet. */
  const exhaustedAlerts = $derived.by((): { key: string; text: string; entry: Entry; accountKey?: string }[] => {
    if (route !== 'home' || !status || reader.trouble || reader.statsTrouble || recoveringFromTrouble) return [];
    if (onlineCount <= 0) return [];
    // HUB-UX-R4: determine online eligibility strictly from live `status.devices` (not cached `dashboard.deviceList`,
    // which stays at the previous snapshot until usageVersion bumps); use `deviceList` only to alias disambiguated names
    // for devices confirmed online in `status.devices`.
    const onlineIds = new Set<string>();
    const onlineReporters = new Set<string>();
    for (const d of machines) {
      if (!d.online) continue;
      onlineIds.add(d.id);
      onlineReporters.add(d.id);
      if (d.name) onlineReporters.add(d.name);
    }
    for (const row of data?.deviceList ?? []) {
      if (!onlineIds.has(row.id)) continue;
      if (row.name) onlineReporters.add(row.name);
    }
    const hasOnlineReporter = (reporters?: string[]) => {
      if (!reporters || reporters.length === 0) return true;
      return reporters.some((rep) => onlineReporters.has(rep));
    };

    const nowSec = status.now;
    const hasOnlineConfirmation = (
      confirmed: { id?: string; device: string; asOf?: number }[] | undefined,
      fallbackReporters: string[] | undefined,
      fallbackAsOf: number | undefined,
    ) => {
      if (confirmed !== undefined) {
        return confirmed.some((c) => {
          const online = c.id ? onlineIds.has(c.id) : onlineReporters.has(c.device);
          if (!online) return false;
          const ts = c.asOf ?? fallbackAsOf ?? 0;
          return ts > 0 && nowSec - ts <= FRESH_ALERT_MAX_AGE;
        });
      }
      if (!fallbackAsOf || fallbackAsOf <= 0 || nowSec - fallbackAsOf > FRESH_ALERT_MAX_AGE) return false;
      return hasOnlineReporter(fallbackReporters);
    };

    const out: { key: string; text: string; entry: Entry; accountKey?: string }[] = [];
    for (const e of hubEntries) {
      if (e.separator || e.section || !e.label) continue;
      const isSub = e.category === 'subscription' || usageShare(e) !== null || (!!e.module && SUB_MODULES.has(e.module));
      if (!isSub) continue;
      const rawVal = e.source?.value ?? e.value ?? '';
      if (!rawVal || STALE_VALUE_RE.test(rawVal) || e.asOfLabel) continue;
      const baseName = cleanServiceName(e);
      const entryReporters = reportersOf(e.reportedBy, e.children);

      if (e.accounts && e.accounts.length >= 2) {
        for (const acc of e.accounts) {
          if (acc.switched || acc.stale) continue;
          if (!acc.asOf || acc.asOf <= 0 || nowSec - acc.asOf > FRESH_ALERT_MAX_AGE) continue;
          const accRaw = acc.source?.value ?? acc.value ?? '';
          if (accRaw && STALE_VALUE_RE.test(accRaw)) continue;
          const accReporters = reportersOf(acc.reportedBy, acc.children) ?? entryReporters;
          const accName = acc.label ? `${baseName} (${acc.label})` : baseName;
          const accountKey = acc.fingerprint || acc.label;
          if (acc.gauges && acc.gauges.length > 0) {
            const accGauges = acc.gauges.filter(
              (g) => g.used >= 100 && g.level === 'critical' && hasOnlineConfirmation(g.confirmedBy, accReporters, acc.asOf),
            );
            if (accGauges.length) {
              const weekly = accGauges.find((g) => !g.group && weeklyWindow(g.label));
              const pick = weekly ?? accGauges[0];
              out.push({ key: `${e.module ?? e.label}:${accountKey}:${pick.label}`, text: gaugeAlertText(accName, pick.label, pick.group), entry: e, accountKey });
            }
          } else {
            const accPct = acc.percent !== undefined ? acc.percent : parseExactPercent(acc.value);
            if (accPct !== null && accPct >= 100 && acc.usageLevel === 'critical' && hasOnlineConfirmation(acc.confirmedBy, accReporters, acc.asOf)) {
              const text = /^(本周已用|本週已用)/.test(accRaw) ? t('{name} 本周额度已用完', { name: accName }) : t('{name} 额度已用完', { name: accName });
              out.push({ key: `${e.module ?? e.label}:${accountKey}`, text, entry: e, accountKey });
            }
          }
        }
        continue;
      }

      if (!e.asOf || e.asOf <= 0 || nowSec - e.asOf > FRESH_ALERT_MAX_AGE) continue;
      if (e.gauges && e.gauges.length > 0) {
        const hitGauges = e.gauges.filter(
          (g) => g.used >= 100 && (g.level === 'critical' || e.usageLevel === 'critical') && hasOnlineConfirmation(g.confirmedBy, entryReporters, e.asOf),
        );
        if (hitGauges.length) {
          const weekly = hitGauges.find((g) => !g.group && weeklyWindow(g.label));
          if (weekly) {
            out.push({ key: `${e.module ?? e.label}:weekly`, text: gaugeAlertText(baseName, weekly.label), entry: e });
          } else {
            for (const g of hitGauges.slice(0, 2)) {
              out.push({ key: `${e.module ?? e.label}:${g.group ?? ''}:${g.label}`, text: gaugeAlertText(baseName, g.label, g.group), entry: e });
            }
          }
        }
      } else {
        const pct = usageShare(e);
        if (pct !== null && pct >= 1 && e.usageLevel === 'critical' && hasOnlineConfirmation(e.confirmedBy, entryReporters, e.asOf)) {
          const text = /^(本周已用|本週已用)/.test(rawVal) ? t('{name} 本周额度已用完', { name: baseName }) : t('{name} 额度已用完', { name: baseName });
          out.push({ key: `${e.module ?? e.label}:main`, text, entry: e });
        }
      }
    }
    return out;
  });

  const stageRoute = $derived(route === 'device' ? `device:${from}:${deviceId}` : route);
  /** The live pages share too, as the overview and the device's page do: the bar's buttons in one place on every page
   *  (用户：这实时页的分享按钮怎么又被吃了？). 实时 shares every device's usage, a device's live page that device's;
   *  their statistics are read only once 分享 is pressed. */
  const canShare = $derived(
    (route === 'home' && !!data) || (isDeviceStats && !!selected && !!data && !deviceUsageEmpty)
      || (route === 'live' && !!status) || (isDeviceLive && !!selected && selected.lastUsage > 0),
  );
  const shareFromLive = $derived(sharing && (route === 'live' || isDeviceLive));
  // The share page freezes its first reading. A snapshot left by Overview can be minutes old by now.
  function beginShare() {
    if (sharing) return;
    if (route === 'live' || isDeviceLive) {
      reader.snapshot = null;
      notice = null;
    }
    sharing = true;
  }
  $effect(() => {
    if (shareFromLive && !snap && reader.statsTrouble) {
      sharing = false;
      showNotice(t('统计加载失败，请重新分享'));
    }
  });
  // Only figures of the scope shared: just after 分享 on a live page the overview's (or another device's) may still be
  // the ones read, until this scope's arrive.
  const shareDashboard = $derived(
    route === 'device'
      ? data && selected && displayName && (data.deviceScope ?? 'all') === selected.id
        ? { ...data, deviceScope: selected.id, deviceName: displayName }
        : undefined
      : data && (data.deviceScope ?? 'all') === 'all' ? data : undefined,
  );
  const showStatsTrouble = $derived(reader.statsTrouble && !reader.trouble && (route === 'home' || isDeviceStats));
  const hubStatusTone = $derived<'ok' | 'idle' | 'bad'>(
    reader.trouble
      ? 'bad'
      : !status
        ? 'idle'
        : route === 'device' || onlineCount > 0
          ? 'ok'
          : 'idle',
  );
  const hubStatusText = $derived.by(() => {
    if (reader.trouble) return t('连不上 Hub · 正在重试');
    if (!status) return t('正在获取最新数据…');
    if (route === 'device') return t('Hub 已连接');
    return `Hub · ${onlineCount}/${machines.length} ${t('在线')}`;
  });
</script>

{#snippet hubNav()}
  <nav class="hub-nav" aria-label="Starmeter Hub">
    <button
      type="button"
      aria-pressed={route === 'home' || (route === 'device' && from === 'home')}
      onclick={() => goTab('home')}
    >{t('总览')}</button>
    {#if status && status.liveInterval > 0}
      <button
        type="button"
        aria-pressed={route === 'live' || (route === 'device' && from === 'live')}
        onclick={() => goTab('live')}
      >{t('实时')}</button>
    {/if}
  </nav>
{/snippet}

{#snippet topBanner()}
  {#if notice}
    <div class="hub-notice" role="status">
      <span>{notice.text}</span>
      <button type="button" class="notice-close" aria-label={t('关闭提示')} onclick={() => (notice = null)}>×</button>
    </div>
  {/if}
  {#if hubUpdate && status?.hubVersion}
    <div class="hub-notice hub-update" role="status">
      <span>{t('Hub 可更新到 {v}（现在 {hub}）', { v: hubUpdate, hub: status.hubVersion })}
        <a href={HUB_UPDATE_DOC} target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">{t('怎么更新')}</a></span>
      <button type="button" class="notice-close" aria-label={t('关闭提示')} onclick={closeHubUpdate}>×</button>
    </div>
  {/if}
  {#if reader.livePaused && reader.watching}
    <button type="button" class="hub-notice live-paused" onclick={wakeLive}>{t('实时已暂停 · 点一下继续')}</button>
  {/if}
  {#if showStatsTrouble}
    <div class="hub-notice stats-trouble" role="status">
      <span>{t('统计加载失败，稍后自动重试')}</span>
    </div>
  {/if}
  {#if !status || (route === 'home' && !homeReady)}
    <div class="health unavailable" class:bad={reader.trouble} role="status">
      <i></i>{t(reader.trouble ? '连不上 Hub · 正在重试' : '正在获取最新数据…')}
    </div>
  {:else if route === 'device' && !selected}
    <div class="missing-bar">
      <button type="button" class="back" onclick={goBack}>
        <Icon name="chevron.left" size={13} />{from === 'live' ? t('实时') : t('总览')}
      </button>
      <p class="unavailable">{t('找不到这台设备，可能已被移除')}</p>
    </div>
  {/if}
{/snippet}

{#snippet deviceHeader()}
  {#if status && selected}
    <div class="selected-top">
      <HubDeviceHeader
        device={selected}
        {displayName}
        devices={machines}
        {from}
        {admin}
        now={status.now}
        {stale}
        onback={goBack}
        onswitch={switchDevice}
        onremove={() => { problem = ''; confirmRemove = true; }}
        onadmin={becomeAdmin}
        {focusVersion}
      />
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    </div>
  {/if}
{/snippet}

{#snippet fleet()}
  {#if status}
    <section class="fleet">
      <div class="fleet-head">
        <div class="fleet-title">
          <h2>{t('设备')}</h2>
          {#if machines.length > 0}
            <span class="fleet-pill num" class:active={fleetWorking > 0 && !stale}>
              <i class:on={onlineCount > 0 && !stale} class:working={fleetWorking > 0 && !stale} aria-hidden="true"></i>
              {fleetWorking > 0
                ? t('{w} 工作中 · {on}/{total} 在线', { w: fleetWorking, on: onlineCount, total: machines.length })
                : t('{on}/{total} 在线', { on: onlineCount, total: machines.length })}
            </span>
          {/if}
        </div>
      </div>
      <HubDevices
        devices={machines}
        {data}
        now={status.now}
        {stale}
        reading={!!data && displayedRange !== range}
        choose={(id) => openDevice(id, 'home')}
      />
    </section>
  {/if}
{/snippet}

{#snippet liveHeadline()}
  {#if status}
    <HubLive
      {reader}
      {status}
      events={reader.events}
      part="plot"
      {stale}
      onselect={(id) => openDevice(id, 'live')}
      onadmin={becomeAdmin}
      {admin}
    />
  {/if}
{/snippet}

{#snippet liveActivity()}
  {#if status}
    <HubLive
      {reader}
      {status}
      events={reader.events}
      part="list"
      {stale}
      onselect={(id) => openDevice(id, 'live')}
    />
  {/if}
{/snippet}

{#snippet deviceNow()}
  {#if status && selected}
    <HubDeviceNow
      {reader}
      {status}
      device={selected}
      {stale}
    />
  {/if}
{/snippet}

{#snippet deviceActivity()}
  {#if showDeviceActivity}
    {@const ordered = deviceEvents.slice().reverse()}
    {@const shownEvents = eventsExpanded ? ordered : ordered.slice(0, 2)}
    <div class="device-events">
      <div class="device-events-head">
        <h2>{t('最近动态')}</h2>
      </div>
      <div class="device-events-card">
        <div class="device-events-list">
          {#each shownEvents as e (e.seq)}
            <div class="device-event">
              <span class="device-event-text">
                <i class="ev-dot {e.kind}" aria-hidden="true"></i>
                <span>
                  {t(({ online: '上线', offline: '离线', working: '开始工作', idle: '空闲' })[e.kind])}
                  {#if e.tools.length} · {e.tools.map(toolName).join(' · ')}{/if}
                </span>
              </span>
              <time class="num" datetime={new Date(e.t * 1000).toISOString()}>
                {new Date(e.t * 1000).toLocaleTimeString(language.current)}
              </time>
            </div>
          {:else}
            <p class="quiet-empty">{t('一有动静就会出现在这里')}</p>
          {/each}
        </div>
        {#if ordered.length > 2}
          <MoreButton class="events-toggle" kind="events" total={ordered.length} open={eventsExpanded}
            onclick={() => (eventsExpanded = !eventsExpanded)} />
        {/if}
      </div>
    </div>
  {/if}
{/snippet}

{#snippet footer()}
  <span>
    {#if reader.fetching && (route !== 'device' || !!selected)}
      {t('正在获取最新数据…')}
    {:else if status}
      {t('更新时间')} · {new Date(status.now * 1000).toLocaleTimeString(language.current)}
    {/if}
  </span>
  {#if status && hasHubToken()}
    <button type="button" onclick={() => resetAuth('')}>{t('退出登录')}</button>
  {/if}
{/snippet}

<main class="hub" class:night={panel.dark}>
  {#if reader.auth !== null}
    <div class="login-backdrop">
      <form class="login" onsubmit={(e) => { e.preventDefault(); if (password.trim()) resetAuth(password.trim()); }}>
        <div class="login-brand">
          <span><AppIcon size={32} />Starmeter Hub</span>
          <div class="login-brand-actions">
            <a
              class="login-github"
              href={PROJECT_URL}
              target="_blank"
              rel="noopener noreferrer"
              referrerpolicy="no-referrer"
              aria-label={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
              title={t('在 GitHub 上查看 Starmeter（新窗口打开）')}
            >
              <GitHubMark size={16} />
            </a>
            <select aria-label={t('切换语言')} value={language.current} onchange={(e) => lang(e.currentTarget.value)}>
              {#each Object.entries(NAMES) as [key, name]}<option value={key}>{name}</option>{/each}
            </select>
          </div>
        </div>
        <h1>{t('输入访问密码')}</h1>
        <p>{t('此 Hub 开启了访问密码，请输入部署时设置的访问密码（不是上报 Key）。')}</p>
        <input aria-label={t('输入访问密码')} type="password" bind:value={password} autocomplete="current-password" required />
        <button>{t('登录')}</button>
        {#if reader.auth}<p class="login-error" role="alert">{t(reader.auth)}</p>{/if}
      </form>
    </div>
  {:else if sharing && shareDashboard && snap}
    <div class="share-box">
      <SharePage
        dashboard={shareDashboard}
        project={snap.project ?? { name: 'Starmeter', url: PROJECT_URL }}
        {rangeOptions}
        showDeviceName={route === 'device'}
        onrange={(action) => setActiveRange(action[1])}
        onback={() => (sharing = false)}
        onheight={() => {}}
      />
    </div>
  {:else}
    <PhoneStage
      data={data ?? waiting}
      {rangeOptions}
      entries={hubEntries}
      material={snap?.appearance ?? 'frosted'}
      grouping={group}
      reading={!!data && displayedRange !== range}
      regrouping={!!data?.grouping && data.grouping !== group}
      sections={route === 'live'
        ? {
            hubBar: {
              nav: hubNav,
              statusText: hubStatusText,
              admin,
              adminRemembered,
              onleaveadmin: leaveAdmin,
              statusTone: hubStatusTone,
              canShare,
              sharing: shareFromLive,
              showCollapsedBanner: !!status,
              onlanguage: lang,
              onhome: () => goTab('home'),
            },
            top: !status || !!notice || !!hubUpdate || reader.livePaused ? topBanner : undefined,
            headline: status ? liveHeadline : undefined,
            activity: status ? liveActivity : undefined,
            footer,
            route: stageRoute,
            restoreScroll,
            working: working > 0,
            statistics: false,
            stack: true,
            stale,
          }
        : route === 'device'
          ? {
              hubBar: {
                nav: hubNav,
                statusText: hubStatusText,
                admin,
                adminRemembered,
                onleaveadmin: leaveAdmin,
                statusTone: hubStatusTone,
                canShare,
                sharing: shareFromLive,
                showCollapsedBanner: !!status,
                onlanguage: lang,
                onhome: () => goTab('home'),
              },
              top: !status || !!notice || !!hubUpdate || !selected || showStatsTrouble || reader.livePaused ? topBanner : undefined,
              deviceHeader: status && selected ? deviceHeader : undefined,
              headline: isDeviceLive && status && selected ? deviceNow : undefined,
              deviceActivity: showDeviceActivity ? deviceActivity : undefined,
              footer,
              route: stageRoute,
              restoreScroll: false,
              working: working > 0,
              statistics: isDeviceStats && !!status && !!selected && (!!data || selected.lastUsage <= 0),
              statsTitle: t('这台设备的用量'),
              plansTitle: t('这台设备的订阅与服务'),
              latestTitle: t('最新状态'),
              emptyUsage: emptyDeviceUsage,
              emptyUsageOnly: isDeviceStats && deviceUsageEmpty,
              hideRanges: selected ? selected.lastUsage <= 0 : false,
              stale,
            }
          : {
              hubBar: {
                nav: hubNav,
                statusText: hubStatusText,
                admin,
                adminRemembered,
                onleaveadmin: leaveAdmin,
                statusTone: hubStatusTone,
                canShare,
                sharing: shareFromLive,
                showCollapsedBanner: !!status,
                onlanguage: lang,
                onhome: () => goTab('home'),
              },
              top: !homeReady || !!notice || !!hubUpdate || showStatsTrouble ? topBanner : undefined,
              fleet: homeReady ? fleet : undefined,
              exhaustedAlerts: exhaustedAlerts.length ? exhaustedAlerts : undefined,
              latestTitle: t('最新状态'),
              footer,
              route: stageRoute,
              restoreScroll,
              working: working > 0,
              statistics: homeReady && showHomeUsage && !!data,
              scopeLabel: homeScopeLabel,
              stale,
            }}
      onrange={(action) => setActiveRange(action[1])}
      ongroup={(key) => setActiveGroup(key)}
      onview={() => {}}
      onshare={beginShare}
    />
  {/if}

  {#if confirmRemove && selected}
    <div class="confirm-backdrop" role="presentation" onclick={(e) => { if (e.target === e.currentTarget && !removing) confirmRemove = false; }}>
      <div class="confirm-card" role="dialog" aria-modal="true" aria-labelledby="remove-device-title">
        <h2 id="remove-device-title">{t('移除设备')}</h2>
        <p>
          {#if selected.online}
            {t('这台设备在线，移除后下次心跳会重新出现。先在那台电脑上断开 Hub，或运行 starmeter agent leave，再移除。')}
          {:else}
            {t('从 Hub 移除“{name}”？它的用量记录会一起删除。', { name: displayName })}
          {/if}
        </p>
        <div class="confirm-actions">
          <button type="button" class="btn-cancel" bind:this={confirmCancelBtn} disabled={removing} onclick={() => (confirmRemove = false)}>
            {t('取消')}
          </button>
          <button type="button" class="btn-danger" disabled={removing} onclick={confirmDeleteDevice}>
            {selected.online ? t('仍然移除') : t('移除设备')}
          </button>
        </div>
      </div>
    </div>
  {/if}
</main>

<style>
  .hub {
    position: fixed;
    inset: 0;
    color-scheme: light;
    background: radial-gradient(ellipse at 86% 25%, #d7ebf2, transparent 62%), linear-gradient(#dce3ff, #f7f6ff);
    color: #17264e;
  }
  /* The page scrolls the screen itself (PhoneStage.svelte, flow): at the top of the page, the screen's size. */
  :global(:root.page-scroll) .hub { position: absolute; }
  .hub.night {
    color-scheme: dark;
    background: linear-gradient(var(--night-top), var(--night-low));
    color: #eff4ff;
  }
  nav {
    display: inline-flex;
    align-items: center;
    height: 32px;
    box-sizing: border-box;
    gap: 2px;
    padding: 3px;
    border-radius: 100px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    flex: none;
  }
  nav button, .back { color: var(--ink-2); font: inherit; cursor: pointer; }
  nav button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 26px;
    border-radius: 100px;
    padding: 0 11px;
    font-size: 12px;
    line-height: 1;
    white-space: nowrap;
    transition: background-color 0.2s, color 0.2s;
  }
  nav button[aria-pressed='true'] {
    background: var(--pill);
    box-shadow: 0 1px 6px var(--pill-glow);
    color: var(--ink);
    font-weight: 600;
  }
  :global(.sketch) nav button[aria-pressed='true'] { box-shadow: inset 0 0 0 1.4px var(--coral); }
  .health, .fleet-head, .fleet-title, .fleet-pill, .back { display: flex; align-items: center; }
  .health { gap: 6px; color: var(--ink-2); font-size: 12px; white-space: nowrap; }
  .health i, .fleet-pill i { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .fleet-pill i.on { background: var(--good); box-shadow: 0 0 8px color-mix(in srgb, var(--good) 55%, transparent); }
  .fleet-pill i.working { animation: hub-pulse 2s ease-in-out infinite; }
  @keyframes hub-pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 65%, transparent); }
    50% { box-shadow: 0 0 0 5px transparent; }
  }
  .health.bad { color: var(--warn); }
  .health.bad i { background: var(--warn); box-shadow: none; }
  .hub :global(:focus-visible:not([tabindex='-1'])) { outline: 2px solid var(--star); outline-offset: 2px; }
  .hub :global([tabindex='-1']:focus),
  .hub :global([tabindex='-1']:focus-visible) { outline: none; }

  .hub-notice {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 16px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--good) 45%, var(--glass-edge)), var(--lift);
    font-size: 13px;
    color: var(--ink);
  }
  .live-paused { width: 100%; justify-content: center; border: none; font: inherit; font-size: 13px; color: var(--ink); cursor: pointer; }
  .hub-update { box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--orange) 45%, var(--glass-edge)), var(--lift); }
  .hub-update a { margin-left: 6px; color: var(--star); font-weight: 600; text-decoration: none; }
  .hub-update a:hover { text-decoration: underline; }
  .notice-close {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    color: var(--ink-2);
    font-size: 16px;
    line-height: 1;
    cursor: pointer;
  }
  .notice-close:hover { background: var(--glass-strong); color: var(--ink); }

  .selected-top, .missing-bar { display: flex; flex-direction: column; gap: 12px; min-width: 0; flex: 1; }
  .fleet { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .fleet-head { justify-content: space-between; flex-wrap: wrap; gap: 8px 12px; min-height: 30px; margin: 0 2px; }
  .fleet-title { gap: 10px; flex-wrap: wrap; }
  .fleet-head h2 { margin: 0; font-size: 17px; font-weight: 600; letter-spacing: -0.01em; color: var(--ink); }
  :global(.desk) .fleet-head h2 { font-size: 18px; font-weight: 650; letter-spacing: -0.01em; }
  .fleet-pill {
    gap: 6px;
    padding: 3px 10px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12px;
    font-weight: 500;
    color: var(--ink-2);
  }
  .fleet-pill.active { color: var(--ink); }
  .back {
    gap: 4px;
    padding: 5px 12px 5px 8px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12.5px;
    font-weight: 500;
    color: var(--ink);
    width: fit-content;
    transition: background-color 0.2s;
  }
  .back:hover { background: var(--glass-strong); }
  .unavailable {
    padding: 18px 20px;
    margin: 0;
    box-sizing: border-box;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    border-radius: 20px;
  }
  .problem { margin: 0; font-size: 13px; color: var(--warn); }

  .device-events { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .device-events-head { display: flex; align-items: center; justify-content: space-between; margin: 0 2px; }
  .device-events-head h2 { margin: 0; font-size: 17px; font-weight: 600; letter-spacing: -0.01em; color: var(--ink); }
  :global(.desk) .device-events-head h2 { font-size: 18px; font-weight: 650; letter-spacing: -0.01em; }
  .device-events-card {
    display: flex;
    flex-direction: column;
    padding: 10px 18px;
    border-radius: 22px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    min-width: 0;
  }
  .device-events-list { display: flex; flex-direction: column; }
  .device-event {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px 14px;
    padding: 9px 0;
    font-size: 13px;
    color: var(--ink);
  }
  .device-event + .device-event { border-top: 1px solid var(--line-faint); }
  .device-event-text { display: inline-flex; align-items: center; gap: 8px; min-width: 0; overflow-wrap: anywhere; }
  .ev-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .ev-dot.online { background: var(--good); }
  .ev-dot.working { background: var(--star); }
  .ev-dot.offline { background: var(--warn); }
  .device-event time { font-size: 12px; color: var(--ink-3); white-space: nowrap; }
  .quiet-empty { margin: 0; padding: 8px 0; font-size: 13px; color: var(--ink-3); }
  .device-events-card :global(.events-toggle) { margin-block: 4px; }

  .confirm-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: grid;
    place-items: center;
    padding: max(20px, env(safe-area-inset-top)) max(20px, env(safe-area-inset-right)) max(20px, env(safe-area-inset-bottom)) max(20px, env(safe-area-inset-left));
  }
  /* Faded out toward the top, the browser's bars keeping their colour: as the detail sheet's (BAR-DIM-3). */
  .confirm-backdrop::before {
    content: '';
    position: absolute;
    inset: 0;
    background: rgba(5, 10, 30, 0.56);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    -webkit-mask-image: var(--top-fade);
    mask-image: var(--top-fade);
  }
  .confirm-card {
    position: relative;
    width: min(400px, 100%);
    box-sizing: border-box;
    padding: 22px 22px 18px;
    border-radius: 22px;
    background: light-dark(rgba(255, 255, 255, 0.96), rgba(18, 30, 72, 0.96));
    box-shadow: inset 0 0 0 0.5px light-dark(rgba(14, 29, 76, 0.14), rgba(255, 255, 255, 0.16)), 0 24px 60px rgba(0, 0, 0, 0.42);
    color: light-dark(#17264e, #eff4ff);
  }
  .confirm-card h2 { margin: 0 0 10px; font-size: 17px; font-weight: 650; }
  .confirm-card p { margin: 0 0 18px; font-size: 13.5px; line-height: 1.55; opacity: 0.85; }
  .confirm-actions { display: flex; justify-content: flex-end; gap: 10px; }
  .confirm-actions button {
    padding: 8px 16px;
    border-radius: 999px;
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    transition: opacity 0.15s, background-color 0.15s;
  }
  .confirm-actions button:disabled { opacity: 0.5; cursor: default; }
  .btn-cancel {
    color: inherit;
    background: light-dark(rgba(14, 29, 76, 0.08), rgba(255, 255, 255, 0.1));
  }
  .btn-cancel:hover:not(:disabled) { background: light-dark(rgba(14, 29, 76, 0.14), rgba(255, 255, 255, 0.16)); }
  .btn-danger {
    color: #fff;
    background: #d9480f;
  }
  .btn-danger:hover:not(:disabled) { filter: brightness(1.08); }

  .share-box {
    position: absolute;
    inset: clamp(12px, 3vw, 32px) max(16px, calc((100% - 980px) / 2));
    overflow: hidden;
    background: light-dark(#f9faff, #182b52);
    border-radius: 22px;
    box-shadow: 0 12px 40px #111a3819;
  }
  .share-box :global(.sheet) {
    min-height: clamp(320px, calc(100dvh - 150px), 790px);
    grid-template-columns: minmax(0, 1fr) clamp(168px, 20vw, 232px);
    align-items: start;
  }
  .share-box :global(.sheet > .stage) { align-self: stretch; }

  .login-backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    padding: max(20px, env(safe-area-inset-top)) max(20px, env(safe-area-inset-right)) max(20px, env(safe-area-inset-bottom)) max(20px, env(safe-area-inset-left));
    background:
      radial-gradient(ellipse at 20% 10%, rgba(79, 114, 214, 0.28), transparent 55%),
      radial-gradient(ellipse at 85% 90%, rgba(92, 130, 232, 0.22), transparent 55%),
      linear-gradient(180deg, #1a2d64 0%, #0d1942 46%, #050a24 100%);
  }
  .login {
    padding: 28px 26px;
    width: min(380px, 100%);
    box-sizing: border-box;
    background: rgba(255, 255, 255, 0.065);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    border-radius: 24px;
    box-shadow: inset 0 0 0 0.5px rgba(255, 255, 255, 0.14), 0 24px 60px rgba(0, 0, 0, 0.45);
    color: rgba(240, 244, 255, 0.96);
  }
  .login-brand span { display: flex; gap: 10px; align-items: center; }
  .login-brand { display: flex; align-items: center; justify-content: space-between; gap: 10px; font: 650 18px var(--rounded); }
  .login-brand-actions { display: inline-flex; align-items: center; gap: 8px; flex: none; }
  .login-github {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: rgba(240, 244, 255, 0.78);
    text-decoration: none;
    transition: background-color 0.2s, color 0.2s;
    flex: none;
  }
  .login-github:hover { background: rgba(255, 255, 255, 0.12); color: rgba(240, 244, 255, 0.98); }
  .login-github:focus-visible { outline: 2px solid var(--star); outline-offset: 2px; }
  .login-brand select {
    padding: 3px 8px;
    border-radius: 8px;
    border: 0.5px solid rgba(255, 255, 255, 0.18);
    background: rgba(255, 255, 255, 0.08);
    color: inherit;
    font-size: 12px;
  }
  .login h1 { font-size: 20px; margin: 18px 0 6px; }
  .login p { font-size: 13.5px; color: rgba(214, 222, 255, 0.72); margin: 0 0 16px; line-height: 1.5; }
  .login input {
    width: 100%;
    box-sizing: border-box;
    border: 1px solid rgba(214, 222, 255, 0.24);
    border-radius: 12px;
    padding: 10px 12px;
    color: inherit;
    background: rgba(5, 10, 36, 0.45);
    font-size: 14px;
  }
  .login input:focus { outline: 2px solid rgb(165, 180, 252); outline-offset: 1px; border-color: transparent; }
  .login button {
    display: block;
    width: 100%;
    margin-top: 14px;
    padding: 10px 14px;
    background: linear-gradient(135deg, #5668e6, #4352c4);
    border-radius: 12px;
    color: #fff;
    font-weight: 600;
    font-size: 14px;
    cursor: pointer;
  }
  .login button:hover { filter: brightness(1.08); }
  .login-error { margin-top: 12px !important; margin-bottom: 0 !important; color: rgb(255, 178, 92) !important; }

  :global(.foot) span, :global(.foot) button { font-size: 12px; color: var(--ink-2); }
  :global(.foot) button { margin-left: 12px; text-decoration: underline; cursor: pointer; }

  @media (max-width: 580px) {
    .share-box { inset: 0; border-radius: 0; }
    .share-box :global(.sheet) { grid-template-columns: minmax(0, 1fr); min-height: 0; }
    .share-box :global(.sheet > .stage) { height: clamp(220px, 43dvh, 370px); }
    nav button { padding: 0 9px; }
  }
</style>
