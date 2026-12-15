import { expect, test, type Page } from '@playwright/test';
import demo from '../ui/fixtures/default.json' with { type: 'json' };
import { cutWords } from './textFits';

type MockDevice = {
  id: string;
  name: string;
  os: string;
  arch: string;
  version: string;
  online: boolean;
  lastSeen: number;
  lastUsage: number;
  state: string;
  runningSessions: number;
  activeTools: string[];
  outputRate: number;
  next: number;
  live: 'on' | 'starting' | 'standby' | 'off' | 'unsupported';
  liveReason?: string;
  onlineGen?: number;
  onlineSince?: number;
  offlineAt?: number;
  clockSkew?: number;
  today?: { day: string; tokens: number; outputTokens: number; requests: number; costUsd?: number };
  fresh?: boolean;
};

type MockPoint = {
  t: number;
  at?: number;
  sampleAt?: number;
  coarse?: boolean;
  gen?: number;
  preSession?: boolean;
  device: string;
  rate: number;
  tools: Record<string, number>;
  output?: number;
  outputs?: Record<string, number>;
};

type MockEvent = {
  seq: number;
  t: number;
  device: string;
  name: string;
  kind: 'online' | 'offline' | 'working' | 'idle';
  tools: string[];
};

async function hub(page: Page, options?: {
  devices?: (now: number, todayDay: string) => MockDevice[];
  points?: (now: number, deviceFilter: string | null, since: number, clientEpoch: string | null) => MockPoint[];
  events?: (now: number) => MockEvent[];
  dashboardOverride?: (params: URLSearchParams) => Record<string, unknown>;
  entriesOverride?: (params: URLSearchParams) => unknown[] | undefined;
}) {
  const state = {
    version: 1,
    interval: 2,
    heartbeat: 10,
    live: false,
    working: false,
    down: false,
    password: false,
    canDelete: false,
    /** The Hub's upload key: it also signs a browser in on a Hub with a password, as the real one does. */
    agentKey: 'agent-key',
    /** Only the one-off check of a key (a status read without watch) goes unanswered: the live page keeps reading. */
    checkDown: false,
    deleteFails: false,
    hubVersion: undefined as string | undefined,
    deviceCount: 3,
    seq: 1,
    epoch: 'boot-1',
    statsTag: 'window-1',
    calls: [] as URLSearchParams[],
    snapshots: [] as { range: string | null; group: string | null; device: string | null; etag: string | null }[],
    deletes: [] as string[],
    deletedIds: new Set<string>(),
    customPoints: null as MockPoint[] | null,
    customEvents: null as MockEvent[] | null,
  };

  // WebKit's request interceptor rejects all 3xx fulfill calls. Restore 304 at fetch boundary.
  await page.addInitScript(() => {
    const orig = window.fetch.bind(window);
    window.fetch = async (...args) => {
      const response = await orig(...args);
      return response.headers.has('x-fixture-not-modified')
        ? new Response(null, { status: 304, headers: response.headers })
        : response;
    };
  });

  await page.route('**/api/v1/**', async (route) => {
    const url = new URL(route.request().url());
    const headers = route.request().headers();
    if (state.password && headers['x-starmeter-token'] !== 'test-password' && headers['x-starmeter-token'] !== state.agentKey) {
      return route.fulfill({ status: 401, body: '{}' });
    }
    if (route.request().method() === 'DELETE' && url.pathname.includes('/devices/')) {
      const id = decodeURIComponent(url.pathname.split('/devices/')[1] ?? '');
      state.deletes.push(id);
      if (state.deleteFails) return route.fulfill({ status: 403, body: '{}' });
      state.deletedIds.add(id);
      state.version++;
      return route.fulfill({ status: 200, json: { ok: true } });
    }
    if (url.pathname.endsWith('/status')) {
      state.calls.push(url.searchParams);
      if (state.down) return route.fulfill({ status: 503, body: '{}' });
      if (state.checkDown && url.searchParams.get('watch') === '0') return route.fulfill({ status: 503, body: '{}' });
      const now = Date.now() / 1000;
      const dt = new Date(now * 1000);
      const todayDay = `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`;
      const baseDevices: MockDevice[] = options?.devices
        ? options.devices(now, todayDay)
        : Array.from({ length: state.deviceCount }, (_, i) => ['Desktop', 'Legacy', 'Server'][i] ?? `Device ${i + 1}`).map((name, i) => ({
            id: name,
            name,
            os: i === 0 ? 'macos' : 'linux',
            arch: i === 0 ? 'aarch64' : 'x86_64',
            version: i === 1 ? '6.0.35' : '6.0.42',
            online: true,
            lastSeen: now,
            lastUsage: now,
            state: state.working ? 'working' : 'idle',
            runningSessions: state.working ? 1 : 0,
            activeTools: state.working ? ['claude'] : [],
            outputRate: state.working ? 42 : 0,
            next: state.live ? 2 : 10,
            today: { day: todayDay, tokens: 123456, outputTokens: 1200, costUsd: 1.42, requests: 14 },
            live: i === 1 ? 'unsupported' : state.interval === 0 ? 'off' : state.live ? 'on' : 'starting',
            liveReason: i === 1 ? undefined : state.interval === 0 ? 'hub_disabled' : undefined,
          }));
      const devices = baseDevices.filter((d) => !state.deletedIds.has(d.id));
      const watch = url.searchParams.get('watch') === '1';
      const devFilter = url.searchParams.get('device');
      const since = Number(url.searchParams.get('since') ?? 0);
      const clientEpoch = url.searchParams.get('epoch');
      const effectiveSince = clientEpoch && state.epoch && clientEpoch !== state.epoch ? 0 : since;
      let points: MockPoint[] = [];
      let events: MockEvent[] = [];
      if (watch) {
        const rawPoints = state.customPoints
          ?? (options?.points
            ? options.points(now, devFilter, effectiveSince, clientEpoch)
            : effectiveSince === 0 && state.live
              ? [
                  { t: now - 4, device: 'Desktop', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
                  { t: now - 2, device: 'Desktop', rate: 200, tools: { claude: 200 }, output: 1400, outputs: { claude: 1400 } },
                ]
              : []);
        points = rawPoints.filter((p) => !state.deletedIds.has(p.device) && (!devFilter || p.device === devFilter));
        const rawEvents = state.customEvents
          ?? (options?.events
            ? options.events(now)
            : effectiveSince === 0
              ? [{ seq: 1, t: now - 3, device: 'Desktop', name: 'Desktop', kind: 'working', tools: ['claude'] }]
              : []);
        events = rawEvents.filter((e) => !state.deletedIds.has(e.device) && (!devFilter || e.device === devFilter));
      }
      return route.fulfill({
        json: {
          now,
          today: todayDay,
          devices,
          heartbeat: state.heartbeat,
          liveInterval: state.interval,
          usageVersion: state.version,
          hubBoot: state.epoch,
          statsTag: state.statsTag,
          ...(watch ? { samples: { epoch: state.epoch, seq: state.seq, points }, events } : {}),
          hubCanDelete: state.canDelete || headers['x-starmeter-token'] === state.agentKey,
          hubAuthProtected: state.password,
          ...(state.hubVersion ? { hubVersion: state.hubVersion } : {}),
        },
      });
    }
    if (url.pathname.endsWith('/snapshot')) {
      const etag = `"${state.epoch}-${state.version}-${state.statsTag}-${url.searchParams.get('device') ?? 'all'}-${url.searchParams.get('range') ?? 'today'}-${url.searchParams.get('group') ?? 'tool'}"`;
      state.snapshots.push({
        range: url.searchParams.get('range'),
        group: url.searchParams.get('group'),
        device: url.searchParams.get('device'),
        etag: headers['if-none-match'] ?? null,
      });
      if (headers['if-none-match'] === etag) {
        return route.fulfill({ status: 200, headers: { etag, 'x-fixture-not-modified': '1' }, body: '' });
      }
      const devScope = url.searchParams.get('device') ?? 'all';
      const reqRange = url.searchParams.get('range') ?? 'today';
      const RANGE_LABELS: Record<string, string> = {
        today: '今天',
        yesterday: '昨天',
        '24h': '近 24 小时',
        '7d': '近 7 天',
        '30d': '近 30 天',
        week: '本周',
        month: '本月',
        all: '全部',
      };
      const now = Date.now() / 1000;
      const dt = new Date(now * 1000);
      const todayDay = `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`;
      const defaultDevices: MockDevice[] = Array.from({ length: state.deviceCount }, (_, i) => ['Desktop', 'Legacy', 'Server'][i] ?? `Device ${i + 1}`).map((name, i) => ({
        id: name,
        name,
        os: i === 0 ? 'macos' : 'linux',
        arch: i === 0 ? 'aarch64' : 'x86_64',
        version: i === 1 ? '6.0.35' : '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now,
        state: state.working ? 'working' : 'idle',
        runningSessions: state.working ? 1 : 0,
        activeTools: state.working ? ['claude'] : [],
        outputRate: state.working ? 42 : 0,
        next: state.live ? 2 : 10,
        today: { day: todayDay, tokens: 123456, outputTokens: 1200, costUsd: 1.42, requests: 14 },
        live: i === 1 ? 'unsupported' : state.interval === 0 ? 'off' : state.live ? 'on' : 'starting',
        liveReason: i === 1 ? undefined : state.interval === 0 ? 'hub_disabled' : undefined,
      }));
      const curDevices = (options?.devices ? options.devices(now, todayDay) : defaultDevices).filter((d) => !state.deletedIds.has(d.id));
      const matched = curDevices.find((d) => d.id === devScope);
      const noUsage = state.deviceCount === 0 ? { providers: [], cards: [], deviceList: [] } : {};
      const deviceList = curDevices.length
        ? curDevices.map((d) => ({
            id: d.id,
            name: d.name,
            online: d.online,
            fresh: d.fresh ?? true,
            tokens: d.today?.tokens ?? 0,
            requests: d.today?.requests ?? 0,
            costUsd: d.today?.costUsd ?? null,
            todayHours: Array.from({ length: 24 }, (_, h) => (h === 10 ? 1000 : 0)),
          }))
        : undefined;
      return route.fulfill({
        headers: { etag },
        json: {
          ...demo.snapshot,
          entries: options?.entriesOverride ? (options.entriesOverride(url.searchParams) ?? demo.snapshot.entries) : demo.snapshot.entries,
          theme: 'dark',
          appearance: 'frosted',
          dashboard: {
            ...demo.dashboards.today,
            usageVersion: state.version,
            hubBoot: state.epoch,
            statsTag: state.statsTag,
            fetchedAt: now,
            rangeLabel: RANGE_LABELS[reqRange] ?? demo.dashboards.today.rangeLabel,
            ...noUsage,
            ...(deviceList ? { deviceList } : {}),
            ...(matched ? { deviceName: matched.name } : {}),
            ...(options?.dashboardOverride ? options.dashboardOverride(url.searchParams) : {}),
            rangeKey: reqRange,
            grouping: url.searchParams.get('group') ?? 'tool',
            deviceScope: devScope,
          },
        },
      });
    }
    return route.fulfill({ status: 404 });
  });

  await page.route((url) => url.pathname === '/', async (route) => {
    const res = await route.fetch();
    await route.fulfill({
      response: res,
      body: (await res.text()).replace('<head>', '<head><meta name="starmeter-hub" content="1">'),
    });
  });

  return state;
}

test('an upload between the initial reads and a restart with the same counter both refresh statistics', async ({ page }) => {
  const h = await hub(page);
  h.version = 2;
  // The snapshot was generated just before the status read observed the upload.
  await page.route('**/api/v1/snapshot**', route => route.fulfill({
    headers: { etag: '"before-upload"' },
    json: { ...demo.snapshot, dashboard: { ...demo.dashboards.today, usageVersion: 1, hubBoot: h.epoch } },
  }), { times: 1 });
  await page.clock.install();
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row')).toHaveCount(3);
  await page.clock.fastForward(5500);
  await expect.poll(() => h.snapshots.length).toBe(1);
  await expect.poll(() => h.calls.length).toBe(2);
  await page.clock.fastForward(5500);
  await expect.poll(() => h.calls.length).toBe(3);
  expect(h.snapshots.length).toBe(1);
  h.epoch = 'boot-2';
  await page.clock.fastForward(5500);
  await expect.poll(() => h.snapshots.length).toBe(2);
});

test('a device-local midnight invalidates cached figures even without a new report', async ({ page }) => {
  const h = await hub(page);
  await page.clock.install();
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row')).toHaveCount(3);
  expect(h.snapshots).toHaveLength(1);
  h.statsTag = 'window-2';
  await page.clock.fastForward(5500);
  await expect.poll(() => h.snapshots.length).toBe(2);
  await page.clock.fastForward(5500);
  await expect.poll(() => h.calls.length).toBe(3);
  expect(h.snapshots).toHaveLength(2);
});

test('switching periods requests uncached figures immediately and reuses verified figures on return', async ({ page }) => {
  const h = await hub(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  const current = page.locator('.hub-totals .hero-label .range');
  await expect(current).toHaveText('今天');
  const select = (name: string) => page.locator('.hub-totals .ranges').getByRole('radio', { name, exact: true }).click();
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/api/v1/status**', async route => { await wait; await route.fallback(); }, { times: 1 });
  try {
    await select('近 7 天');
    await expect.poll(() => h.snapshots.at(-1)?.range, { timeout: 2500 }).toBe('7d');
  } finally {
    release();
  }
  await expect(current).toHaveText('近 7 天');
  await select('今天');
  await expect(current).toHaveText('今天');
  await expect.poll(() => h.calls.length).toBeGreaterThanOrEqual(3);
  await select('近 7 天');
  await expect(current).toHaveText('近 7 天');
  expect(h.snapshots.map(s => s.range)).toEqual(['today', '7d']);
  h.version++;
  await select('今天');
  await expect.poll(() => h.snapshots.length).toBe(3);
  expect(h.snapshots[2].range).toBe('today');
});

test('the overview keeps filters after a round trip through Live and a reload', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  const week = page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true });
  const models = page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true });
  await week.click();
  await models.click();
  await expect.poll(() => h.snapshots.at(-1)?.group).toBe('model');
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page).toHaveURL(/view=live/);
  await page.reload();
  await page.locator('.hub-nav button').first().click();
  await expect(week).toHaveAttribute('aria-checked', 'true');
  await expect(models).toHaveAttribute('aria-checked', 'true');
});

test('two-layer / three-page navigation, purity rules, scroll restore, polling cadence, and background pause', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  h.working = true;
  await page.clock.install();
  await page.setViewportSize({ width: 390, height: 640 });
  await page.goto('/#l=zh');

  // 1. Home page (`#`): NO device filter chips beside 统计, NO selected highlight on device rows.
  // Mobile Overview cards prioritize name/status/speed + period figures (`HUB-UX-02`), leaving chip/OS to Device Detail.
  await expect(page.locator('.device-row .dev-name')).toHaveText(['Desktop', 'Legacy', 'Server']);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.locator('.device-row.selected')).toHaveCount(0);
  // The overview says no 此刻: a device's speed is on 实时 (用户：主页的设备那里此刻可以不展示).
  await expect(page.locator('.device-row').first()).not.toContainText('Token/s');
  await expect(page.locator('.device-row').first()).toContainText('今天');
  await expect(page.locator('.device-row').first()).toHaveAttribute('href', '#device=Desktop');
  expect(h.calls[0].get('watch')).toBe('0');
  expect(h.calls[0].get('fresh')).toBe('1');
  expect(h.calls[0].has('device')).toBe(false);
  await expect.poll(() => h.snapshots.length).toBe(1);
  expect(h.snapshots[0].device).toBeNull();
  expect(await page.title()).toBe('Starmeter Hub');

  // Scroll Home down while keeping the 3rd device row visible, then click it -> `#device=Server` at scroll 0.
  await page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('.stage .scroll')!;
    el.scrollTop = 140;
  });
  const savedHomeScroll = await page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop);
  expect(savedHomeScroll).toBeGreaterThan(100);

  await page.locator('.device-row').nth(2).click();
  await expect(page).toHaveURL(/#l=zh&device=Server$|#device=Server/);
  expect(await page.title()).toBe('Server · Starmeter Hub');
  await expect(page.locator('.device-header h1')).toContainText('Server');
  await expect(page.locator('.device-header .meta-line')).toContainText('x64');
  await expect(page.locator('.device-header .back-btn')).toContainText('总览');
  // The device's own card, nothing like the overview's top (用户：主页和进入单个设备有点高度一致，会让人confuse): a glyph
  // for what it is, its state's pill, its particulars under their names.
  await expect(page.locator('.device-header .device-card .glyph')).toBeVisible();
  await expect(page.locator('.device-header .state-pill')).toHaveText(/在线|工作中/);
  expect(await page.locator('.device-header .facts dt').allTextContents()).toEqual(['系统', '版本', '上次同步']);
  // Device page purity: NO 查看实时, NO 查看统计, NO fleet list, NO device chips, top bar says Hub 已连接 (not X/Y 在线).
  await expect(page.locator('.device-row')).toHaveCount(0);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.getByText('查看设备实时状态')).toHaveCount(0);
  await expect(page.getByText('查看统计')).toHaveCount(0);
  await expect(page.locator('header.bar .mode-badge')).toHaveAttribute('aria-label', 'Hub 已连接');
  // Device stats page (entered from Overview) shows 用量, 这台设备的订阅 / API 服务, and Share button — NO live curve!
  await expect(page.locator('.now-section')).toHaveCount(0);
  await expect(page.locator('.hub-device-activity')).toHaveCount(0);
  await expect(page.locator('.stats-title')).toHaveText('这台设备的用量');
  await expect(page.locator('.services-band .group-head').first()).toContainText('这台设备的订阅');
  await expect(page.locator('.share-btn')).toBeVisible();
  // Device stats page stays on watch=0 (no live stream) and fetches device snapshot.
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('0');
  await expect.poll(() => h.snapshots.some((s) => s.device === 'Server')).toBe(true);
  expect(await page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop)).toBe(0);

  // Return via ‹ 总览 -> restores Home scroll position!
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.device-row')).toHaveCount(3);
  await expect(page.locator('.device-card')).toHaveCount(0);
  await expect(page.locator('.stats-title')).toHaveText('统计');
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('0');
  await expect.poll(() => page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop))
    .toBeGreaterThanOrEqual(savedHomeScroll - 20);

  // 2. Navigate to Fleet Live (`#view=live`): purity rules (no cost, no cumulative tokens, no peak/avg, no share, no range picker, no snapshot request).
  const snapCountBeforeLive = h.snapshots.length;
  await page.locator('nav button').nth(1).click();
  await expect(page).toHaveURL(/view=live/);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  expect(h.calls.at(-1)?.has('device')).toBe(false);
  await expect(page.locator('.plot h2')).toHaveText('全部设备实时输出');
  // 分享 in its place as on every page, reading nothing until pressed (用户：这实时页的分享按钮怎么又被吃了？).
  await expect(page.locator('.share-btn')).toHaveCount(1);
  await expect(page.locator('.ranges')).toHaveCount(0);
  await expect(page.getByText('今日估算')).toHaveCount(0);
  await expect(page.getByText('今日 Token')).toHaveCount(0);
  await expect(page.getByText('5 分钟峰值')).toHaveCount(0);
  await expect(page.getByText('5 分钟均值')).toHaveCount(0);
  await expect(page.getByText('查看统计')).toHaveCount(0);
  // UX-28: Fleet live legend includes only online live-capable devices (Desktop & Server), NOT Legacy (`unsupported`).
  const legendText = await page.locator('.plot .legend').innerText();
  expect(legendText).toContain('Desktop');
  expect(legendText).toContain('Server');
  expect(legendText).not.toContain('Legacy');
  await page.clock.runFor(4500);
  expect(h.snapshots.length).toBe(snapCountBeforeLive);

  // Click device from Fleet Live -> `#device=Desktop&from=live`: pure single-device Live view (curve + activity, NO stats/plans/snapshot)!
  const liveDesktopRow = page.locator('.details .list a.device-row', { hasText: 'Desktop' });
  await expect(liveDesktopRow).toHaveAttribute('href', '#device=Desktop&from=live');
  await liveDesktopRow.click();
  await expect(page).toHaveURL(/device=Desktop/);
  await expect(page).toHaveURL(/from=live/);
  await expect(page.locator('.device-header .back-btn')).toContainText('实时');
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
  await expect(page.locator('.hub-totals')).toHaveCount(0);
  await expect(page.locator('.stats')).toHaveCount(0);
  await expect(page.locator('.services-band')).toHaveCount(0);
  await expect(page.locator('.share-btn')).toHaveCount(1);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  expect(h.calls.at(-1)?.get('device')).toBe('Desktop');
  expect(h.snapshots.length).toBe(snapCountBeforeLive);
  await expect(page.locator('nav button').nth(1)).toHaveAttribute('aria-pressed', 'true');
  await page.locator('.device-header .back-btn').click();
  await expect(page).toHaveURL(/view=live/);
  await expect(page.locator('.plot h2')).toHaveText('全部设备实时输出');

  // Click an activity event row -> also opens `#device=Desktop&from=live`!
  await page.locator('.details .events button.event-btn').first().click();
  await expect(page).toHaveURL(/device=Desktop/);
  await expect(page).toHaveURL(/from=live/);
  await page.locator('.device-header .back-btn').click();
  await expect(page).toHaveURL(/view=live/);

  // Backgrounding tab pauses polling; returning triggers fresh=1.
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const callsWhileHidden = h.calls.length;
  await page.clock.runFor(6500);
  expect(h.calls.length).toBe(callsWhileHidden);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(() => h.calls.length).toBeGreaterThan(callsWhileHidden);
  expect(h.calls.at(-1)?.get('fresh')).toBe('1');
});

test('all 11 device page states render accurately', async ({ page }) => {
  const scenario = { mode: 'working' };
  const h = await hub(page, {
    devices: (now, todayDay) => {
      const base = (overrides: Partial<MockDevice>): MockDevice => ({
        id: 'dev-1',
        name: 'MacBook Pro',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 30,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude', 'codex'],
        outputRate: 180,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 80_000, outputTokens: 2000, requests: 10, costUsd: 0.9 },
        fresh: true,
        ...overrides,
      });
      switch (scenario.mode) {
        case 'working':
          return [base({})];
        case 'idle':
          return [base({ state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0 })];
        case 'offline':
          return [base({ online: false, state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, live: 'off', lastSeen: now - 7200 })];
        case 'starting':
          return [base({ live: 'starting' })];
        case 'legacy':
          return [base({ version: '6.0.30', live: 'unsupported', outputRate: 75 })];
        case 'swiftbar':
          return [base({ live: 'unsupported', liveReason: 'swiftbar', outputRate: 0, state: 'idle', runningSessions: 0, activeTools: [] })];
        case 'off':
          return [base({ live: 'off', liveReason: 'disabled', outputRate: 0, state: 'idle', runningSessions: 0, activeTools: [] })];
        case 'hub-off':
          return [base({ live: 'off', liveReason: 'hub_disabled', outputRate: 0 })];
        case 'never-uploaded':
          return [base({ lastUsage: 0, state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0 })];
        case 'stale':
          return [base({ online: false, live: 'off', lastSeen: now - 5 * 86400, lastUsage: now - 5 * 86400, fresh: false, state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0 })];
        case 'empty-range':
          return [base({ state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0 })];
        case 'dup':
          return [
            base({ id: 'dev-1', name: 'MacBook (a1b2c3)' }),
            base({ id: 'dev-2', name: 'MacBook (d4e5f6)' }),
          ];
        default:
          return [base({})];
      }
    },
    dashboardOverride: () => (
      scenario.mode === 'never-uploaded' || scenario.mode === 'stale' || scenario.mode === 'empty-range'
        ? { providers: [], cards: [] }
        : {}
    ),
  });

  // 1. Working + live on (single-device Live view `#device=dev-1&from=live`)
  await page.goto('/#l=zh&device=dev-1&from=live');
  await expect(page.locator('.device-header .status-line')).toContainText('正在用 Claude · ChatGPT · 2 个会话');
  await expect(page.locator('.now-section canvas')).toBeVisible();
  await expect(page.locator('.now-section .cadence')).toContainText('实时 · 每 2 秒');
  await expect(page.locator('.hub-totals')).toHaveCount(0);

  // 2. Idle + live on
  scenario.mode = 'idle';
  await page.goto('/#l=zh&device=dev-1&from=live');
  await page.reload();
  await expect(page.locator('.device-header .state-pill')).toHaveText('在线');
  await expect(page.locator('.device-header .status-line')).toHaveText('空闲');
  await expect(page.locator('.now-section canvas')).toBeVisible();

  // 3. Offline: NO chart
  scenario.mode = 'offline';
  await page.reload();
  await expect(page.locator('.device-header .state-pill')).toHaveText('离线');
  await expect(page.locator('.device-header .status-line')).toContainText('上次在线');
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('上次在线');

  // 4. Starting: NO chart, shows 正在连线…
  scenario.mode = 'starting';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('正在连线…');

  // 5. Legacy (unsupported): NO chart, does NOT repeat status sentence (HUB-DISP-3), shows reason + heartbeat cadence
  scenario.mode = 'legacy';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('版本较旧，不支持实时');
  await expect(page.locator('.now-section .primary-state')).not.toContainText('正在用');
  await expect(page.locator('.now-section .sub-state')).toContainText('状态每 10 秒更新');
  await expect(page.locator('.now-section .hb-rate')).toContainText('75 Token/s');

  // 6. SwiftBar: NO chart, SwiftBar cadence text (HUB-DISP-3)
  scenario.mode = 'swiftbar';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('SwiftBar 版不支持实时');
  await expect(page.locator('.now-section .sub-state')).toContainText('状态随 SwiftBar 刷新上报，几分钟一次');

  // 7. Device live off: NO chart
  scenario.mode = 'off';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('这台设备关闭了实时');
  await expect(page.locator('.now-section .sub-state')).toContainText('状态每 10 秒更新');

  // 8. Hub live disabled (`liveInterval = 0`): hides 实时 tab, redirects `#view=live` to `#` and `#device=dev-1&from=live` to stats-only `#device=dev-1`
  scenario.mode = 'hub-off';
  h.interval = 0;
  await page.goto('/#l=zh&view=live');
  await expect(page).not.toHaveURL(/view=live/);
  await expect(page.locator('nav button')).toHaveCount(1);
  await page.goto('/#l=zh&device=dev-1&from=live');
  await expect(page).not.toHaveURL(/from=live/);
  await expect(page.locator('.now-section')).toHaveCount(0);
  await expect(page.locator('.stats-title')).toHaveText('这台设备的用量');

  // 9. Never uploaded (`lastUsage = 0`, UX-25 & HUB-NAV-5: reason directly under 用量, no empty figures/trend/ranges/share)
  h.interval = 2;
  scenario.mode = 'never-uploaded';
  await page.goto('/#l=zh&device=dev-1');
  await expect(page.locator('.device-header .meta-line')).toContainText('还没上传过用量');
  await expect(page.locator('.stats .usage-empty-card')).toContainText('这台设备还没上传过用量');
  await expect(page.locator('.stats .hero-words')).toHaveCount(0);
  await expect(page.locator('.stats .figures')).toHaveCount(0);
  await expect(page.locator('.stats .trend')).toHaveCount(0);
  await expect(page.locator('.stats .ranges')).toHaveCount(0);
  await expect(page.locator('.share-btn')).toHaveCount(0);
  await expect(page.locator('footer.foot')).not.toContainText('正在获取最新数据…');

  // 10. Stale (`fresh = false`, 5 days old) & Empty range (`这台设备在今天没有调用`): HUB-NAV-5 keeps range pills, hides empty KPIs/trend/share
  scenario.mode = 'stale';
  await page.reload();
  await expect(page.locator('.stats .usage-empty-card')).toContainText('这台设备 5 天前最后同步，今天的数据未计入');
  await expect(page.locator('.stats .hero-words')).toHaveCount(0);
  await expect(page.locator('.stats .figures')).toHaveCount(0);
  await expect(page.locator('.stats .trend')).toHaveCount(0);
  await expect(page.locator('.stats .ranges')).toBeVisible();
  await expect(page.locator('.share-btn')).toHaveCount(0);

  scenario.mode = 'empty-range';
  await page.reload();
  await expect(page.locator('.stats .usage-empty-card')).toContainText('这台设备在今天没有调用');
  await expect(page.locator('.stats .hero-words')).toHaveCount(0);
  await expect(page.locator('.stats .figures')).toHaveCount(0);
  await expect(page.locator('.stats .trend')).toHaveCount(0);
  await expect(page.locator('.share-btn')).toHaveCount(0);

  // 11. Duplicate device name disambiguation + Missing device (`#device=ghost`)
  scenario.mode = 'dup';
  await page.goto('/#l=zh&device=dev-1');
  await expect(page.locator('.device-header h1')).toContainText('MacBook (a1b2c3)');

  await page.goto('/#l=zh&device=ghost');
  await expect(page.locator('.missing-bar .unavailable')).toContainText('找不到这台设备，可能已被移除');
  await expect(page.locator('.missing-bar .back')).toBeVisible();
  await expect(page.locator('.now-section')).toHaveCount(0);
  await expect(page.locator('.stats')).toHaveCount(0);
  await expect(page.locator('.share-btn')).toHaveCount(0);
});

test('the live pages share as the others do, the bar the same on every page: 实时 shares every device\'s usage, a device\'s live page that device\'s, read only once 分享 is pressed (用户：这实时页的分享按钮怎么又被吃了？)', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row').first()).toBeVisible();
  const share = page.locator('header.bar .share-btn');
  const places = () => page.evaluate(() => [...document.querySelectorAll<HTMLElement>('header.bar nav, header.bar .share-btn, header.bar .hub-icon-btn')]
    .map((b) => Math.round(b.getBoundingClientRect().left)));
  const onOverview = await places();
  await page.locator('nav button').nth(1).click();
  await expect(page.locator('.plot h2')).toHaveText('全部设备实时输出');
  // No gap and nothing moved: the same buttons where they are on the overview.
  await expect(page.locator('header.bar .share-slot')).toHaveCount(0);
  expect(await places()).toEqual(onOverview);
  const before = h.snapshots.length;
  await page.waitForTimeout(2500);
  expect(h.snapshots.length).toBe(before);
  // Pressed: the overview's figures, every device's, shared; back, the live page again.
  await share.click();
  await expect(page.locator('.share-page img')).toBeVisible();
  expect(h.snapshots.at(-1)?.device ?? null).toBeNull();
  await expect(page.locator('.share-page .sheet')).not.toHaveAttribute('data-device', /./);
  await page.locator('.share-page .back button').click();
  await expect(page.locator('.plot h2')).toHaveText('全部设备实时输出');
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  // A device's live page shares that device.
  await page.locator('.details .list a.device-row', { hasText: 'Desktop' }).click();
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
  await share.click();
  await expect(page.locator('.share-page .sheet')).toHaveAttribute('data-device', 'Desktop');
  expect(h.snapshots.at(-1)?.device).toBe('Desktop');
  await page.locator('.share-page .back button').click();
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
  await expect.poll(() => h.calls.at(-1)?.get('device')).toBe('Desktop');
});

test('Hub curve shares LiveFeed math with PhoneLive, handles legacy total-only devices, and obeys 5s speed rule (HUB-CURVE-1)', async ({ page }) => {
  await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'legacy-total',
        name: 'OldNode',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.40',
        online: true,
        lastSeen: now,
        lastUsage: now,
        state: 'working',
        runningSessions: 1,
        activeTools: [],
        outputRate: 150,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 20_000, outputTokens: 1500, requests: 2, costUsd: 0.2 },
      },
    ],
    points: (now) => [
      // Legacy device emits aggregate `output` without per-tool `outputs`.
      { t: now - 4, device: 'legacy-total', rate: 0, tools: {}, output: 1000 },
      { t: now - 2, device: 'legacy-total', rate: 200, tools: {}, output: 1400 },
    ],
  });

  await page.goto('/#l=zh&device=legacy-total&from=live');
  await expect(page.locator('.now-section canvas')).toBeVisible();
  // Legacy device without `outputs` draws total curve only and NO fake tool legend!
  await expect(page.locator('.now-section .legend')).toHaveCount(0);
  await expect(page.locator('.now-section canvas')).toHaveAttribute('data-lines', '0');

  // Mathematical parity test: identical reading sequence fed to PhoneLive path (`LiveFeed.add`) and Hub path (`LiveFeed.addParts`)
  // produces identical `smoothRates` on the exact same time grid, plus 5s drop and midnight rollover safety.
  const parity = await page.evaluate(async () => {
    const { LiveFeed } = await import('/src/lib/live.ts');
    const t0 = 1_760_000_000_000;
    const feedPhone = new LiveFeed();
    const feedHub = new LiveFeed();
    feedPhone.intervalMs = 2000;
    feedHub.intervalMs = 2000;

    const seq = [
      { dt: 0, claude: 100, codex: 50 },
      { dt: 2000, claude: 500, codex: 50 },
      { dt: 4000, claude: 900, codex: 250 },
      { dt: 6000, claude: 1300, codex: 450 },
      { dt: 8000, claude: 1300, codex: 450 },
    ];
    for (const step of seq) {
      const at = t0 + step.dt;
      feedPhone.add({
        date: '2026-12-05',
        rangeKey: 'today',
        rangeLabel: '今天',
        chartUnit: '小时',
        chartSpan: '00:00–12:00',
        dates: ['12:00'],
        providers: [
          { id: 'claude', name: 'Claude', available: true, summaryIncluded: true, tokens: step.claude * 5, output: step.claude, requests: 1, cost: 0.01, unpriced: 0, cache: null, models: [], history: [] },
          { id: 'codex', name: 'ChatGPT', available: true, summaryIncluded: true, tokens: step.codex * 5, output: step.codex, requests: 1, cost: 0.01, unpriced: 0, cache: null, models: [], history: [] },
        ],
      } as never, at);
      feedHub.addParts(
        at,
        new Map([
          ['claude', { tokens: step.claude, output: step.claude, cost: 0 }],
          ['codex', { tokens: step.codex, output: step.codex, cost: 0 }],
        ]),
        { perSource: true },
      );
    }

    const grid = Array.from({ length: 16 }, (_, i) => t0 + i * 1000);
    const phoneSmooth = feedPhone.smoothRates(grid);
    const hubSmooth = feedHub.smoothRates(grid);
    const maxDiff = Math.max(...phoneSmooth.map((v, i) => Math.abs(v - hubSmooth[i])));

    // After 6s of no output past the last increment at t0 + 6000, rate returns to 0.
    const afterSixSecs = feedHub.rate(t0 + 12_000) ?? -1;

    // Midnight rollover (cumulative output drops 1300 -> 10) must NOT create a spike, and subsequent output works normally.
    feedHub.addParts(t0 + 13_000, new Map([['claude', { tokens: 10, output: 10, cost: 0 }]]), { perSource: true });
    const afterMidnight = feedHub.rate(t0 + 13_500) ?? -1;
    feedHub.addParts(t0 + 15_000, new Map([['claude', { tokens: 230, output: 230, cost: 0 }]]), { perSource: true });
    const afterNextDayOutput = feedHub.rate(t0 + 15_500) ?? -1;

    return { maxDiff, phonePeak: Math.max(...phoneSmooth), afterMidnight, afterSixSecs, afterNextDayOutput };
  });

  expect(parity.maxDiff).toBeLessThan(1e-9);
  expect(parity.phonePeak).toBeGreaterThan(200);
  expect(parity.afterSixSecs).toBe(0);
  expect(parity.afterMidnight).toBe(0);
  expect(parity.afterNextDayOutput).toBeCloseTo(220 / 5.5, 1);
});

test('leaving a device while removal is pending never takes the next page away', async ({ page }) => {
  const h = await hub(page);
  h.canDelete = true;
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  await page.route('**/api/v1/devices/Desktop', async route => {
    await pending;
    await route.fallback();
  });
  await page.goto('/#l=zh');
  await page.locator('.device-row').first().click();
  await page.locator('.more-btn').click();
  await page.getByRole('menuitem', { name: '移除设备' }).click();
  await page.locator('.confirm-card .btn-danger').click();
  await page.goBack();
  await page.locator('.device-row').nth(1).click();
  await expect(page.locator('.device-header h1')).toContainText('Legacy');
  finish();
  await expect(page.locator('.hub-notice')).toContainText('已移除 Desktop');
  await expect(page.locator('.device-header h1')).toContainText('Legacy');
  expect(h.deletes).toEqual(['Desktop']);
});

test('switcher uses replaceState keeping range/group, legacy hash redirects, language stays on page, and admin remove confirms online vs offline', async ({ page }) => {
  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'mac-online',
        name: 'MacOnline',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now,
        state: 'working',
        runningSessions: 0,
        activeTools: ['claude'],
        outputRate: 50,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 50_000, outputTokens: 1000, requests: 5, costUsd: 0.5 },
      },
      {
        id: 'linux-off',
        name: 'LinuxOffline',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: false,
        lastSeen: now - 35 * 86400,
        lastUsage: now - 35 * 86400,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'off',
        today: { day: todayDay, tokens: 0, outputTokens: 0, requests: 0, costUsd: 0 },
      },
    ],
  });
  h.canDelete = true;

  // Legacy URL `#view=live&device=mac-online` redirects via replaceState to `#device=mac-online&from=live` (pure live view).
  await page.goto('/#l=en&view=live&device=mac-online');
  await expect(page).toHaveURL(/device=mac-online/);
  await expect(page).toHaveURL(/from=live/);
  await expect(page).not.toHaveURL(/view=live/);
  await expect(page.locator('.now-section')).toBeVisible();
  await expect(page.locator('.stats')).toHaveCount(0);
  // UX-29: runningSessions === 0 omits "0 sessions" cleanly!
  await expect(page.locator('.device-header .status-line')).toHaveText('Using Claude');
  await expect(page.locator('.device-header .meta-line')).toContainText('Apple silicon');

  // On Device Stats page (`#device=mac-online`), switch range to Last 7 days and group to Model, then switch device via dropdown: range & group persist, replaceState used.
  await page.goto('/#l=en&device=mac-online');
  await page.locator('.stage .ranges').getByRole('radio', { name: 'Last 7 days', exact: true }).click();
  await page.locator('.stage .tabs').getByRole('radio', { name: 'Model', exact: true }).click();
  await expect(page.locator('.stage .ranges').getByRole('radio', { name: 'Last 7 days', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stage .tabs').getByRole('radio', { name: 'Model', exact: true })).toHaveAttribute('aria-checked', 'true');

  const historyLenBefore = await page.evaluate(() => history.length);
  await page.locator('.switcher-btn').click();
  await page.locator('.menu [role="option"]', { hasText: 'LinuxOffline' }).click();
  await expect(page).toHaveURL(/device=linux-off/);
  expect(await page.evaluate(() => history.length)).toBe(historyLenBefore);
  await expect(page.locator('.stage .ranges').getByRole('radio', { name: 'Last 7 days', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stage .tabs').getByRole('radio', { name: 'Model', exact: true })).toHaveAttribute('aria-checked', 'true');

  // Language switch stays on the exact same device page!
  await page.locator('header.bar .look-btn').click();
  await page.locator('.lang-choices .look-choice', { hasText: '简体中文' }).click();
  await expect(page).toHaveURL(/device=linux-off/);
  await expect(page).toHaveURL(/l=zh/);
  await expect(page.locator('.stats-title')).toHaveText('这台设备的用量');
  await page.keyboard.press('Escape');

  // Admin remove on ONLINE device shows online warning & 仍然移除.
  await page.locator('.switcher-btn').click();
  await page.locator('.menu [role="option"]', { hasText: 'MacOnline' }).click();
  await page.locator('.more-btn').click();
  await page.getByRole('menuitem', { name: '移除设备' }).click();
  await expect(page.locator('.confirm-card')).toContainText('这台设备在线，移除后下次心跳会重新出现');
  await expect(page.locator('.confirm-card .btn-danger')).toHaveText('仍然移除');
  await page.locator('.confirm-card .btn-cancel').click();
  await expect(page.locator('.confirm-card')).toHaveCount(0);

  // Admin remove failure on OFFLINE device shows inline error; retry success navigates back & shows 已移除 notice!
  await page.locator('.switcher-btn').click();
  await page.locator('.menu [role="option"]', { hasText: 'LinuxOffline' }).click();
  await expect(page.locator('.device-header .warn-note')).toContainText('已离线超过 30 天');
  h.deleteFails = true;
  await page.locator('.more-btn').click();
  await page.getByRole('menuitem', { name: '移除设备' }).click();
  await expect(page.locator('.confirm-card')).toContainText('从 Hub 移除“LinuxOffline”？它的用量记录会一起删除。');
  await expect(page.locator('.confirm-card .btn-danger')).toHaveText('移除设备');
  await page.locator('.confirm-card .btn-danger').click();
  await expect(page.locator('.problem')).toContainText('删除设备失败');

  h.deleteFails = false;
  await page.locator('.more-btn').click();
  await page.getByRole('menuitem', { name: '移除设备' }).click();
  await page.locator('.confirm-card .btn-danger').click();
  expect(h.deletes).toContain('linux-off');
  await expect(page).toHaveURL(/#l=zh$/);
  await expect(page.locator('.hub-notice')).toContainText('已移除 LinuxOffline');
});

test('a live page left alone for ten minutes pauses the devices\' 实时, and a tap resumes it (UX-30)', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.clock.install();
  await page.goto('/#l=zh&view=live');
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  await expect(page.locator('.live-paused')).toHaveCount(0);
  await page.clock.fastForward(10 * 60_000 + 20_000);
  await expect(page.locator('.live-paused')).toHaveText('实时已暂停 · 点一下继续');
  await page.clock.runFor(6_000);
  expect(h.calls.at(-1)?.get('watch')).toBe('0');
  // A tap, without the pointer moving first (a finger's): the banner itself resumes it.
  await page.locator('.live-paused').dispatchEvent('click');
  await expect(page.locator('.live-paused')).toHaveCount(0);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  // Someone looking and moving the pointer is there too: the pointer alone resumes it.
  await page.clock.fastForward(10 * 60_000 + 20_000);
  await expect(page.locator('.live-paused')).toBeVisible();
  await page.mouse.move(40, 300);
  await page.mouse.move(60, 320);
  await expect(page.locator('.live-paused')).toHaveCount(0);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
});

test('a live page in a tab holding the upload key never pauses, and the key put in while paused goes on at once (UX-30)', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.clock.install();
  await page.goto('/#l=zh&view=live&admin=agent-key');
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  await page.clock.fastForward(25 * 60_000);
  await page.clock.runFor(6_000);
  await expect(page.locator('.live-paused')).toHaveCount(0);
  expect(h.calls.at(-1)?.get('watch')).toBe('1');
  // A visitor's tab paused, then given the key on a device's ⋯: 实时 goes on without a tap.
  await page.evaluate(() => sessionStorage.clear());
  await page.goto('about:blank');
  const before = h.calls.length;
  await page.goto('/#l=zh&view=live');
  await expect.poll(() => h.calls.length > before && h.calls.at(-1)?.get('watch') === '1').toBe(true);
  await page.clock.fastForward(10 * 60_000 + 20_000);
  await expect(page.locator('.live-paused')).toBeVisible();
  await page.evaluate(() => sessionStorage.setItem('starmeter.hub.admin', 'agent-key'));
  await page.clock.runFor(6_000);
  await expect(page.locator('.live-paused')).toHaveCount(0);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
});

test('管理模式 is marked only in a tab holding the key, beside the Hub\'s state on a wide bar or under a narrow one, and leaves on a click; a visitor is told when 实时 pauses and types the key that keeps it on right there', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&view=live');
  // A visitor's tab: no mark; under the live chart, when it pauses and the key that keeps it on, typed right there
  // (用户：既然是在这里的说明，那就允许在这一页添加key吧).
  const note = page.locator('.live-note');
  await expect(note).toContainText('10 分钟没有操作，实时会暂停，点一下就继续');
  await expect(page.locator('.admin-chip, .hub-admin-bar')).toHaveCount(0);
  const opener = note.getByRole('button', { name: '填上报 Key，保持开启' });
  await opener.click();
  const key = note.locator('input[type="password"]');
  await expect(key).toBeFocused();
  await expect(note.locator('.key-hint')).toContainText('网络访问 → 多设备');
  await key.fill('wrong-key');
  await note.getByRole('button', { name: '保持开启' }).click();
  await expect(note.getByRole('alert')).toContainText('这个 Key 不对');
  expect(await page.evaluate(() => sessionStorage.getItem('starmeter.hub.admin'))).toBeNull();
  await key.press('Escape');
  await expect(note.locator('.key-form')).toHaveCount(0);
  await expect(opener).toBeFocused();
  // The right key: 管理模式 at once, and the note says so instead (进入管理模式之后，这个提示也要跟着变一下).
  await opener.click();
  await key.fill('agent-key');
  await key.press('Enter');
  const chip = page.locator('header.bar .admin-chip');
  await expect(chip).toContainText('管理模式');
  await expect(page.locator('.live-note.admin')).toHaveText('管理模式：实时一直开着，不会暂停');
  await expect(page.locator('.key-form, .note-action')).toHaveCount(0);
  expect(await page.evaluate(() => sessionStorage.getItem('starmeter.hub.admin'))).toBe('agent-key');
  // Not ticked: for this tab only, nothing left on the device.
  expect(await page.evaluate(() => localStorage.getItem('starmeter.hub.admin'))).toBeNull();
  // Beside the Hub's state, the bar still one line.
  const mids = await page.locator('header.bar .hub-bar-right > *').evaluateAll((all) => [...new Set(all.map((one) => { const b = one.getBoundingClientRect(); return Math.round(b.top + b.height / 2); }))]);
  expect(mids).toHaveLength(1);
  await page.getByRole('button', { name: '退出管理模式' }).click();
  await expect(chip).toHaveCount(0);
  await expect(note).toContainText('10 分钟没有操作');
  await expect(opener).toBeVisible();
  // Ticked (用户：上报key可以记住吗？…加上，默认不勾): remembered on this device, a new tab is in 管理模式 at once,
  // and leaving admin mode forgets it there too.
  await opener.click();
  const remember = note.getByRole('checkbox', { name: '在这台设备上记住' });
  await expect(remember).not.toBeChecked();
  await expect(note.locator('.key-hint')).toContainText('关掉就忘掉');
  await remember.check();
  await expect(note.locator('.key-hint')).toContainText('公用电脑上别勾');
  await key.fill('agent-key');
  await key.press('Enter');
  await expect(chip).toContainText('管理模式');
  await expect(chip).toHaveAttribute('title', /记在这台设备上/);
  expect(await page.evaluate(() => localStorage.getItem('starmeter.hub.admin'))).toBe('agent-key');
  await page.evaluate(() => sessionStorage.clear());
  await page.goto('about:blank');
  await page.goto('/#l=zh&view=live');
  await expect(chip).toContainText('管理模式');
  await expect(page.locator('.live-note.admin')).toBeVisible();
  await page.getByRole('button', { name: '退出管理模式' }).click();
  await expect(chip).toHaveCount(0);
  expect(await page.evaluate(() => [sessionStorage.getItem('starmeter.hub.admin'), localStorage.getItem('starmeter.hub.admin')])).toEqual([null, null]);
  await page.reload();
  await expect(note).toContainText('10 分钟没有操作');
  await expect(chip).toHaveCount(0);
  expect(await page.evaluate(() => sessionStorage.getItem('starmeter.hub.admin'))).toBeNull();
  // A phone's bar has no room for it: a line under the bar, with its own way out.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('about:blank');
  await page.goto('/#l=zh&device=Desktop&admin=agent-key');
  const strip = page.locator('.hub-admin-bar');
  await expect(strip).toContainText('管理模式');
  await expect(page.locator('header.bar .admin-chip')).toHaveCount(0);
  await strip.getByRole('button', { name: '退出管理' }).click();
  await expect(strip).toHaveCount(0);
  await page.locator('.more-btn').click();
  await expect(page.getByRole('menuitem', { name: '移除设备' })).toHaveCount(0);
});

test('an upload key is kept only once the Hub takes it, and never locks the board: a wrong one leaves nothing, a changed one is dropped for the password, 退出登录 and another tab leaving admin mode forget it, an unreachable Hub is not a wrong key (R16-01, R16-02, R16-06, R16-07)', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  h.password = true;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&view=live&token=test-password');
  const note = page.locator('.live-note');
  await expect(note).toContainText('10 分钟没有操作');
  const stored = () => page.evaluate(() => [sessionStorage.getItem('starmeter.hub.admin'), localStorage.getItem('starmeter.hub.admin')]);
  // A wrong key, ticked: while it is checked nothing is stored, and the board keeps its password (no login gate).
  await page.evaluate(() => {
    const seen: (string | null)[] = [];
    (window as unknown as { adminSeen: typeof seen }).adminSeen = seen;
    const look = () => { seen.push(sessionStorage.getItem('starmeter.hub.admin') ?? localStorage.getItem('starmeter.hub.admin')); requestAnimationFrame(look); };
    requestAnimationFrame(look);
  });
  await note.getByRole('button', { name: '填上报 Key，保持开启' }).click();
  await note.getByRole('checkbox', { name: '在这台设备上记住' }).check();
  await note.locator('input[type="password"]').fill('wrong-key');
  await note.getByRole('button', { name: '保持开启' }).click();
  await expect(note.getByRole('alert')).toContainText('这个 Key 不对');
  await page.waitForTimeout(2500);
  expect(await page.evaluate(() => (window as unknown as { adminSeen: (string | null)[] }).adminSeen.filter(Boolean))).toEqual([]);
  expect(await stored()).toEqual([null, null]);
  await expect(page.locator('.login')).toHaveCount(0);
  // The Hub unreachable: not called a wrong key.
  h.checkDown = true;
  await note.locator('input[type="password"]').fill('agent-key');
  await note.getByRole('button', { name: '保持开启' }).click();
  await expect(note.getByRole('alert')).toContainText('连不上 Hub');
  expect(await stored()).toEqual([null, null]);
  h.checkDown = false;
  // The right key, ticked: kept in the tab and on the device.
  await note.getByRole('button', { name: '保持开启' }).click();
  const chip = page.locator('header.bar .admin-chip');
  await expect(chip).toContainText('管理模式');
  expect(await stored()).toEqual(['agent-key', 'agent-key']);
  // Another tab on the device takes the remembered key; leaving admin mode there forgets it in this tab too.
  const other = await page.context().newPage();
  const h2 = await hub(other);
  h2.live = true;
  h2.password = true;
  await other.setViewportSize({ width: 1440, height: 900 });
  await other.goto('/#l=zh&view=live');
  await expect(other.locator('header.bar .admin-chip')).toContainText('管理模式');
  await other.getByRole('button', { name: '退出管理模式' }).click();
  await expect(other.locator('header.bar .admin-chip')).toHaveCount(0);
  await expect(chip).toHaveCount(0);
  expect(await stored()).toEqual([null, null]);
  await other.close();
  // The Hub's upload key changed while this tab held the old one: dropped, and the board reads on with the password.
  await note.getByRole('button', { name: '填上报 Key，保持开启' }).click();
  await note.getByRole('checkbox', { name: '在这台设备上记住' }).check();
  await note.locator('input[type="password"]').fill('agent-key');
  await note.getByRole('button', { name: '保持开启' }).click();
  await expect(chip).toContainText('管理模式');
  h.agentKey = 'new-agent-key';
  await expect(chip).toHaveCount(0, { timeout: 10_000 });
  await expect(page.locator('.login')).toHaveCount(0);
  expect(await stored()).toEqual([null, null]);
  // 退出登录 forgets an admin's key with the password: signed out stays signed out, after a reload too.
  await note.getByRole('button', { name: '填上报 Key，保持开启' }).click();
  await note.getByRole('checkbox', { name: '在这台设备上记住' }).check();
  await note.locator('input[type="password"]').fill('new-agent-key');
  await note.getByRole('button', { name: '保持开启' }).click();
  await expect(chip).toContainText('管理模式');
  await page.getByRole('button', { name: '退出登录' }).click();
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
  expect(await stored()).toEqual([null, null]);
  await page.reload();
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
});

test('a tab that only read the remembered key leaves admin mode with the tab that left it, and a key check still on its way when the board is left keeps nothing and signs nothing back in (R17-05, R17-12)', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  h.password = true;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&view=live&token=test-password');
  const note = page.locator('.live-note');
  const chip = page.locator('header.bar .admin-chip');
  const stored = () => page.evaluate(() => [sessionStorage.getItem('starmeter.hub.admin'), localStorage.getItem('starmeter.hub.admin')]);
  const giveKey = async () => {
    await note.getByRole('button', { name: '填上报 Key，保持开启' }).click();
    await note.getByRole('checkbox', { name: '在这台设备上记住' }).check();
    await note.locator('input[type="password"]').fill('agent-key');
    await note.getByRole('button', { name: '保持开启' }).click();
  };
  // Remembered here, then read by a tab opened afterwards, which has no key of its own: leaving admin mode here takes
  // it from that tab as well.
  await giveKey();
  await expect(chip).toContainText('管理模式');
  const other = await page.context().newPage();
  const h2 = await hub(other);
  h2.live = true;
  h2.password = true;
  await other.setViewportSize({ width: 1440, height: 900 });
  await other.goto('/#l=zh&view=live');
  const otherChip = other.locator('header.bar .admin-chip');
  await expect(otherChip).toContainText('管理模式');
  await page.getByRole('button', { name: '退出管理模式' }).click();
  await expect(chip).toHaveCount(0);
  await expect(otherChip).toHaveCount(0);
  await other.close();
  // The key's check held on its way while 退出登录 is pressed: the yes that comes after keeps nothing.
  const held: (() => void)[] = [];
  await page.route('**/api/v1/status**', async (route) => {
    if (new URL(route.request().url()).searchParams.get('watch') === '0') await new Promise<void>((go) => held.push(go));
    await route.fallback();
  });
  await giveKey();
  await expect(note.getByRole('button', { name: '正在核对…' })).toBeVisible();
  await page.getByRole('button', { name: '退出登录' }).click();
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
  for (const go of held) go();
  await page.waitForTimeout(800);
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
  expect(await stored()).toEqual([null, null]);
});

test('a device on a newer Starmeter than the Hub: whoever manages it is told how to update it, a visitor is not, and closed it stays closed in that tab', async ({ page }) => {
  const h = await hub(page);
  h.hubVersion = '6.0.40';
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row').first()).toBeVisible();
  await expect(page.locator('.hub-update')).toHaveCount(0);
  await page.goto('about:blank');
  await page.goto('/#l=zh&admin=agent-key');
  const notice = page.locator('.hub-update');
  await expect(notice).toContainText('Hub 可更新到 6.0.42（现在 6.0.40）');
  await expect(notice.getByRole('link', { name: '怎么更新' })).toHaveAttribute('href', /docker\/hub\/README\.md#/);
  await notice.getByRole('button', { name: '关闭提示' }).click();
  await expect(notice).toHaveCount(0);
  await page.reload();
  await expect(page.locator('.device-row').first()).toBeVisible();
  await expect(page.locator('.hub-update')).toHaveCount(0);
  // The Hub up to date: nothing said.
  h.hubVersion = '6.0.42';
  await page.evaluate(() => sessionStorage.removeItem('starmeter.hubUpdateClosed'));
  await page.reload();
  await expect(page.locator('.device-row').first()).toBeVisible();
  await expect(page.locator('.hub-update')).toHaveCount(0);
});

test('a visitor puts the upload key in on a device page to manage devices; a key that can\'t leaves the page as it was (UX-10)', async ({ page }) => {
  await hub(page);
  await page.goto('/#l=zh&device=Desktop');
  await page.locator('.more-btn').click();
  await expect(page.getByRole('menuitem', { name: '移除设备' })).toHaveCount(0);
  const key = page.locator('#hub-admin-key');
  await expect(key).toBeFocused();
  await key.fill('wrong-key');
  await page.locator('.admin-form button[type="submit"]').click();
  await expect(page.locator('.admin-problem')).toHaveText('这个 Key 不能管理设备');
  expect(await page.evaluate(() => sessionStorage.getItem('starmeter.hub.admin'))).toBeNull();
  // The tick is a plain box, not dressed as the key's field, and ticking it says what it keeps (R16-04).
  const tick = page.getByRole('checkbox', { name: '在这台设备上记住' });
  expect(await tick.evaluate((box) => getComputedStyle(box).paddingLeft)).toBe('0px');
  await tick.check();
  await expect(page.locator('.admin-hint')).toContainText('公用电脑上别勾');
  // Put away, the menu keeps nothing typed in it.
  await key.press('Escape');
  await page.locator('.more-btn').click();
  await expect(key).toHaveValue('');
  await expect(tick).not.toBeChecked();
  await expect(page.locator('.admin-problem')).toHaveCount(0);
  await key.fill('agent-key');
  await key.press('Enter');
  await expect(page.getByRole('menuitem', { name: '移除设备' })).toBeVisible();
  // Kept for this tab only, never in the browser's lasting storage.
  expect(await page.evaluate(() => sessionStorage.getItem('starmeter.hub.admin'))).toBe('agent-key');
  expect(await page.evaluate(() => localStorage.getItem('starmeter.hub.token'))).toBeNull();
  // The desktop app's link hands it over in the address, taken out of it at once.
  await page.evaluate(() => sessionStorage.clear());
  await page.goto('about:blank');
  await page.goto('/#l=zh&device=Desktop&admin=agent-key');
  await expect(page).not.toHaveURL(/admin=/);
  await page.locator('.more-btn').click();
  await expect(page.getByRole('menuitem', { name: '移除设备' })).toBeVisible();
});

test('authentication gate, hash token stripping, and Hub unreachable dimming (UX-25)', async ({ page }) => {
  const h = await hub(page);
  h.password = true;
  await page.goto('/#l=en&device=Desktop&token=test-password');
  // Token is consumed and stripped from URL while keeping `l=en` and `device=Desktop`.
  await expect(page).not.toHaveURL(/token=/);
  await expect(page).toHaveURL(/device=Desktop/);
  await expect(page).toHaveURL(/l=en/);
  await expect(page.locator('.device-header h1')).toContainText('Desktop');

  // Sign out returns to login gate; wrong password shows error; right password logs back in.
  await page.getByRole('button', { name: 'Sign out' }).click();
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
  await page.locator('.login input[type="password"]').fill('wrong');
  await page.locator('.login button').click();
  await expect(page.locator('.login-error')).toBeVisible();
  await page.locator('.login input[type="password"]').fill('test-password');
  await page.locator('.login button').click();
  await expect(page.locator('.device-header h1')).toContainText('Desktop');

  // Hub becomes unreachable -> keeps old data dimmed, shows red status banner, stops claiming "Just now" or live pills.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.clock.install();
  await page.goto('/#l=en');
  await expect(page.locator('.device-row')).toHaveCount(3);
  h.down = true;
  await page.clock.runFor(5200);
  await expect(page.locator('header.bar .hub-health.bad')).toContainText('Hub unreachable');
  await expect(page.locator('.fleet-wrap.stale')).toBeVisible();
  await expect(page.getByText('Just now')).toHaveCount(0);
});


/** The totals on a computer's screen (用户：整体的排版布局也不高级): the heading and the ranges on one line, the ranges at
 *  its right end; under them the amount and the three figures as four tiles as wide and as tall as each other, the
 *  second's right edge on the page's gutter (the trend's right edge below). Returns what is off, empty when in place. */
async function totalsOff(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const off: string[] = [];
    const near = (a: number, b: number) => Math.abs(a - b) <= 1.5;
    const box = (s: string) => document.querySelector(s)?.getBoundingClientRect() ?? null;
    const head = box('.hub-totals .totals-head .stats-head');
    const ranges = box('.hub-totals .totals-head .ranges .pills');
    const row = box('.hub-totals .stat-row');
    const tiles = [document.querySelector('.hub-totals .stat-lead'), ...document.querySelectorAll('.hub-totals .stat-row .figure')]
      .filter(Boolean).map((e) => e!.getBoundingClientRect());
    if (!head || !row) return ['no totals head or tiles'];
    if (ranges) {
      if (!near((head.top + head.bottom) / 2, (ranges.top + ranges.bottom) / 2)) off.push('ranges not on the heading line');
      if (!near(ranges.right, row.right)) off.push('ranges not at the right end');
    }
    if (tiles.length !== 4) off.push(`${tiles.length} tiles`);
    tiles.forEach((t, i) => {
      if (!near(t.top, tiles[0].top) || !near(t.height, tiles[0].height)) off.push(`tile ${i} not on the row`);
      if (!near(t.width, tiles[0].width)) off.push(`tile ${i} not as wide`);
    });
    if (tiles.length === 4) {
      if (!near(tiles[0].left, row.left) || !near(tiles[3].right, row.right)) off.push('tiles not across the row');
      const trend = box('.stats-a.paired .trend');
      if (trend && !near(tiles[1].right, trend.right)) off.push('second tile off the gutter');
    }
    return off;
  });
}

/** The breakdown on a computer's screen, on the page's one pair of equal columns: the trend and the shares side by side
 *  and as tall as each other, `用量明细` under them, then the cards two to a row, each row as tall as its tallest card,
 *  every edge meeting the columns above (用户：东一块西一块的). Returns what is off, empty when all is in place. */
async function gridOff(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const off: string[] = [];
    const box = (el: Element | null) => el?.getBoundingClientRect() ?? null;
    const trend = box(document.querySelector('.stats-a .trend'));
    const shares = box(document.querySelector('.stats-a .shares'));
    const head = box(document.querySelector('.stats-b .details-head'));
    const cards = [...document.querySelectorAll('.stats-b .cards-grid > .card')].map((c) => c.getBoundingClientRect());
    if (!trend) return ['no trend'];
    const near = (a: number, b: number) => Math.abs(a - b) <= 1.5;
    if (shares) {
      if (!near(trend.top, shares.top) || !near(trend.bottom, shares.bottom)) off.push('trend and shares not one row');
      if (shares.left <= trend.right) off.push('shares not beside the trend');
    }
    if (head && head.top < trend.bottom) off.push('用量明细 not under the charts');
    const left = trend.left;
    const right = shares ? shares.right : trend.right;
    const mid = shares ? shares.left : null;
    cards.forEach((c, i) => {
      const col = i % 2;
      if (col === 0 && !near(c.left, left)) off.push(`card ${i} left edge off`);
      if (col === 1 && !near(c.right, right)) off.push(`card ${i} right edge off`);
      if (col === 1 && mid !== null && !near(c.left, mid)) off.push(`card ${i} not on the right column`);
      if (col === 1 && (!near(c.top, cards[i - 1].top) || !near(c.height, cards[i - 1].height))) off.push(`row ${i >> 1} uneven`);
    });
    return off;
  });
}

for (const width of [320, 390, 768, 1240, 1440]) {
  test(`three-page layout stays unclipped and balanced at width ${width}`, async ({ page }) => {
    const h = await hub(page);
    h.live = true;
    h.working = true;
    await page.setViewportSize({ width, height: 860 });

    for (const [langKey, look] of [
      ['zh', 'dark'],
      ['zh-Hant', 'light'],
      ['en', 'sketch'],
    ] as const) {
      await page.addInitScript((theme) => {
        localStorage.setItem('starmeter.stage.theme', theme);
      }, look);

      // Home page
      await page.goto(`/#l=${langKey}`);
      await expect(page.locator('.device-row')).toHaveCount(3);
      const homeOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(homeOverflow, `home overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      if (width >= 1000) {
        await expect.poll(() => gridOff(page)).toEqual([]);
        await expect(page.locator('.stats-b .shares')).toHaveCount(0);
      }

      // Live page
      await page.goto(`/#l=${langKey}&view=live`);
      await expect(page.locator('section.plot canvas')).toBeVisible();
      const liveOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(liveOverflow, `live overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      const plotBox = (await page.locator('section.plot').boundingBox())!;
      const listBox = (await page.locator('.details .list').boundingBox())!;
      const evBox = (await page.locator('.details .events').boundingBox())!;
      expect(listBox.y).toBeGreaterThanOrEqual(plotBox.y + plotBox.height - 2);
      expect(evBox.y).toBeGreaterThanOrEqual(listBox.y + listBox.height - 2);

      // Device stats page (`#device=Desktop`): stats-only, NO live curve
      await page.goto(`/#l=${langKey}&device=Desktop`);
      await expect(page.locator('.device-header h1')).toContainText('Desktop');
      await expect(page.locator('.now-section')).toHaveCount(0);
      await expect(page.locator('.hub-totals')).toBeVisible();
      const devOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(devOverflow, `device stats overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      if (width >= 1000) {
        await expect.poll(() => gridOff(page)).toEqual([]);
        await expect(page.locator('.stats-b .shares')).toHaveCount(0);
      }

      // Single-device live page (`#device=Desktop&from=live`): live curve + activity only, NO stats/plans
      await page.goto(`/#l=${langKey}&device=Desktop&from=live`);
      await expect(page.locator('.device-header h1')).toContainText('Desktop');
      await expect(page.locator('.now-section canvas')).toBeVisible();
      await expect(page.locator('.hub-totals')).toHaveCount(0);
      const devLiveOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(devLiveOverflow, `device live overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      // Only run all 3 themes on representative widths (390 & 1240) to keep CI fast while testing every width.
      if (width !== 390 && width !== 1240) break;
    }
  });
}

test('HUB-NAV-4: device share picture includes disambiguated deviceName while Home share picture stays unchanged', async ({ page }) => {
  await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-a',
        name: 'MacBook (a1b2c3)',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 90_000, outputTokens: 1500, requests: 8, costUsd: 1.1 },
      },
      {
        id: 'dev-b',
        name: 'MacBook (d4e5f6)',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 40_000, outputTokens: 500, requests: 4, costUsd: 0.4 },
      },
    ],
  });

  // Device page share sheet & poster include `MacBook (a1b2c3)`.
  await page.goto('/#l=zh&device=dev-a');
  await expect(page.locator('.device-header h1')).toContainText('MacBook (a1b2c3)');
  await page.locator('.share-btn').click();
  await expect(page.locator('.share-page .title')).toContainText('MacBook (a1b2c3)');
  await expect(page.locator('.share-page .sheet')).toHaveAttribute('data-device', 'MacBook (a1b2c3)');
  await expect(page.locator('.share-page img')).toBeVisible();

  // Verify poster model & rendered PNG difference between device share and Home (all-devices) share, plus HUB-NAV-6 knit fitting.
  const posterCheck = await page.evaluate(async () => {
    const { poster } = await import('/src/lib/sharePoster.ts');
    const { renderPicture } = await import('/src/lib/share.ts');
    const { fitKnitLabel } = await import('/src/lib/shareKnit.ts');
    const resAll = await fetch('/api/v1/snapshot?range=today&group=tool');
    const snapAll = await resAll.json();
    const resDev = await fetch('/api/v1/snapshot?range=today&group=tool&device=dev-a');
    const snapDev = await resDev.json();
    const pAll = await poster(snapAll.dashboard, '#fff');
    const pDev = await poster(snapDev.dashboard, '#fff');
    const proj = { name: 'Starmeter', url: 'https://github.com/timecatbit/starmeter' };
    const picAll = await renderPicture('card', snapAll.dashboard, proj, true, 3);
    const picDev = await renderPicture('card', snapDev.dashboard, proj, true, 3);
    const picKnit = await renderPicture('knit', snapDev.dashboard, proj, true, 3);
    const bytesEqual = !!picAll && !!picDev
      && picAll.png.length === picDev.png.length
      && picAll.png.every((b: number, i: number) => b === picDev.png[i]);
    // HUB-NAV-6: knit scarf label fits inside 102px mask width for long Chinese/English device names and plain English estimate.
    const probeCanvas = document.createElement('canvas');
    const pCtx = probeCanvas.getContext('2d')!;
    const maxW = 102;
    const cases = [
      { label: 'Desk · 已知 API 等值估算', dev: 'Desk' },
      { label: 'MacBook Pro · API 等值估算', dev: 'MacBook Pro' },
      { label: 'MacBook Pro (a1b2c3) · API-equivalent estimate', dev: 'MacBook Pro (a1b2c3)' },
      { label: 'API-equivalent estimate', dev: undefined },
    ].map((c) => {
      const fitted = fitKnitLabel(pCtx, c.label, c.dev, maxW);
      pCtx.font = fitted.font;
      return {
        text: fitted.text,
        width: pCtx.measureText(fitted.text).width,
        keepsDevice: !c.dev || fitted.text.includes(c.dev.slice(0, 10)),
      };
    });
    return {
      allLabel: pAll.costLabel,
      allDevice: pAll.deviceName ?? '',
      devLabel: pDev.costLabel,
      devDevice: pDev.deviceName ?? '',
      bytesEqual,
      knitRendered: !!picKnit && picKnit.png.length > 0,
      knitCases: cases,
    };
  });
  expect(posterCheck.allDevice).toBe('');
  expect(posterCheck.allLabel).not.toContain('MacBook');
  expect(posterCheck.devDevice).toBe('MacBook (a1b2c3)');
  expect(posterCheck.devLabel).toContain('MacBook (a1b2c3)');
  expect(posterCheck.bytesEqual).toBe(false);
  expect(posterCheck.knitRendered).toBe(true);
  for (const c of posterCheck.knitCases) {
    expect(c.width, `knit label width for "${c.text}"`).toBeLessThanOrEqual(102.5);
    expect(c.keepsDevice, `knit label keeps device in "${c.text}"`).toBe(true);
  }

  // Home share sheet stays unchanged (no device badge).
  await page.locator('.share-page .back button').click();
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.device-row')).toHaveCount(2);
  await page.locator('.share-btn').click();
  await expect(page.locator('.share-page .sheet')).toHaveAttribute('data-device', '');
  await expect(page.locator('.share-page .title')).not.toContainText('MacBook');
});

test('HUB-TEST-1: returning to Home before a slow device snapshot arrives restores the cached Home chart cleanly', async ({ page }) => {
  await hub(page);
  await page.goto('/#l=en');
  const chart = page.locator('.trend-chart .chart svg');
  await expect(chart).toBeVisible();

  const deviceRequest = page.waitForRequest((req) => {
    const url = new URL(req.url());
    return url.pathname === '/api/v1/snapshot' && url.searchParams.has('device');
  });
  let release!: () => void;
  const hold = new Promise<void>((r) => { release = r; });
  await page.route('**/api/v1/snapshot?**', async (route) => {
    if (!new URL(route.request().url()).searchParams.has('device')) return route.fallback();
    await hold;
    await route.abort().catch(() => {});
  });
  try {
    await page.locator('.device-row').first().click();
    await deviceRequest;
    await page.locator('.device-header .back-btn').click();
    await expect(chart).toBeVisible();
    await expect(page.locator('.share-btn')).toBeVisible();
  } finally {
    release();
  }
});

test('HUB-TEST-1: fixed semantic bands stay consistent across 1, 3, 6, and 10 tools with always-expanded cards', async ({ page }) => {
  const toolCounts = { count: 1 };
  const templateProviders = demo.dashboards.today.providers;
  await hub(page, {
    dashboardOverride: () => ({
      providers: Array.from({ length: toolCounts.count }, (_, i) => {
        const base = templateProviders[i % templateProviders.length];
        return {
          ...base,
          id: i < templateProviders.length ? base.id : `extra-${i}`,
          name: i < templateProviders.length ? base.name : `Tool ${i + 1}`,
          tokens: Math.max(1000, base.tokens - i * 100),
          cost: Math.max(0.1, (base.cost ?? 1) - i * 0.05),
          available: true,
          summaryIncluded: true,
        };
      }),
    }),
  });
  await page.setViewportSize({ width: 1280, height: 860 });

  for (const count of [1, 3, 6, 10]) {
    toolCounts.count = count;
    for (const hash of ['/#l=zh', '/#l=zh&device=Desktop']) {
      await page.goto(hash);
      await page.reload();
      await expect(page.locator('.stats .card')).toHaveCount(count);
      // One grid (用户：东一块西一块的): the trend and the shares one row, the cards two to a row on the same columns, the
      // share ring there even for 1 tool.
      await expect.poll(() => gridOff(page), { message: `one grid count=${count} ${hash}` }).toEqual([]);
      await expect(page.locator('.stats-b .shares')).toHaveCount(0);
      await expect(page.locator('.stats-a .shares')).toHaveCount(1);
      await expect(page.locator('.stats-c')).toHaveCount(0);
      // Every tool card is expanded by default with no collapse chevron.
      await expect(page.locator('.stats .card.open')).toHaveCount(count);
      await expect(page.locator('.stats .card .chevron')).toHaveCount(0);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(overflow, `fixed band overflow count=${count} ${hash}`).toBeLessThanOrEqual(1);
    }
  }
});

test('HUB-TEST-1: password auth, disabled live, dark default, and look switcher work across zh/zh-Hant/en and narrow/wide viewports', async ({ page }) => {
  const h = await hub(page);
  h.password = true;
  h.interval = 0;

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh');
  // Login screen shown when Hub requires password.
  await expect(page.locator('.login input[type="password"]')).toBeVisible();
  await page.locator('.login input[type="password"]').fill('test-password');
  await page.locator('.login button').click();

  // Default Hub look is dark; Live tab hidden because liveInterval === 0.
  await expect(page.locator('.hub.night')).toBeVisible();
  await expect(page.locator('nav button')).toHaveCount(1);
  await expect(page.locator('.device-row')).toHaveCount(3);

  // Switch looks via toolbar menu (dark -> light -> sketch -> dark) across languages and widths.
  for (const [width, langKey, langLabel, lightLabel, sketchLabel, darkLabel] of [
    [390, 'zh', '简体中文', '浅色', '手绘', '深色'],
    [768, 'zh-Hant', '繁體中文', '淺色', '手繪', '深色'],
    [1280, 'en', 'English', 'Light', 'Sketch', 'Dark'],
  ] as const) {
    await page.setViewportSize({ width, height: 844 });
    if (width >= 760) {
      await page.locator('.hub-lang select').selectOption(langKey);
      await page.locator('.look-btn').click();
    } else {
      await page.locator('.look-btn').click();
      await page.locator('.lang-choices .look-choice', { hasText: langLabel }).click();
    }
    await page.locator('.look-choice', { hasText: lightLabel }).click();
    await expect(page.locator('.stage.light')).toBeVisible();
    await page.locator('.look-choice', { hasText: sketchLabel }).click();
    await expect(page.locator('.stage.sketch')).toBeVisible();
    await page.locator('.look-choice', { hasText: darkLabel }).click();
    await expect(page.locator('.hub.night')).toBeVisible();
    await page.keyboard.press('Escape');
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow, `auth+look overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
  }
});

test('UX20: a long device picker opens on the current device, follows the keyboard and lets Tab leave', async ({ page }) => {
  const state = await hub(page);
  state.deviceCount = 24;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh&device=Device%2023');
  const picker = page.locator('.switcher-btn');
  await picker.click();
  const menu = page.getByRole('listbox', { name: '切换设备' });
  const selected = menu.locator('[aria-selected=true]');
  await expect(selected).toBeFocused();
  await expect(selected).toBeInViewport({ ratio: 0.95 });
  for (const key of ['Home', 'End', 'ArrowDown', 'ArrowUp']) {
    await page.keyboard.press(key);
    await expect(menu.locator(':focus')).toBeInViewport({ ratio: 0.95 });
  }
  await page.keyboard.press('Escape');
  await expect(picker).toBeFocused();
  await picker.click();
  await selected.click();
  await expect(picker).toBeFocused();
  await picker.click();
  await page.keyboard.press('Tab');
  await expect(menu).toHaveCount(0);
  await expect(page.locator('.more-btn')).toBeFocused();
});

test.describe('UX20: touch device management', () => {
  test.use({ hasTouch: true, viewport: { width: 390, height: 844 } });
  test('reading the management instructions does not focus the key until tapped', async ({ page }) => {
    await hub(page);
    await page.goto('/#l=zh&device=Desktop');
    await page.locator('.more-btn').tap();
    await expect(page.getByRole('dialog', { name: '管理设备' })).toBeFocused();
    const key = page.locator('#hub-admin-key');
    await expect(key).not.toBeFocused();
    await key.tap();
    await expect(key).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(page.locator('.more-btn')).toBeFocused();
  });
});

test('UX20: a cached Hub total is legible on the first frame back from live', async ({ page }) => {
  await hub(page);
  await page.goto('/#l=zh');
  const totals = page.locator('.hub-totals');
  await expect(totals.locator('.amount .digits').first()).toBeVisible();
  const nav = page.locator('.hub-nav button');
  await nav.nth(1).click();
  await expect(totals).toHaveCount(0);
  await nav.first().click();
  await expect(totals).toBeVisible();
  const moving = await totals.locator('.digits').evaluateAll(async nodes => {
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    return nodes.filter(n => n.getAnimations().length > 0).length;
  });
  expect(moving).toBe(0);
});

test('HUB-ROW-1 & HUB-ROW-2: totals -> full-width table -> breakdown, first-screen visibility, column alignment across 1/3/4/10/24 devices, and collapse persistence', async ({ page }) => {
  const h = await hub(page, {
    devices: (now, todayDay) => Array.from({ length: h.deviceCount }, (_, i) => ({
      id: `dev-${String(i + 1).padStart(2, '0')}`,
      name: i === 0 ? 'Alpha Workstation' : `Node ${String(i + 1).padStart(2, '0')}`,
      os: i % 2 === 0 ? 'macos' : 'linux',
      arch: i % 2 === 0 ? 'aarch64' : 'x86_64',
      version: '6.0.42',
      online: i % 4 !== 3,
      lastSeen: i % 4 === 3 ? now - 3600 : now,
      lastUsage: now - 30,
      state: i % 6 === 0 ? 'working' : 'idle',
      runningSessions: i % 6 === 0 ? 2 : 0,
      activeTools: i % 6 === 0 ? ['claude', 'codex'] : [],
      outputRate: i % 6 === 0 ? 12.8 + i : 0,
      next: 10,
      live: 'on',
      today: { day: todayDay, tokens: 120_000 + i * 5000, outputTokens: 2000, requests: 14 + i, costUsd: 1.42 + i * 0.25 },
    })),
  });

  // 1. Desktop 1440x900: Totals -> Ranges -> Devices -> Breakdown, full-width, columns aligned within <= 1px for 1, 3, 4, 10, 24.
  await page.setViewportSize({ width: 1440, height: 900 });
  for (const count of [1, 3, 4, 10, 24]) {
    h.deviceCount = count;
    await page.goto('/#l=zh');
    await page.reload();
    const expectedShown = Math.min(count, 10);
    await expect(page.locator('.fleet-table a.device-row')).toHaveCount(expectedShown);
    // One device or many, the same table with every column (用户：总览这里的设备也太丑了吧，还没原来好看，还没原来有信息量).
    await expect(page.locator('.fleet-head-row')).toHaveAttribute('aria-hidden', 'true');
    await expect(page.locator('.fleet-head-row .col-rate')).toHaveCount(0);
    await expect(page.locator('.fleet-head-row .col-tools')).toHaveText('常用工具');
    await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
    await expect(page.locator('.fleet-table a.device-row .col-cost')).toHaveCount(expectedShown);

    // HUB-ROW-2 order: .hub-totals -> .hub-fleet -> .stats.hub-breakdown, full width.
    const layoutInfo = await page.evaluate(() => {
      const totals = document.querySelector('.hub-totals')!.getBoundingClientRect();
      const ranges = document.querySelector('.hub-totals .ranges')!.getBoundingClientRect();
      const fleet = document.querySelector('.hub-fleet')!.getBoundingClientRect();
      const stats = document.querySelector('.stats.hub-breakdown')!.getBoundingClientRect();
      const table = document.querySelector('.fleet-table')!.getBoundingClientRect();
      const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
      const card = document.querySelector('.stats-a .shares')!.getBoundingClientRect();
      const rows = [...document.querySelectorAll('.fleet-table a.device-row')].map((r) => r.getBoundingClientRect());
      return {
        totalsBottom: totals.bottom,
        rangesBottom: ranges.bottom,
        fleetTop: fleet.top,
        fleetBottom: fleet.bottom,
        statsTop: stats.top,
        tableWidth: table.width,
        statsWidth: stats.width,
        trendTop: trend.top,
        cardTop: card.top,
        lastRowBottom: rows.at(-1)?.bottom ?? 0,
      };
    });
    expect(layoutInfo.totalsBottom, `count=${count} totals above fleet`).toBeLessThanOrEqual(layoutInfo.fleetTop + 1);
    expect(layoutInfo.fleetTop - layoutInfo.rangesBottom, `count=${count} spacing between ranges and fleet`).toBeGreaterThanOrEqual(14);
    expect(layoutInfo.fleetBottom, `count=${count} fleet above breakdown`).toBeLessThanOrEqual(layoutInfo.statsTop + 1);
    expect(Math.abs(layoutInfo.tableWidth - layoutInfo.statsWidth), `count=${count} full width`).toBeLessThanOrEqual(2);
    if (count === 4) {
      // HUB-ROW-2 §5: on 1440x900 first screen, all 4 devices AND the top of the trend and the shares beside it are visible.
      expect(layoutInfo.lastRowBottom, '4 devices fit in first screen').toBeLessThan(900);
      expect(layoutInfo.trendTop, 'trend top peeks into first screen').toBeLessThan(900);
      expect(layoutInfo.cardTop, 'shares top peeks into first screen').toBeLessThan(900);
    }

    // Column left/right edge alignment between header and EVERY row <= 1px (for 2+ device table).
    if (count >= 2) {
      const maxEdgeDiff = await page.evaluate(() => {
        const headCols = [...document.querySelectorAll<HTMLElement>('.fleet-head-row > span')].filter((el) => getComputedStyle(el).display !== 'none');
        const rows = [...document.querySelectorAll<HTMLElement>('.fleet-table > a.device-row')];
        let worst = 0;
        for (const row of rows) {
          const cols = [...row.children].filter((el) => getComputedStyle(el as HTMLElement).display !== 'none') as HTMLElement[];
          if (cols.length !== headCols.length) return 999;
          for (let i = 0; i < headCols.length; i++) {
            const hr = headCols[i].getBoundingClientRect();
            const rr = cols[i].getBoundingClientRect();
            worst = Math.max(worst, Math.abs(hr.left - rr.left), Math.abs(hr.right - rr.right));
          }
        }
        return worst;
      });
      expect(maxEdgeDiff, `column alignment error for ${count} devices`).toBeLessThanOrEqual(1);
    }

    // 24 devices: collapsed to 10 with hidden working count -> expand shows all 24 -> reload persists expanded -> collapse back!
    if (count === 24) {
      // Indices 0..9 shown (working: 0, 6); indices 10..23 hidden (working: 12, 18 -> 2 hidden working).
      const moreBtn = page.locator('.fleet-more');
      await expect(moreBtn).toHaveText('查看全部 24 台 · 2 台在工作');
      await moreBtn.click();
      await expect(page.locator('.fleet-table a.device-row')).toHaveCount(24);
      await expect(moreBtn).toHaveText('收起');

      // Alignment still <= 1px with all 24 rows visible!
      const expandedDiff = await page.evaluate(() => {
        const headCols = [...document.querySelectorAll<HTMLElement>('.fleet-head-row > span')];
        const rows = [...document.querySelectorAll<HTMLElement>('.fleet-table > a.device-row')];
        let worst = 0;
        for (const row of rows) {
          const cols = [...row.children] as HTMLElement[];
          for (let i = 0; i < headCols.length; i++) {
            const hr = headCols[i].getBoundingClientRect();
            const rr = cols[i].getBoundingClientRect();
            worst = Math.max(worst, Math.abs(hr.left - rr.left), Math.abs(hr.right - rr.right));
          }
        }
        return worst;
      });
      expect(expandedDiff, '24 expanded rows alignment').toBeLessThanOrEqual(1);

      // Reload persists expanded state (`hub-fleet` in expanded.svelte.ts).
      await page.reload();
      await expect(page.locator('.fleet-table a.device-row')).toHaveCount(24);
      await expect(page.locator('.fleet-more')).toHaveText('收起');

      // Collapse again and verify persistence.
      await page.locator('.fleet-more').click();
      await expect(page.locator('.fleet-table a.device-row')).toHaveCount(10);
      await page.reload();
      await expect(page.locator('.fleet-table a.device-row')).toHaveCount(10);
    }
  }

  // 2. Mobile 390x844: Amount, ranges, 3 KPI boxes on first screen, devices directly below (folds past 5, no header, 8px gap).
  h.deviceCount = 8;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await expect(page.locator('.fleet-head-row')).toHaveCount(0);
  await expect(page.locator('.fleet-cards a.device-row.compact')).toHaveCount(5);
  await expect(page.locator('.fleet-more')).toHaveText('查看全部 8 台 · 1 台在工作');
  const mobileBox = await page.evaluate(() => {
    const amount = document.querySelector('.hub-totals .amount')!.getBoundingClientRect();
    const ranges = document.querySelector('.hub-totals .ranges')!.getBoundingClientRect();
    const figures = document.querySelector('.hub-totals .figures')!.getBoundingClientRect();
    const fleet = document.querySelector('.hub-fleet')!.getBoundingClientRect();
    const stats = document.querySelector('.stats.hub-breakdown')!.getBoundingClientRect();
    const cards = [...document.querySelectorAll('.fleet-cards a.device-row.compact')].map((el) => el.getBoundingClientRect());
    return {
      amountBottom: amount.bottom,
      rangesTop: ranges.top,
      rangesBottom: ranges.bottom,
      figuresTop: figures.top,
      figuresBottom: figures.bottom,
      fleetTop: fleet.top,
      fleetBottom: fleet.bottom,
      statsTop: stats.top,
      gap: cards[1].top - cards[0].bottom,
    };
  });
  expect(mobileBox.amountBottom).toBeLessThanOrEqual(mobileBox.rangesTop + 1);
  expect(mobileBox.rangesBottom).toBeLessThanOrEqual(mobileBox.figuresTop + 1);
  expect(mobileBox.figuresBottom).toBeLessThanOrEqual(mobileBox.fleetTop + 1);
  expect(mobileBox.figuresBottom).toBeLessThan(844);
  expect(mobileBox.fleetTop).toBeLessThan(844);
  expect(mobileBox.fleetBottom).toBeLessThanOrEqual(mobileBox.statsTop + 1);
  expect(Math.abs(mobileBox.gap - 8)).toBeLessThanOrEqual(1);
});

test('HUB-ROW-1 & HUB-ROW-2: all device row states, range-synced figures, excluded tooltips, heading pill, and shared Live rows', async ({ page }) => {
  const longName = 'MacBook-Pro-M4-Max-Engineering-Build-Workstation-Ultra-Long-Name';
  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-working',
        name: 'WorkMac',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude', 'codex'],
        outputRate: 12.8,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 321_000, outputTokens: 5000, requests: 28, costUsd: 4.56 },
      },
      {
        id: 'dev-idle',
        name: 'IdleBox',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 30,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 12_000, outputTokens: 400, requests: 3, costUsd: 0.12 },
      },
      {
        id: 'dev-off-today',
        name: 'OffToday',
        os: 'macos',
        arch: 'x86_64',
        version: '6.0.42',
        online: false,
        lastSeen: now - 600,
        lastUsage: now - 600,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'off',
        today: { day: todayDay, tokens: 5000, outputTokens: 100, requests: 2, costUsd: 0.05 },
      },
      {
        id: 'dev-off-old',
        name: 'OffEarlier',
        os: 'windows',
        arch: 'x86_64',
        version: '6.0.42',
        online: false,
        lastSeen: now - 3 * 86400,
        lastUsage: now - 3 * 86400,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'off',
      },
      {
        id: 'dev-legacy',
        name: 'LegacyNode',
        os: 'linux',
        arch: 'arm64',
        version: '6.0.30',
        online: true,
        lastSeen: now,
        lastUsage: now - 60,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'unsupported',
      },
      {
        id: 'dev-dup-1',
        name: 'MacBook',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 60,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 8000, outputTokens: 200, requests: 4, costUsd: 0.08 },
      },
      {
        id: 'dev-dup-2',
        name: 'MacBook',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: 0,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
      },
      {
        id: 'dev-long',
        name: longName,
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 20,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 90_000, outputTokens: 900, requests: 9, costUsd: 0.99 },
      },
    ],
    dashboardOverride: (params) => {
      const r = params.get('range') ?? 'today';
      return {
        deviceList: [
          { id: 'dev-working', name: 'WorkMac', online: true, fresh: true, tokens: r === '7d' ? 9_999_999 : 321_000, requests: r === '7d' ? 999 : 28, costUsd: r === '7d' ? 99.99 : 4.56, todayHours: Array.from({ length: 24 }, (_, idx) => (idx === 10 ? 2000 : 0)) },
          { id: 'dev-idle', name: 'IdleBox', online: true, fresh: true, tokens: 12_000, requests: 3, costUsd: 0.12, todayHours: Array.from({ length: 24 }, () => 0) },
          { id: 'dev-off-today', name: 'OffToday', online: false, fresh: true, tokens: 5000, requests: 2, costUsd: 0.05, todayHours: Array.from({ length: 24 }, () => 0) },
          { id: 'dev-off-old', name: 'OffEarlier', online: false, fresh: false, tokens: 0, requests: 0, costUsd: null, todayHours: [] },
          { id: 'dev-legacy', name: 'LegacyNode', online: true, fresh: true, tokens: 0, requests: 0, costUsd: null, todayHours: [] },
          { id: 'dev-dup-1', name: 'MacBook (a1b2c3)', online: true, fresh: true, tokens: 8000, requests: 4, costUsd: 0.08, todayHours: [] },
          // HUB-ROW-3 #1: Hub backend sets `fresh = online || fresh_usage`, so an online never-uploaded device has `fresh: true` & `lastUsage: 0`.
          { id: 'dev-dup-2', name: 'MacBook (d4e5f6)', online: true, fresh: true, tokens: 0, requests: 0, costUsd: null, todayHours: [] },
          { id: 'dev-long', name: longName, online: true, fresh: true, tokens: 90_000, requests: 9, costUsd: 0.99, todayHours: [] },
        ],
      };
    },
  });
  h.live = true;

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(8);

  // Heading pill matches Hub Live wording: `{w} 工作中 · {on}/{total} 在线`.
  await expect(page.locator('.fleet-head .fleet-pill')).toContainText('1 工作中 · 6/8 在线');

  // Working row: `工作中` pill, `Claude · ChatGPT · 2 个会话`, `$4.56`, `321.0K`, `28`; no 此刻 on the overview.
  const workRow = page.locator('a.device-row[href="#device=dev-working"]');
  await expect(workRow.locator('.status-pill')).toHaveText('工作中');
  await expect(workRow.locator('.status-detail')).toHaveText('Claude · ChatGPT · 2 个会话');
  await expect(workRow.locator('.col-rate')).toHaveCount(0);
  await expect(workRow).not.toContainText('Token/s');
  await expect(workRow.locator('.col-cost')).toHaveText('$4.56');
  await expect(workRow.locator('.col-tokens .tok-val')).toHaveText('321.0K');
  await expect(workRow.locator('.col-req')).toHaveText('28');
  await expect(workRow).toHaveAttribute('aria-label', /WorkMac.*工作中.*\$4\.56/);

  // Online idle row: `在线` pill, NO follow-up sentence, NO `刚刚`.
  const idleRow = page.locator('a.device-row[href="#device=dev-idle"]');
  await expect(idleRow.locator('.status-pill')).toHaveText('在线');
  await expect(idleRow.locator('.status-detail')).toHaveCount(0);
  await expect(idleRow).not.toContainText('刚刚');

  // Offline rows: `离线` pill, `上次在线 ...`; earlier day includes month/day date.
  const offTodayRow = page.locator('a.device-row[href="#device=dev-off-today"]');
  await expect(offTodayRow.locator('.status-pill')).toHaveText('离线');
  await expect(offTodayRow.locator('.status-detail')).toContainText('上次在线');
  // Offline old (`fresh: false`) shows `—` across all 3 columns with excluded hover tooltip.
  const offOldRow = page.locator('a.device-row[href="#device=dev-off-old"]');
  await expect(offOldRow.locator('.status-detail')).toHaveText(/上次在线 .*\d+.*:/);
  await expect(offOldRow.locator('.col-cost')).toHaveText('—');
  await expect(offOldRow.locator('.col-tokens .tok-val')).toHaveText('—');
  await expect(offOldRow.locator('.col-req')).toHaveText('—');
  await expect(offOldRow.locator('.col-cost')).toHaveAttribute('title', '这台设备的数据过期，未计入');
  await expect(offOldRow.locator('.col-tokens')).toHaveAttribute('title', '这台设备的数据过期，未计入');
  await expect(offOldRow.locator('.col-req')).toHaveAttribute('title', '这台设备的数据过期，未计入');

  // Fresh device with 0 usage shows `$0.00`, `0`, `0` (not `—`); online never-uploaded (`lastUsage = 0`, even with `fresh: true`) shows `—` with HUB-ROW-3 tooltip!
  const legacyRow = page.locator('a.device-row[href="#device=dev-legacy"]');
  await expect(legacyRow.locator('.col-cost')).toHaveText('$0.00');
  await expect(legacyRow.locator('.col-tokens .tok-val')).toHaveText('0');
  await expect(legacyRow.locator('.col-req')).toHaveText('0');
  const dup2Row = page.locator('a.device-row[href="#device=dev-dup-2"]');
  await expect(dup2Row.locator('.col-cost')).toHaveText('—');
  await expect(dup2Row.locator('.col-tokens .tok-val')).toHaveText('—');
  await expect(dup2Row.locator('.col-req')).toHaveText('—');
  await expect(dup2Row.locator('.col-cost')).toHaveAttribute('title', '这台设备还没上传过用量');
  await expect(dup2Row.locator('.col-tokens')).toHaveAttribute('title', '这台设备还没上传过用量');
  await expect(dup2Row.locator('.col-req')).toHaveAttribute('title', '这台设备还没上传过用量');

  // Duplicate names use snapshot disambiguated names (`MacBook (a1b2c3)` & `MacBook (d4e5f6)`).
  await expect(page.locator('a.device-row[href="#device=dev-dup-1"] .dev-name')).toHaveText('MacBook (a1b2c3)');
  await expect(page.locator('a.device-row[href="#device=dev-dup-2"] .dev-name')).toHaveText('MacBook (d4e5f6)');

  // Long name has full name in `title` attribute and single-line ellipsis CSS.
  const longNameEl = page.locator('a.device-row[href="#device=dev-long"] .dev-name');
  await expect(longNameEl).toHaveAttribute('title', longName);
  const longStyle = await longNameEl.evaluate((el) => ({
    overflow: getComputedStyle(el).overflowX,
    ellipsis: getComputedStyle(el).textOverflow,
  }));
  expect(longStyle.ellipsis).toBe('ellipsis');
  expect(longStyle.overflow).toBe('hidden');

  // HUB-ROW-2: Switching range to `近 7 天` updates cost column header + device figures from deviceList,
  // while keeping status pill and `今天每小时` unchanged!
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true }).click();
  await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('近 7 天费用');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  await expect(workRow.locator('.col-cost')).toHaveText('$99.99');
  await expect(workRow.locator('.col-tokens .tok-val')).toHaveText('10.00M');
  await expect(workRow.locator('.col-req')).toHaveText('999');
  await expect(workRow.locator('.status-pill')).toHaveText('工作中');

  // Switch back to `今天` -> restores today header & figures.
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '今天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(workRow.locator('.col-cost')).toHaveText('$4.56');
  await expect(workRow.locator('.col-tokens .tok-val')).toHaveText('321.0K');
  await expect(workRow.locator('.col-req')).toHaveText('28');

  // Medium width (768px): hides 请求 and 今天每小时, keeps header + 5 aligned columns.
  await page.setViewportSize({ width: 768, height: 860 });
  await expect(page.locator('.fleet-head-row .col-req')).toBeHidden();
  await expect(page.locator('.fleet-head-row .col-spark')).toBeHidden();
  await expect(page.locator('.fleet-head-row .col-cost')).toBeVisible();
  const medDiff = await page.evaluate(() => {
    const headCols = [...document.querySelectorAll<HTMLElement>('.fleet-head-row > span')].filter((el) => getComputedStyle(el).display !== 'none');
    const rows = [...document.querySelectorAll<HTMLElement>('.fleet-table > a.device-row')];
    let worst = 0;
    for (const row of rows) {
      const cols = [...row.children].filter((el) => getComputedStyle(el as HTMLElement).display !== 'none') as HTMLElement[];
      if (cols.length !== headCols.length) return 999;
      for (let i = 0; i < headCols.length; i++) {
        const hr = headCols[i].getBoundingClientRect();
        const rr = cols[i].getBoundingClientRect();
        worst = Math.max(worst, Math.abs(hr.left - rr.left), Math.abs(hr.right - rr.right));
      }
    }
    return worst;
  });
  expect(medDiff).toBeLessThanOrEqual(1);

  // Live page uses shared HubDeviceRow: same dot/name/pill, `#device=<id>&from=live`, no cost/tokens, non-live after live.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator('nav button').nth(1).click();
  await expect(page.locator('.details .live-table a.device-row')).toHaveCount(8);
  const liveWork = page.locator('.details .live-table a.device-row[href="#device=dev-working&from=live"]');
  await expect(liveWork.locator('.dev-name')).toHaveText('WorkMac');
  await expect(liveWork.locator('.status-pill')).toHaveText('工作中');
  await expect(liveWork.locator('.col-cost')).toHaveCount(0);
  await expect(liveWork.locator('.col-tokens')).toHaveCount(0);
  const liveLegacy = page.locator('.details .live-table a.device-row[href="#device=dev-legacy&from=live"]');
  await expect(liveLegacy.locator('.status-reason')).toContainText('版本较旧，不支持实时');
});

test('HUB-ROW-2: totals as four even tiles under the heading and ranges, right-aligned tabs, one grid, and atomic range switching', async ({ page }) => {
  const baseProvider = demo.dashboards.today.providers[0];
  await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-a',
        name: 'Studio Mac',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude'],
        outputRate: 45.2,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 200_000, outputTokens: 4000, requests: 20, costUsd: 2.50 },
      },
      {
        id: 'dev-b',
        name: 'Build Linux',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 20,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 10, costUsd: 1.50 },
      },
      {
        id: 'dev-c',
        name: 'Stale Box',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: false,
        lastSeen: now - 4 * 86400,
        lastUsage: now - 4 * 86400,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'off',
        fresh: false,
      },
    ],
    dashboardOverride: (params) => {
      const r = params.get('range') ?? 'today';
      const is7d = r === '7d';
      const totalTokens = is7d ? 3_000_000 : 300_000;
      const totalReqs = is7d ? 300 : 30;
      const totalCost = is7d ? 40.00 : 4.00;
      return {
        rangeLabel: is7d ? '近 7 天' : '今天',
        providers: [
          {
            ...baseProvider,
            tokens: totalTokens,
            requests: totalReqs,
            cost: totalCost,
            available: true,
            summaryIncluded: true,
          },
        ],
        deviceList: [
          { id: 'dev-a', name: 'Studio Mac', online: true, fresh: true, tokens: is7d ? 2_000_000 : 200_000, requests: is7d ? 200 : 20, costUsd: is7d ? 25.00 : 2.50, todayHours: Array.from({ length: 24 }, (_, idx) => (idx === 10 ? 2000 : 0)) },
          { id: 'dev-b', name: 'Build Linux', online: true, fresh: true, tokens: is7d ? 1_000_000 : 100_000, requests: is7d ? 100 : 10, costUsd: is7d ? 15.00 : 1.50, todayHours: Array.from({ length: 24 }, (_, idx) => (idx === 11 ? 1000 : 0)) },
          { id: 'dev-c', name: 'Stale Box', online: false, fresh: false, tokens: 0, requests: 0, costUsd: null, todayHours: [] },
        ],
      };
    },
  });

  // 1. Totals at 1440, 1240, and 1000: the heading and ranges on one line, four even tiles under them.
  for (const width of [1440, 1240, 1000]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/#l=zh');
    await expect(page.locator('.fleet-table a.device-row')).toHaveCount(3);
    const m = await page.evaluate(() => {
      const statsB = document.querySelector('.stats-b')!.getBoundingClientRect();
      const tabs = document.querySelector('.stats-b .details-head .pills')!.getBoundingClientRect();
      return { tabsRightDiff: Math.abs(tabs.right - statsB.right) };
    });
    await expect.poll(() => totalsOff(page), { message: `w=${width} totals` }).toEqual([]);
    expect(m.tabsRightDiff, `w=${width} tabs right-aligned`).toBeLessThanOrEqual(4);
    await expect.poll(() => gridOff(page), { message: `w=${width} one grid` }).toEqual([]);
    const clippedTotals = await cutWords(page, '.hub-totals');
    expect(clippedTotals, `w=${width} no clipped words in totals`).toEqual([]);
  }

  // 2. Atomic range switch (`今天` -> `近 7 天` -> `今天`): frame-by-frame check that totals & device table NEVER desync!
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$4.00');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-cost')).toHaveText('$1.50');
  await expect(page.locator('a.device-row[href="#device=dev-c"] .col-cost')).toHaveText('—');
  await expect(page.locator('a.device-row[href="#device=dev-c"] .col-cost')).toHaveAttribute('title', '这台设备的数据过期，未计入');

  // Install a DOM observer checking every frame during range transitions for any split frame!
  await page.evaluate(() => {
    (window as unknown as { __desyncFrames: string[] }).__desyncFrames = [];
    const check = () => {
      const topRange = document.querySelector('.hub-totals .hero-label .range')?.textContent?.trim();
      const headRange = document.querySelector('.fleet-head-row .col-cost')?.textContent?.trim().replace(/费用$/, '');
      const topAmount = document.querySelector<HTMLElement>('.hub-totals .amount .number')?.dataset.value?.trim();
      const devACost = document.querySelector('a.device-row[href="#device=dev-a"] .col-cost')?.textContent?.trim();
      if (topRange && headRange && topRange !== headRange) {
        (window as unknown as { __desyncFrames: string[] }).__desyncFrames.push(`range mismatch: top=${topRange} head=${headRange}`);
      }
      if ((topAmount === '$40.00' && devACost === '$2.50') || (topAmount === '$4.00' && devACost === '$25.00')) {
        (window as unknown as { __desyncFrames: string[] }).__desyncFrames.push(`value mismatch: top=${topAmount} devA=${devACost}`);
      }
      requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  });

  // Hold the 7d snapshot request so we can inspect the in-flight `.reading` state on BOTH totals and device table.
  let release7d!: () => void;
  const hold7d = new Promise<void>((r) => { release7d = r; });
  let intercepted7d = false;
  await page.route('**/api/v1/snapshot?**', async (route) => {
    const u = new URL(route.request().url());
    if (!intercepted7d && u.searchParams.get('range') === '7d') {
      intercepted7d = true;
      await hold7d;
    }
    await route.fallback();
  });

  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true }).click();
  await expect.poll(() => intercepted7d).toBe(true);
  // While loading: BOTH totals and device rows dim with `.reading` and BOTH still show `今天`!
  await expect(page.locator('.hub-totals .hero-words.reading')).toBeVisible();
  await expect(page.locator('.fleet-head-row .col-cost.reading')).toBeVisible();
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost.reading')).toBeVisible();
  await expect(page.locator('.hub-totals .hero-label .range')).toHaveText('今天');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');

  release7d();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('近 7 天费用');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$40.00');
  await expect(page.locator('.hub-totals .figures .figure-value .number').first()).toHaveAttribute('data-value', '3.00M');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$25.00');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-tokens .tok-val')).toHaveText('2.00M');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-req')).toHaveText('200');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-cost')).toHaveText('$15.00');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-tokens .tok-val')).toHaveText('1.00M');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-req')).toHaveText('100');
  // Status & today spark column stay intact!
  await expect(page.locator('a.device-row[href="#device=dev-a"] .status-pill')).toHaveText('工作中');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');

  // Switch back to `今天` and verify atomic switch back.
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '今天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$4.00');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');

  const desyncFrames = await page.evaluate(() => (window as unknown as { __desyncFrames: string[] }).__desyncFrames);
  expect(desyncFrames).toEqual([]);

  // 3. STYLE-1: Hub Device page uses the exact same totals band as Hub Home.
  const measureTotals = () => page.evaluate(() => {
    const title = document.querySelector('.hub-totals .stats-head')!;
    const amount = document.querySelector('.hub-totals .amount')!;
    const figs = document.querySelector('.hub-totals .figures')!;
    const fig = document.querySelector('.hub-totals .figure')!;
    const fr = figs.getBoundingClientRect();
    const gr = fig.getBoundingClientRect();
    return {
      titleFont: getComputedStyle(title).fontSize,
      amountFont: getComputedStyle(amount).fontSize,
      figsLeft: Math.round(fr.left),
      figsRight: Math.round(fr.right),
      figsWidth: Math.round(fr.width),
      figWidth: Math.round(gr.width),
      figHeight: Math.round(gr.height),
    };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const homeTotals = await measureTotals();
  await page.goto('/#l=zh&device=dev-a');
  await expect(page.locator('.device-header h1')).toContainText('Studio Mac');
  await expect(page.locator('.hub-totals .amount')).toBeVisible();
  const devTotals = await measureTotals();
  expect(devTotals.titleFont).toBe(homeTotals.titleFont);
  expect(devTotals.amountFont).toBe(homeTotals.amountFont);
  expect(Math.abs(devTotals.figsLeft - homeTotals.figsLeft)).toBeLessThanOrEqual(1);
  expect(Math.abs(devTotals.figsRight - homeTotals.figsRight)).toBeLessThanOrEqual(1);
  expect(Math.abs(devTotals.figsWidth - homeTotals.figsWidth)).toBeLessThanOrEqual(1);
  expect(Math.abs(devTotals.figWidth - homeTotals.figWidth)).toBeLessThanOrEqual(1);
  expect(Math.abs(devTotals.figHeight - homeTotals.figHeight)).toBeLessThanOrEqual(1);
  await expect.poll(() => totalsOff(page), { message: 'device page totals' }).toEqual([]);

  for (const width of [1440, 1240, 1000]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(page.locator('.hub-totals .ranges')).toBeVisible();
    await expect(page.locator('.hub-totals .tabs')).toHaveCount(0);
    await expect.poll(async () => page.evaluate(() => {
      const title = document.querySelector('.stats-b .details-head .details-title')!.getBoundingClientRect();
      const t = document.querySelector('.stats-b .details-head .tabs')!.getBoundingClientRect();
      return Math.abs((title.top + title.bottom) / 2 - (t.top + t.bottom) / 2);
    }), { message: `device page details-head title/tabs alignment w=${width}` }).toBeLessThanOrEqual(2);
    await expect.poll(() => totalsOff(page), { message: `device page totals w=${width}` }).toEqual([]);
    await expect.poll(() => gridOff(page), { message: `device page one grid w=${width}` }).toEqual([]);
  }
});

test('HUB-ROW-1 & HUB-ROW-2: textFits check across zh/zh-Hant/en, 7 widths (320..1440), and dark/light/sketch themes', async ({ page }) => {
  test.setTimeout(180_000);
  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-1',
        name: 'MacBook Pro Studio Workstation',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 15,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude', 'codex'],
        outputRate: 182.4,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 1_234_567, outputTokens: 23_456, requests: 120, costUsd: 12.34 },
      },
      {
        id: 'dev-2',
        name: 'Linux Build Node',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 40,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 45_600, outputTokens: 1200, requests: 8, costUsd: 0.52 },
      },
      {
        id: 'dev-3',
        name: 'Home Server',
        os: 'windows',
        arch: 'x86_64',
        version: '6.0.42',
        online: false,
        lastSeen: now - 2 * 86400,
        lastUsage: now - 2 * 86400,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'off',
      },
    ],
  });
  h.live = true;

  const matrix: [number, 'zh' | 'zh-Hant' | 'en', 'dark' | 'light' | 'sketch'][] = [
    [320, 'zh', 'dark'],
    [320, 'en', 'sketch'],
    [390, 'zh', 'dark'],
    [390, 'zh-Hant', 'light'],
    [390, 'en', 'sketch'],
    [640, 'zh', 'light'],
    [640, 'en', 'dark'],
    [768, 'zh', 'dark'],
    [768, 'zh-Hant', 'sketch'],
    [768, 'en', 'light'],
    [1000, 'zh', 'dark'],
    [1000, 'zh-Hant', 'light'],
    [1000, 'en', 'sketch'],
    [1240, 'zh', 'dark'],
    [1240, 'zh-Hant', 'light'],
    [1240, 'en', 'sketch'],
    [1440, 'zh', 'dark'],
    [1440, 'zh-Hant', 'light'],
    [1440, 'en', 'sketch'],
  ];

  const problems: string[] = [];
  for (const [width, langKey, theme] of matrix) {
    await page.setViewportSize({ width, height: 860 });
    await page.addInitScript((t) => localStorage.setItem('starmeter.stage.theme', t), theme);
    await page.goto(`/#l=${langKey}`);
    await page.evaluate((t) => localStorage.setItem('starmeter.stage.theme', t), theme);
    await page.reload();
    await expect(page.locator('.device-row')).toHaveCount(3);
    await page.waitForTimeout(300);

    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    if (overflow > 1) problems.push(`${width} ${langKey} ${theme}: horizontal overflow ${overflow}px`);

    const clippedTotals = await cutWords(page, '.hub-totals');
    for (const line of clippedTotals) problems.push(`${width} ${langKey} ${theme} (home totals): ${line}`);
    const clipped = await cutWords(page, '.hub-fleet');
    for (const line of clipped) problems.push(`${width} ${langKey} ${theme} (home fleet): ${line}`);
  }
  expect(problems).toEqual([]);
});

test('HUB-BAR-1 & LOGO-1: single-row adaptive top bar, tier boundaries (439/440, 759/760), fixed nav position, Display menu at 320px, offline banner, and App icons', async ({ page }) => {
  test.setTimeout(120_000);
  const h = await hub(page);
  h.live = true;
  h.working = true;

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row')).toHaveCount(3);

  // LOGO-1: head carries all 3 icon links, top bar carries inline AppIcon SVG (34px on desktop, 28px on mobile).
  const headLinks = await page.evaluate(() => ({
    svg: document.querySelector('link[rel="icon"][href="/favicon.svg"]')?.getAttribute('type'),
    png32: document.querySelector('link[rel="icon"][href="/favicon-32.png"]')?.getAttribute('sizes'),
    apple: document.querySelector('link[rel="apple-touch-icon"][href="/apple-touch-icon.png"]') !== null,
    appIconW: document.querySelector('header.bar svg.app-icon')?.getBoundingClientRect().width ?? 0,
  }));
  expect(headLinks.svg).toBe('image/svg+xml');
  expect(headLinks.png32).toBe('32x32');
  expect(headLinks.apple).toBe(true);
  expect(Math.round(headLinks.appIconW)).toBe(34);

  // Exact tier boundaries: 439 vs 440, 759 vs 760; Starmeter wordmark stays visible at all widths and clicking brand returns Home.
  await page.setViewportSize({ width: 439, height: 800 });
  await expect(page.locator('header.bar')).toHaveAttribute('data-tier', 'narrow');
  await expect(page.locator('header.bar .hub-word')).toBeVisible();
  await expect(page.locator('header.bar .mode-badge .badge-dot')).toBeVisible();
  await expect(page.locator('header.bar .hub-lang')).toHaveCount(0);
  await expect(page.locator('header.bar .look-btn')).toHaveAttribute('aria-label', '显示');

  // Clicking the Starmeter brand from Live or Device page returns cleanly to Home, and programmatic heading focus draws no outline.
  await page.goto('/#l=zh&device=Desktop');
  await expect(page.locator('.device-header h1')).toContainText('Desktop');
  const h1Outline = await page.locator('.device-header h1').evaluate((el) => getComputedStyle(el).outlineStyle);
  expect(h1Outline).toBe('none');
  await page.locator('header.bar .brand-home').click();
  await expect(page.locator('.device-row')).toHaveCount(3);

  await page.setViewportSize({ width: 440, height: 800 });
  await expect(page.locator('header.bar')).toHaveAttribute('data-tier', 'mid');
  await expect(page.locator('header.bar .hub-word')).toBeVisible();
  await expect(page.locator('header.bar .mode-badge .badge-dot')).toBeVisible();
  await expect(page.locator('header.bar .hub-lang')).toHaveCount(0);

  await page.setViewportSize({ width: 759, height: 800 });
  await expect(page.locator('header.bar')).toHaveAttribute('data-tier', 'mid');
  await expect(page.locator('header.bar .hub-lang')).toHaveCount(0);

  await page.setViewportSize({ width: 760, height: 800 });
  await expect(page.locator('header.bar')).toHaveAttribute('data-tier', 'wide');
  await expect(page.locator('header.bar .hub-lang')).toBeVisible();
  await expect(page.locator('header.bar .hub-health')).toBeVisible();
  await expect(page.locator('header.bar .look-btn')).toHaveAttribute('aria-label', '外观');

  // Check single-row top bar + unclipped Hub badge across widths, languages, pages, before & after scroll.
  for (const [width, langKey] of [
    [320, 'en'],
    [360, 'zh'],
    [375, 'zh-Hant'],
    [390, 'zh'],
    [414, 'en'],
    [430, 'zh'],
    [480, 'en'],
    [600, 'zh'],
    [768, 'en'],
    [1024, 'zh'],
    [1440, 'en'],
  ] as const) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(`/#l=${langKey}`);
    await expect(page.locator('.device-row')).toHaveCount(3);
    const expectedTier = width < 440 ? 'narrow' : width < 760 ? 'mid' : 'wide';
    await expect(page.locator('header.bar')).toHaveAttribute('data-tier', expectedTier);
    if (width >= 1000) await expect(page.locator('.stage.desk')).toBeVisible();
    const barCheck = await page.evaluate(() => {
      const bar = document.querySelector<HTMLElement>('header.bar')!;
      const br = bar.getBoundingClientRect();
      const badge = bar.querySelector<HTMLElement>('.mode-badge')!;
      const badgeRect = badge.getBoundingClientRect();
      const items = [...bar.querySelectorAll<HTMLElement>('nav, .hub-lang, .look-btn, .awake, .share-btn, .github-link, .mode-badge')]
        .filter((el) => getComputedStyle(el).display !== 'none');
      const centers = items.map((el) => {
        const r = el.getBoundingClientRect();
        return r.top + r.height / 2;
      });
      const maxCenterDiff = Math.max(...centers) - Math.min(...centers);
      const maxRight = Math.max(...items.map((el) => el.getBoundingClientRect().right));
      return {
        height: br.height,
        maxCenterDiff,
        overflowRight: maxRight - window.innerWidth,
        badgeWhole: badge.scrollWidth <= badge.clientWidth + 1 && badgeRect.width >= 30 && badgeRect.right <= window.innerWidth + 1,
        iconW: Math.round(bar.querySelector('svg.app-icon')?.getBoundingClientRect().width ?? 0),
      };
    });
    // TOP-ROOM-1: desktop unscrolled bar has +14px top room (86px total); narrow mouse bar has +8px (62px total).
    expect(barCheck.height, `bar height w=${width} ${langKey}`).toBeLessThanOrEqual(width >= 1000 ? 88 : 64);
    expect(barCheck.maxCenterDiff, `single-row center alignment w=${width} ${langKey}`).toBeLessThanOrEqual(2);
    expect(barCheck.overflowRight, `bar right overflow w=${width} ${langKey}`).toBeLessThanOrEqual(1);
    expect(barCheck.badgeWhole, `Hub badge unclipped w=${width} ${langKey}`).toBe(true);
    expect(barCheck.iconW, `AppIcon size w=${width}`).toBe(width >= 1000 ? 34 : 28);
  }

  // Switching Home -> Live -> Device keeps `[设备 | 实时]` left position unchanged at both 390px and 1440px!
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto('/#l=zh');
    await expect(page.locator('.device-row')).toHaveCount(3);
    const homeNavX = (await page.locator('header.bar nav').boundingBox())!.x;
    await page.locator('header.bar nav button').nth(1).click();
    await expect(page.locator('.plot h2')).toBeVisible();
    const liveNavX = (await page.locator('header.bar nav').boundingBox())!.x;
    await page.locator('.details .list a.device-row').first().click();
    await expect(page.locator('.device-header h1')).toBeVisible();
    const devNavX = (await page.locator('header.bar nav').boundingBox())!.x;
    expect(Math.abs(homeNavX - liveNavX), `nav X Home vs Live w=${width}`).toBeLessThanOrEqual(1);
    expect(Math.abs(homeNavX - devNavX), `nav X Home vs Device w=${width}`).toBeLessThanOrEqual(1);
  }

  // Display menu at 320px fits completely inside viewport, holds all 4 groups, and switches language persistently.
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row')).toHaveCount(3);
  await page.locator('header.bar .look-btn').click();
  const menu = page.locator('.look-menu.display-menu');
  await expect(menu).toBeVisible();
  await expect(menu).toContainText('主题');
  await expect(menu).toContainText('漂浮物');
  await expect(menu).toContainText('保持亮屏');
  await expect(menu).toContainText('语言 · Language');
  const menuBox = (await menu.boundingBox())!;
  expect(menuBox.x).toBeGreaterThanOrEqual(0);
  expect(menuBox.x + menuBox.width).toBeLessThanOrEqual(320.5);
  expect(menuBox.y + menuBox.height).toBeLessThanOrEqual(640.5);

  await menu.locator('.lang-choices .look-choice', { hasText: 'English' }).click();
  await expect(page.locator('.fleet-head h2')).toHaveText('Devices');
  await page.reload();
  await expect(page.locator('.fleet-head h2')).toHaveText('Devices');

  // Narrow disconnected Hub shows orange dot on Hub badge + `.hub-offline-bar` warning, disappears on reconnect!
  await page.clock.install();
  await page.reload();
  await expect(page.locator('.fleet-head h2')).toHaveText('Devices');
  h.down = true;
  await page.clock.runFor(5500);
  await expect(page.locator('header.bar .badge-dot.bad')).toBeVisible();
  await expect(page.locator('.hub-offline-bar')).toContainText('Hub unreachable');
  h.down = false;
  await page.clock.runFor(5500);
  await expect(page.locator('.hub-offline-bar')).toHaveCount(0);
});

test('HUB-DISP-1, HUB-DISP-2, HUB-DISP-4, HUB-DISP-6: asOf locale/1h rule, Live empty guidance + working non-live row, desktop device pair alignment, and multi-key label', async ({ page }) => {
  const nowSec = Date.now() / 1000;
  await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'swift-mac',
        name: 'SwiftBar Mac',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.42',
        online: true,
        lastSeen: now,
        lastUsage: now - 30,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude', 'gemini'],
        outputRate: 30,
        next: 10,
        live: 'unsupported',
        liveReason: 'swiftbar',
        today: { day: todayDay, tokens: 80_000, outputTokens: 1200, requests: 9, costUsd: 0.9 },
      },
    ],
    entriesOverride: () => [
      {
        label: 'DeepSeek API',
        value: '余额 ¥223.30 (2)',
        asOf: Math.floor(nowSec - 300), // 5 min ago -> <= 1h -> must NOT show 截至!
        children: [],
      },
      {
        label: 'Kimi API',
        value: '余额 ¥50.00',
        asOf: Math.floor(nowSec - 7200), // 2h ago -> > 1h -> MUST show localized 截至!
        children: [],
      },
    ],
  });

  // HUB-DISP-1 & HUB-DISP-6 on Home in zh and en.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  const dsTile = page.locator('.tile', { hasText: 'DeepSeek API' });
  await expect(dsTile.locator('.tile-value')).toHaveText('余额 ¥223.30 · 2 个 Key');
  await expect(dsTile.locator('.plan-detail')).toHaveCount(0);
  const kimiTile = page.locator('.tile', { hasText: 'Kimi API' });
  await expect(kimiTile.locator('.plan-detail')).toHaveText(/^截至 \d+月\d+日 \d{2}:\d{2}$/);

  await page.locator('.hub-lang select').selectOption('en');
  await expect(dsTile.locator('.tile-value')).toHaveText('Balance ¥223.30 · 2 keys');
  await expect(kimiTile.locator('.plan-detail')).toHaveText(/^As of [A-Z][a-z]{2} \d+, \d+:\d{2}\s?(AM|PM)$/);

  // HUB-DISP-2 on Live page: compact guidance card (no big empty chart box), no duplicate heading text, non-live working row keeps working pill & tools!
  await page.locator('header.bar nav button').nth(1).click();
  await expect(page.locator('.plot-body')).toHaveCount(0);
  await expect(page.locator('.live-unavailable-card')).toContainText('No devices available for live view');
  await expect(page.locator('.live-unavailable-card')).toContainText('SwiftBar does not support live view');
  await expect(page.locator('.plot-heading p')).toHaveCount(0);
  const swiftRow = page.locator('.details .live-table a.device-row[href="#device=swift-mac&from=live"]');
  await expect(swiftRow.locator('.status-pill')).toHaveText('Working');
  await expect(swiftRow.locator('.status-detail')).toHaveText('Claude · Gemini · 2 sessions');
  await expect(swiftRow.locator('.status-reason')).toContainText('SwiftBar');

  // Single-device live page (`#device=swift-mac&from=live`): compact full-width HubDeviceHeader stacked above full-width HubDeviceNow, NO stats/plans!
  await swiftRow.click();
  await expect(page.locator('.hub-device-pair .device-header')).toBeVisible();
  await expect(page.locator('.hub-device-pair .now-section')).toBeVisible();
  await expect(page.locator('.hub-totals')).toHaveCount(0);
  await expect(page.locator('.stats')).toHaveCount(0);
  const pairMetrics = await page.evaluate(() => {
    const headEl = document.querySelector('.hub-device-pair .device-header')!;
    const head = headEl.getBoundingClientRect();
    const nowSecEl = document.querySelector('.hub-device-pair .now-section')!.getBoundingClientRect();
    const pair = document.querySelector('.hub-device-pair')!.getBoundingClientRect();
    const headCs = getComputedStyle(headEl);
    return {
      stackedFullWidth: nowSecEl.top >= head.bottom - 1,
      leftAlignDiff: Math.abs(nowSecEl.left - pair.left),
      rightAlignDiff: Math.abs(nowSecEl.right - pair.right),
      headFullWidthDiff: Math.abs(head.width - pair.width),
      wrapperBackdrop: headCs.backdropFilter || headCs.webkitBackdropFilter || 'none',
    };
  });
  expect(pairMetrics.stackedFullWidth).toBe(true);
  expect(pairMetrics.leftAlignDiff).toBeLessThanOrEqual(2);
  expect(pairMetrics.rightAlignDiff).toBeLessThanOrEqual(2);
  expect(pairMetrics.headFullWidthDiff).toBeLessThanOrEqual(2);
  expect(pairMetrics.wrapperBackdrop).toBe('none');
});

test('GITHUB-1: wide top-bar icon, narrow Display menu row, login page link, security attrs, popup target, and theme color', async ({ page, context }) => {
  test.setTimeout(120_000);
  const h = await hub(page);
  h.live = true;
  h.working = true;

  await context.route('https://github.com/**', (route) => route.fulfill({ status: 200, contentType: 'text/html', body: 'ok' }));

  // 1. Wide widths (1440, 1024, 760): rightmost 34px GitHub icon aligned with Share (<= 1px), fixed across Home/Live/Device.
  for (const width of [1440, 1024, 760]) {
    await page.setViewportSize({ width, height: 860 });
    await page.goto('/#l=zh');
    await expect(page.locator('.device-row')).toHaveCount(3);
    await expect(page.locator('header.bar')).toHaveAttribute('data-tier', 'wide');

    const gh = page.locator('header.bar a.github-link');
    await expect(gh).toBeVisible();
    await expect(gh).toHaveAttribute('href', 'https://github.com/timecatbit/starmeter');
    await expect(gh).toHaveAttribute('target', '_blank');
    await expect(gh).toHaveAttribute('rel', /noopener/);
    await expect(gh).toHaveAttribute('rel', /noreferrer/);
    await expect(gh).toHaveAttribute('referrerpolicy', 'no-referrer');
    await expect(gh).toHaveAttribute('aria-label', '在 GitHub 上查看 Starmeter（新窗口打开）');

    const metrics = await page.evaluate(() => {
      const share = document.querySelector<HTMLElement>('header.bar .share-btn')!.getBoundingClientRect();
      const link = document.querySelector<HTMLElement>('header.bar a.github-link')!.getBoundingClientRect();
      const bar = document.querySelector<HTMLElement>('header.bar')!.getBoundingClientRect();
      return {
        w: Math.round(link.width),
        h: Math.round(link.height),
        topDiff: Math.abs(link.top - share.top),
        afterShare: link.left >= share.right,
        barH: bar.height,
      };
    });
    expect([metrics.w, metrics.h]).toEqual([34, 34]);
    expect(metrics.topDiff, `w=${width} top alignment with share`).toBeLessThanOrEqual(1);
    expect(metrics.afterShare, `w=${width} GitHub is rightmost after share`).toBe(true);
    // TOP-ROOM-1: desktop unscrolled bar has +14px top room (86px); 760px narrow mouse bar has +8px (62px).
    expect(metrics.barH).toBeLessThanOrEqual(width >= 1000 ? 88 : 64);

    // Wide Appearance menu must NOT repeat the GitHub row.
    await page.locator('header.bar .look-btn').click();
    await expect(page.locator('.look-menu .look-github-link')).toHaveCount(0);
    await page.keyboard.press('Escape');
  }

  // Home -> Live -> Device keeps both nav and GitHub icon X position fixed!
  await page.setViewportSize({ width: 1440, height: 860 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row')).toHaveCount(3);
  const homePos = await page.evaluate(() => ({
    navX: document.querySelector('header.bar nav')!.getBoundingClientRect().x,
    ghX: document.querySelector('header.bar a.github-link')!.getBoundingClientRect().x,
  }));
  await page.locator('header.bar nav button').nth(1).click();
  await expect(page.locator('.plot h2')).toBeVisible();
  const livePos = await page.evaluate(() => ({
    navX: document.querySelector('header.bar nav')!.getBoundingClientRect().x,
    ghX: document.querySelector('header.bar a.github-link')!.getBoundingClientRect().x,
  }));
  await page.locator('.details .list a.device-row').first().click();
  await expect(page.locator('.device-header h1')).toBeVisible();
  const devPos = await page.evaluate(() => ({
    navX: document.querySelector('header.bar nav')!.getBoundingClientRect().x,
    ghX: document.querySelector('header.bar a.github-link')!.getBoundingClientRect().x,
  }));
  expect(Math.abs(homePos.navX - livePos.navX)).toBeLessThanOrEqual(1);
  expect(Math.abs(homePos.navX - devPos.navX)).toBeLessThanOrEqual(1);
  expect(Math.abs(homePos.ghX - livePos.ghX)).toBeLessThanOrEqual(1);
  expect(Math.abs(homePos.ghX - devPos.ghX)).toBeLessThanOrEqual(1);

  // Clicking opens a new window to the repository URL (intercepted offline).
  const [popup] = await Promise.all([
    context.waitForEvent('page'),
    page.locator('header.bar a.github-link').click(),
  ]);
  await popup.waitForLoadState('domcontentloaded');
  expect(popup.url()).toBe('https://github.com/timecatbit/starmeter');
  await popup.close();

  // Dark / Light / Sketch icon color matches adjacent share button (on Device Stats page), and sketch never applies wobble filter to GitHubMark.
  await page.goto('/#l=zh&device=Desktop');
  for (const theme of ['dark', 'light', 'sketch'] as const) {
    await page.evaluate((t) => localStorage.setItem('starmeter.stage.theme', t), theme);
    await page.reload();
    await expect(page.locator('header.bar a.github-link')).toBeVisible();
    // R13-20: wait for the device snapshot to restore .share-btn (replacing .share-slot) before reading computed color.
    await expect(page.locator('header.bar .share-btn')).toBeVisible();
    await expect.poll(async () => page.evaluate(() => {
      const ghEl = document.querySelector('header.bar a.github-link');
      const shareEl = document.querySelector('header.bar .share-btn');
      if (!ghEl || !shareEl) return false;
      return getComputedStyle(ghEl).color === getComputedStyle(shareEl).color;
    }), { message: `theme=${theme} matches share color` }).toBe(true);
    const filter = await page.locator('header.bar a.github-link svg').evaluate((el) => getComputedStyle(el).filter);
    expect(filter, `theme=${theme} no wobble filter`).toBe('none');
  }
  await page.evaluate(() => localStorage.setItem('starmeter.stage.theme', 'dark'));

  // 2. Narrow / Mid widths (759, 600, 440, 390, 320): no top-bar GitHub icon; Display menu last row fits 320px in zh/zh-Hant/en.
  for (const width of [759, 600, 440, 390, 320]) {
    await page.setViewportSize({ width, height: 640 });
    await page.goto('/#l=zh');
    await expect(page.locator('.device-row')).toHaveCount(3);
    await expect(page.locator('header.bar')).toHaveAttribute('data-tier', width < 440 ? 'narrow' : 'mid');
    await expect(page.locator('header.bar a.github-link')).toHaveCount(0);
  }
  for (const [langKey, visibleText, labelText] of [
    ['zh', '在 GitHub 上查看 Starmeter', '在 GitHub 上查看 Starmeter（新窗口打开）'],
    ['zh-Hant', '在 GitHub 上查看 Starmeter', '在 GitHub 上查看 Starmeter（新窗口打開）'],
    ['en', 'View Starmeter on GitHub', 'View Starmeter on GitHub (opens in a new window)'],
  ] as const) {
    await page.setViewportSize({ width: 320, height: 640 });
    await page.goto(`/#l=${langKey}`);
    await page.reload();
    await expect(page.locator('.device-row')).toHaveCount(3);
    await page.locator('header.bar .look-btn').click();
    const menu = page.locator('.look-menu.display-menu');
    await expect(menu).toBeVisible();
    const row = menu.locator('.look-github-link');
    await expect(row).toBeVisible();
    await expect(row.locator('.look-github-text')).toHaveText(visibleText);
    await expect(row).toHaveAttribute('aria-label', labelText);
    const box = (await menu.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(320.5);
    expect(box.y + box.height).toBeLessThanOrEqual(640.5);
    expect(await cutWords(page, '.look-menu.display-menu'), `320 ${langKey} menu textFits`).toEqual([]);
    await page.keyboard.press('Escape');
  }

  // 3. Hub password login page: 28px GitHub icon sits cleanly left of language select in zh and en.
  h.password = true;
  for (const langKey of ['zh', 'en'] as const) {
    await page.setViewportSize({ width: 1024, height: 700 });
    await page.goto(`/#l=${langKey}`);
    const loginGh = page.locator('.login-brand a.login-github');
    await expect(loginGh).toBeVisible();
    await expect(loginGh).toHaveAttribute('href', 'https://github.com/timecatbit/starmeter');
    await expect(loginGh).toHaveAttribute('referrerpolicy', 'no-referrer');
    const lm = await page.evaluate(() => {
      const gh = document.querySelector('.login-brand a.login-github')!.getBoundingClientRect();
      const sel = document.querySelector('.login-brand select')!.getBoundingClientRect();
      return { w: Math.round(gh.width), h: Math.round(gh.height), leftOfSelect: gh.right <= sel.left + 1 };
    });
    expect([lm.w, lm.h]).toEqual([28, 28]);
    expect(lm.leftOfSelect).toBe(true);
  }
});

test('TOP-ROOM-1 & R13-3/12/13/14/15: desktop top-bar room, coarse replay, statsTrouble decoupling, deep scroll restore, and popstate navigation', async ({ page }) => {
  // 1. TOP-ROOM-1: 1440 / 1100 unscrolled icon top = 33px (±1), scrolled .raised bar = 72px / icon top = 19px; 900 mouse = 21px.
  const h = await hub(page);
  h.deviceCount = 24;
  for (const width of [1440, 1100]) {
    await page.setViewportSize({ width, height: 800 });
    await page.goto('/#l=zh');
    await expect(page.locator('.stage.desk')).toBeVisible();
    await expect(page.locator('.device-row').first()).toBeVisible();
    const rest = await page.evaluate(() => ({
      iconTop: Math.round(document.querySelector('header.bar svg.app-icon')!.getBoundingClientRect().top),
      barTop: Math.round(document.querySelector('header.bar')!.getBoundingClientRect().top),
      barH: Math.round(document.querySelector('header.bar')!.getBoundingClientRect().height),
    }));
    expect(Math.abs(rest.iconTop - 33), `w=${width} unscrolled iconTop`).toBeLessThanOrEqual(1);
    expect(Math.abs(rest.barTop - 14), `w=${width} unscrolled barTop`).toBeLessThanOrEqual(1);
    expect(Math.abs(rest.barH - 72), `w=${width} unscrolled barH`).toBeLessThanOrEqual(1);

    await page.evaluate(() => { document.querySelector<HTMLElement>('.stage > .scroll')!.scrollTop = 260; });
    await expect(page.locator('header.bar.raised')).toBeVisible();
    await expect.poll(async () => page.evaluate(() => ({
      iconTop: Math.round(document.querySelector('header.bar svg.app-icon')!.getBoundingClientRect().top),
      barH: Math.round(document.querySelector('header.bar')!.getBoundingClientRect().height),
    }))).toEqual({ iconTop: 19, barH: 72 });
  }
  await page.setViewportSize({ width: 900, height: 800 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row').first()).toBeVisible();
  const midTop = await page.evaluate(() => Math.round(document.querySelector('header.bar svg.app-icon')!.getBoundingClientRect().top));
  expect(Math.abs(midTop - 21), '900px mouse desktop unscrolled iconTop').toBeLessThanOrEqual(1);

  // 2. R13-13 & R13-14 & R13-15: 24 devices expanded at 390x844 scrolled deep -> Device page -> `< 设备` restores deep scroll without fresh=1!
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh');
  await expect(page.locator('.fleet-more')).toBeVisible();
  await page.locator('.fleet-more').click();
  await expect(page.locator('.device-row')).toHaveCount(24);
  const deepScroll = await page.evaluate(() => {
    const sc = document.querySelector<HTMLElement>('.stage > .scroll')!;
    sc.scrollTop = 1200;
    return sc.scrollTop;
  });
  expect(deepScroll).toBeGreaterThan(800);
  const callsBeforeNav = h.calls.length;
  await page.locator('.device-row').last().click();
  await expect(page.locator('.device-card')).toBeVisible();
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.device-row')).toHaveCount(24);
  await expect.poll(async () => page.evaluate(() => Math.round(document.querySelector<HTMLElement>('.stage > .scroll')!.scrollTop))).toBeGreaterThan(deepScroll - 20);
  // R13-14: returning via `< 设备` (popstate) must NOT send `fresh=1`.
  const freshCallsAfterBack = h.calls.slice(callsBeforeNav).filter((p) => p.get('fresh') === '1');
  expect(freshCallsAfterBack.length).toBe(0);

  // 3. R13-12: snapshot 500 keeps top bar healthy (not red "连不上 Hub") and clears when switching to Live.
  await page.setViewportSize({ width: 1440, height: 800 });
  let failSnapshot = true;
  await page.route('**/api/v1/snapshot**', async (route) => {
    if (failSnapshot) return route.fulfill({ status: 500, body: '{}' });
    return route.fallback();
  });
  await page.goto('/#l=zh');
  await expect(page.locator('.hub-notice.stats-trouble')).toBeVisible();
  await expect(page.locator('header.bar .hub-health')).not.toHaveClass(/bad/);
  await page.locator('header.bar nav button').nth(1).click();
  await expect(page.locator('.hub-notice.stats-trouble')).toHaveCount(0);
  await expect(page.locator('header.bar .hub-health')).not.toHaveClass(/bad/);
  failSnapshot = false;

  // 4. R13-3: coarse 30s standby points spread cleanly at 100 tok/s (never spike to 545 tok/s).
  const coarseRate = await page.evaluate(async () => {
    const { LiveFeed } = await import('/src/lib/live.ts');
    const feed = new LiveFeed();
    feed.intervalMs = 2_000;
    const t0 = 1_765_000_000_000;
    feed.addParts(t0, new Map([['mba', { tokens: 1000, output: 1000, cost: 0 }]]), { perSource: true, coarse: true });
    feed.addParts(t0 + 30_000, new Map([['mba', { tokens: 4000, output: 4000, cost: 0 }]]), { perSource: true, coarse: true });
    return feed.rate(t0 + 31_000) ?? 0;
  });
  expect(coarseRate).toBeGreaterThan(95);
  expect(coarseRate).toBeLessThan(105);
});

/** Safari, turning the phone upright again, leaving the page as far down as its status bar: once the page is tall
 *  enough to be scrolled. Returns where the page was left (before it is put back). */
const leftDown = async () => {
  for (let i = 0; i < 20 && document.documentElement.scrollHeight < window.innerHeight + 100; i++) await new Promise(requestAnimationFrame);
  window.scrollTo(0, 59);
  return Math.round(window.scrollY);
};

test('on a phone the Hub scrolls the screen itself: the bar held at the top, the sky still, a device and back where it was, the tab to the top, a turn put right (用户：C的旋转效果最好，不过转过来之后莫名其妙的向下了一点)', async ({ page }) => {
  const resizeErrors: string[] = [];
  page.on('pageerror', error => { if (error.message.includes('ResizeObserver')) resizeErrors.push(error.message); });
  await page.addInitScript(() => { Object.defineProperty(navigator, 'maxTouchPoints', { configurable: true, get: () => 5 }); });
  await page.setViewportSize({ width: 390, height: 844 });
  const h = await hub(page);
  h.deviceCount = 24;
  await page.goto('/#l=zh');
  await expect(page.locator('.fleet-more')).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.classList.contains('page-scroll'))).toBe(true);
  await page.locator('.fleet-more').click();
  await expect(page.locator('.device-row')).toHaveCount(24);
  await page.evaluate(() => window.scrollTo(0, 1200));
  const deep = await page.evaluate(() => Math.round(window.scrollY));
  expect(deep).toBeGreaterThan(800);
  expect(await page.evaluate(() => ({
    bar: Math.round(document.querySelector('header.bar')!.getBoundingClientRect().top),
    sky: Math.round(document.querySelector('.stage .sky')!.getBoundingClientRect().top),
  }))).toEqual({ bar: 0, sky: 0 });
  // A device's page opens at its top; back, the list is where it was left.
  await page.locator('.device-row').last().click();
  await expect(page.locator('.device-card')).toBeVisible();
  await expect.poll(() => page.evaluate(() => Math.round(window.scrollY))).toBe(0);
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.device-row')).toHaveCount(24);
  await expect.poll(() => page.evaluate(() => Math.round(window.scrollY))).toBeGreaterThan(deep - 20);
  // 总览 pressed on 总览: to the top.
  await page.locator('header.bar nav button').first().click();
  await expect.poll(() => page.evaluate(() => Math.round(window.scrollY))).toBe(0);
  // On its side the Hub still scrolls the screen; upright again, Safari's little way down is put right.
  await page.setViewportSize({ width: 844, height: 390 });
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => document.documentElement.classList.contains('page-scroll'))).toBe(true);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(leftDown)).toBe(59);
  await expect.poll(() => page.evaluate(() => Math.round(window.scrollY))).toBe(0);
  await page.waitForTimeout(500);
  await page.evaluate(() => window.scrollTo(0, 300));
  await page.waitForTimeout(450);
  expect(await page.evaluate(() => Math.round(window.scrollY))).toBe(300);
  expect(resizeErrors).toEqual([]);
});

test('Hub services show rich gauges & per-key summaries inline, open read-only detail drawer, and reload without flashing empty device table', async ({ page }) => {
  let delaySnapshot = 0;
  await hub(page, {
    entriesOverride: (now) => [
      {
        label: 'Claude 订阅',
        module: 'claude-subscription',
        category: 'subscription',
        value: '本周已用 83%',
        usageLevel: 'warning',
        share: 0.83,
        shareLevel: 'warning',
        asOf: now - 30,
        reportedBy: ['Charles MBA'],
        gauges: [
          { label: '5 小时', used: 18, level: 'normal', place: 0 },
          { label: '本周', used: 83, level: 'warning', place: 1 },
        ],
        children: [
          { label: '5 小时', value: '已用 18%', detail: '重置于 18:00 · 比匀速少用 12%', children: [] },
          { label: '本周', value: '已用 83%', detail: '重置于 周五 08:00 · 比匀速多用 9%', usageLevel: 'warning', children: [] },
          { label: '本月回本', value: '4.2 倍', detail: '本月 API 等值 $84.00 ÷ 月费 $20', children: [] },
        ],
      },
      {
        label: 'DeepSeek API',
        module: 'deepseek',
        category: 'api',
        value: '余额 ¥223.30 (2)',
        usageLevel: 'normal',
        asOf: now - 30,
        reportedBy: ['Charles MBA', 'Linux Box'],
        children: [
          {
            label: '主账号',
            value: '余额 ¥180.00',
            children: [
              { label: '充值余额', value: '¥180.00', children: [] },
            ],
          },
          { label: '备用', value: '余额 ¥43.30', children: [] },
        ],
      },
    ],
  });

  await page.route('**/api/v1/snapshot**', async (route) => {
    if (delaySnapshot > 0) await new Promise((r) => setTimeout(r, delaySnapshot));
    return route.fallback();
  });

  await page.setViewportSize({ width: 1280, height: 860 });
  delaySnapshot = 350;
  await page.goto('/#l=zh');
  // While snapshot is still in flight (~150ms), Hub Home must NOT flash a half-rendered device table with `—`.
  await page.waitForTimeout(120);
  const earlyRows = await page.locator('.device-row').count();
  const earlyTotals = await page.locator('.hub-totals').count();
  if (earlyRows > 0) expect(earlyTotals).toBeGreaterThan(0);

  // Once both settle together: Totals + Devices + Fixed Breakdown + Rich Subscription & API cards appear cleanly.
  await expect(page.locator('.hub-totals')).toBeVisible();
  await expect(page.locator('.device-row')).toHaveCount(3);
  await expect(page.locator('.services-band .plan')).toHaveCount(1);
  await expect(page.locator('.services-band .plan .window')).toHaveCount(2);
  await expect(page.locator('.services-band .plan .plan-detail')).toContainText('重置于 18:00');
  await expect(page.locator('.services-band .tile .key-item')).toHaveCount(2);
  await expect(page.locator('.services-band .tile')).toContainText('主账号');
  await expect(page.locator('.services-band .tile')).toContainText('¥180.00');

  // Click subscription card -> detail drawer shows all windows, payback & reporting device; Escape closes.
  await page.locator('.services-band .plan').first().click();
  const sheet = page.locator('.sheet[role="dialog"]');
  await expect(sheet).toBeVisible();
  await expect(sheet).toContainText('Charles MBA');
  await expect(sheet).toContainText('4.2 倍');
  await expect(sheet).toContainText('比匀速多用 9%');
  await page.keyboard.press('Escape');
  await expect(sheet).toHaveCount(0);

  // Click API card -> detail drawer shows both named keys & reporting devices; backdrop click closes.
  await page.locator('.services-band .tile').first().click();
  await expect(sheet).toBeVisible();
  await expect(sheet).toContainText('主账号');
  await expect(sheet).toContainText('充值余额');
  await expect(sheet).toContainText('Linux Box');
  await page.locator('.sheet-backdrop').click({ position: { x: 10, y: 10 } });
  await expect(sheet).toHaveCount(0);
});

test('multi-account subscriptions show inline summary + per-account drawer sections and merged API keys show reporters', async ({ page }) => {
  await hub(page, {
    entriesOverride: (now) => [
      {
        label: 'Claude 订阅',
        module: 'claude-subscription',
        category: 'subscription',
        value: '本周已用 86%',
        usageLevel: 'warning',
        share: 0.86,
        shareLevel: 'warning',
        asOf: now - 20,
        reportedBy: ['Charles MBA', 'Linux Box'],
        accounts: [
          {
            fingerprint: 'acct:111111111111',
            label: '个人',
            value: '本周已用 86%',
            percent: 86,
            usageLevel: 'warning',
            asOf: now - 20,
            reportedBy: ['Charles MBA'],
            gauges: [
              { label: '5 小时', used: 40, level: 'normal', place: 0 },
              { label: '本周', used: 86, level: 'warning', place: 1 },
            ],
            children: [
              { label: '本周', value: '已用 86%', detail: '重置于 周五 20:00 · 比匀速多用 12%', children: [] },
            ],
          },
          {
            fingerprint: 'acct:222222222222',
            label: '公司',
            value: '本周已用 24%',
            percent: 24,
            usageLevel: 'normal',
            stale: true,
            switched: false,
            asOf: now - 600,
            reportedBy: ['Linux Box'],
            gauges: [
              { label: '5 小时', used: 10, level: 'normal', place: 0 },
              { label: '本周', used: 24, level: 'normal', place: 1 },
            ],
            children: [
              { label: '本周', value: '已用 24%', detail: '重置于 周日 08:00 · 与匀速持平', children: [] },
            ],
          },
          {
            fingerprint: 'acct:333333333333',
            label: '旧号',
            value: '本周已用 55%',
            percent: 55,
            usageLevel: 'normal',
            stale: false,
            switched: true,
            asOf: now - 3600,
            reportedBy: ['Charles MBA'],
            gauges: [{ label: '本周', used: 55, level: 'normal', place: 0 }],
            children: [],
          },
        ],
        children: [],
      },
      {
        label: 'DeepSeek API',
        module: 'deepseek',
        category: 'api',
        value: '余额 ¥365.00 (4)',
        usageLevel: 'normal',
        asOf: now - 15,
        reportedBy: ['Charles MBA', 'Linux Box'],
        children: [
          { label: '个人', value: '余额 ¥100.00', reportedBy: ['Charles MBA'], children: [] },
          { label: '共用', value: '余额 ¥55.00', reportedBy: ['Charles MBA', 'Linux Box'], children: [] },
          { label: '公司', value: '余额 ¥200.00', reportedBy: ['Linux Box'], children: [] },
          { label: '备用', value: '余额 ¥10.00', reportedBy: ['Linux Box'], children: [] },
        ],
      },
    ],
  });

  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto('/#l=zh');
  await expect(page.locator('.services-band .plan')).toHaveCount(1);
  const subCard = page.locator('.services-band .plan').first();
  await expect(subCard.locator('.acct-count')).toContainText('3 个账号');
  await expect(subCard.locator('.acct-item')).toHaveCount(2);
  await expect(subCard).toContainText('个人');
  await expect(subCard).toContainText('公司');
  // R14-10: 公司 has stale=true, switched=false -> must NOT render 已切换 tag on the home card!
  await expect(subCard.locator('.acct-tag')).toHaveCount(0);
  await subCard.getByRole('button', { name: '查看全部 3 个账号' }).click();
  await expect(subCard.locator('.acct-item')).toHaveCount(3);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await subCard.getByRole('button', { name: '收起' }).click();
  await expect(subCard.locator('.acct-item')).toHaveCount(2);

  await subCard.click();
  const sheet = page.locator('.sheet[role="dialog"]');
  await expect(sheet).toBeVisible();
  await expect(sheet.locator('.account-card')).toHaveCount(3);
  await expect(sheet).toContainText('比匀速多用 12%');
  await expect(sheet).toContainText('与匀速持平');
  // R14-10: ONLY the genuinely switched account (旧号) renders the 已切换 badge in the detail drawer.
  await expect(sheet.locator('.account-card .account-tag')).toHaveCount(1);
  await expect(sheet.locator('.account-card').nth(2)).toContainText('已切换');
  await expect(sheet.locator('.account-card').nth(1)).not.toContainText('已切换');
  await page.keyboard.press('Escape');
  await expect(sheet).toHaveCount(0);

  const api = page.locator('.services-band .tile').first();
  await expect(api.locator('.key-item')).toHaveCount(3);
  await api.getByRole('button', { name: '查看全部 4 个 Key' }).click();
  await expect(api.locator('.key-item')).toHaveCount(4);
  await expect(sheet).toHaveCount(0);
  await api.getByRole('button', { name: '收起' }).click();
  await expect(api.locator('.key-item')).toHaveCount(3);
  await api.click();
  await expect(sheet).toBeVisible();
  await expect(sheet).toContainText('上报设备 · Charles MBA、Linux Box');
  await page.keyboard.press('Escape');
});

test('auto-detects system/browser language and falls back to English for unsupported locales (Desktop & Hub)', async ({ browser }) => {
  const cases: Array<[string, string]> = [
    ['ja-JP', 'en'],
    ['fr-FR', 'en'],
    ['en-US', 'en'],
    ['zh-TW', 'zh-Hant'],
    ['zh-HK', 'zh-Hant'],
    ['zh-CN', 'zh-Hans'],
  ];
  for (const [locale, expectedHtmlLang] of cases) {
    // 1. Desktop panel / default web view without saved language
    const desktopCtx = await browser.newContext({ locale });
    const desktopPage = await desktopCtx.newPage();
    await desktopPage.goto('/');
    await expect(desktopPage.locator('html')).toHaveAttribute('lang', expectedHtmlLang);
    await desktopCtx.close();

    // 2. Hub web page without `#l=` or saved language
    const hubCtx = await browser.newContext({ locale });
    const hubPage = await hubCtx.newPage();
    await hub(hubPage);
    await hubPage.goto('/');
    await expect(hubPage.locator('html')).toHaveAttribute('lang', expectedHtmlLang);
    await hubCtx.close();
  }
});

test('R14-15: cutWords ignores left-column-only sticky elements for right-column text while still catching full-width sticky occlusion', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 600 });
  // Case 1: Left-column-only sticky chart beside right-column text -> 0 false positives.
  await page.setContent(`
    <style>
      body { margin: 0; }
      .stage { height: 500px; overflow-y: auto; display: grid; grid-template-columns: 500px 500px; gap: 20px; }
      .left-sticky { position: sticky; top: 0; height: 420px; background: #1e293b; color: #fff; }
      .right-col { display: flex; flex-direction: column; gap: 16px; }
      .card { height: 80px; background: #f1f5f9; color: #0f172a; padding: 12px; }
    </style>
    <div class="stage">
      <div><div class="left-sticky">Sticky Chart</div></div>
      <div class="right-col">
        <div class="card">Right Item 1</div>
        <div class="card">Right Item 2</div>
        <div class="card">Right Item 3</div>
        <div class="card">Right Item 4</div>
        <div class="card">Right Item 5</div>
        <div class="card">Right Item 6</div>
        <div class="card">Right Item 7</div>
      </div>
    </div>
  `);
  expect(await cutWords(page, '.stage')).toEqual([]);

  // Case 2: Full-width sticky bar taller than the viewport -> genuinely occludes scrolling content underneath.
  await page.setContent(`
    <style>
      body { margin: 0; }
      .stage { height: 400px; overflow-y: auto; }
      .full-sticky { position: sticky; top: 0; height: 390px; width: 100%; background: #1e293b; color: #fff; z-index: 2; }
      .body { padding: 12px; height: 900px; }
    </style>
    <div class="stage">
      <div class="full-sticky">Tall Full Sticky Bar</div>
      <div class="body"><p>Occluded Paragraph</p></div>
    </div>
  `);
  const issues = await cutWords(page, '.stage');
  expect(issues.some((line) => line.includes('Occluded Paragraph'))).toBe(true);
});

test('HUB-UX-01 & HUB-UX-02: 0/1/3(1-online)/12 devices, single-device deduplication & Live legend, narrow 320px English & long names', async ({ page }) => {
  const scenario = {
    mode: 'zero' as 'zero' | 'one' | 'three-one-online' | 'twelve',
    sendSample: false,
    sampleRate: 0,
  };
  const longName = 'Production-Ultra-Long-Workstation-Cluster-Node-Alpha-2026';
  const baseProvider = demo.dashboards.today.providers[0];

  const h = await hub(page, {
    devices: (now, todayDay) => {
      if (scenario.mode === 'zero') return [];
      if (scenario.mode === 'one') {
        return [{
          id: 'solo-mac',
          name: longName,
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: true,
          lastSeen: now,
          lastUsage: now - 15,
          state: 'working',
          runningSessions: 2,
          activeTools: ['claude'],
          outputRate: 36.4,
          next: 10,
          live: 'on',
          today: { day: todayDay, tokens: 180_000, outputTokens: 3200, requests: 18, costUsd: 2.34 },
        }];
      }
      if (scenario.mode === 'three-one-online') {
        return [
          {
            id: 'dev-online',
            name: longName,
            os: 'macos',
            arch: 'aarch64',
            version: '6.0.47',
            online: true,
            lastSeen: now,
            lastUsage: now - 10,
            state: 'working',
            runningSessions: 1,
            activeTools: ['claude'],
            outputRate: 24.5,
            next: 10,
            live: 'on',
            today: { day: todayDay, tokens: 120_000, outputTokens: 2000, requests: 12, costUsd: 1.50 },
          },
          {
            id: 'dev-zero',
            name: 'Idle Zero Box',
            os: 'linux',
            arch: 'x86_64',
            version: '6.0.47',
            online: false,
            lastSeen: now - 300,
            lastUsage: now - 60,
            state: 'idle',
            runningSessions: 0,
            activeTools: [],
            outputRate: 0,
            next: 10,
            live: 'off',
            today: { day: todayDay, tokens: 0, outputTokens: 0, requests: 0, costUsd: 0 },
          },
          {
            id: 'dev-never',
            name: 'Fresh Unsynced',
            os: 'linux',
            arch: 'x86_64',
            version: '6.0.47',
            online: false,
            lastSeen: now - 1200,
            lastUsage: 0,
            state: 'idle',
            runningSessions: 0,
            activeTools: [],
            outputRate: 0,
            next: 10,
            live: 'off',
          },
        ];
      }
      return Array.from({ length: 12 }, (_, i) => ({
        id: `node-${i + 1}`,
        name: i === 0 ? longName : `Cluster Node ${i + 1}`,
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.47',
        online: i < 4,
        lastSeen: i < 4 ? now : now - 3600,
        lastUsage: now - 30,
        state: i === 0 ? 'working' : 'idle',
        runningSessions: i === 0 ? 1 : 0,
        activeTools: i === 0 ? ['claude'] : [],
        outputRate: i === 0 ? 18.2 : 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 10_000 * (i + 1), outputTokens: 500, requests: i + 1, costUsd: 0.5 * (i + 1) },
      }));
    },
    dashboardOverride: () => {
      if (scenario.mode === 'zero') {
        return { providers: [], deviceList: [] };
      }
      if (scenario.mode === 'one') {
        return {
          providers: [{ ...baseProvider, tokens: 180_000, requests: 18, cost: 2.34, available: true, summaryIncluded: true }],
          deviceList: [{ id: 'solo-mac', name: longName, online: true, fresh: true, tokens: 180_000, requests: 18, costUsd: 2.34, todayHours: [] }],
        };
      }
      if (scenario.mode === 'three-one-online') {
        return {
          providers: [{ ...baseProvider, tokens: 120_000, requests: 12, cost: 1.50, available: true, summaryIncluded: true }],
          deviceList: [
            { id: 'dev-online', name: longName, online: true, fresh: true, tokens: 120_000, requests: 12, costUsd: 1.50, todayHours: [] },
            { id: 'dev-zero', name: 'Idle Zero Box', online: false, fresh: true, tokens: 0, requests: 0, costUsd: 0, todayHours: [] },
            { id: 'dev-never', name: 'Fresh Unsynced', online: false, fresh: false, tokens: 0, requests: 0, costUsd: null, todayHours: [] },
          ],
        };
      }
      return {
        providers: [{ ...baseProvider, tokens: 780_000, requests: 78, cost: 39.0, available: true, summaryIncluded: true }],
        deviceList: Array.from({ length: 12 }, (_, i) => ({
          id: `node-${i + 1}`,
          name: i === 0 ? longName : `Cluster Node ${i + 1}`,
          online: i < 4,
          fresh: true,
          tokens: 10_000 * (i + 1),
          requests: i + 1,
          costUsd: 0.5 * (i + 1),
          todayHours: [],
        })),
      };
    },
  });
  h.live = true;
  h.working = true;

  // 1. 0 devices: Overview shows empty state without figures/quotas; Live shows `暂无设备上报` without chart.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.hub-nav button').first()).toHaveText('总览');
  await expect(page.locator('.hub-totals')).toHaveCount(0);
  await expect(page.locator('.services-band')).toHaveCount(0);
  await expect(page.locator('.fleet .fleet-empty')).toBeVisible();
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page.locator('.empty-card')).toContainText('暂无设备上报');
  await expect(page.locator('section.plot canvas')).toHaveCount(0);

  // 2. 1 device: the Overview's table as for many, every column there (用户：还没原来有信息量);
  //    Live legend shows single curve labeled with device name (not `总量` + device).
  scenario.mode = 'one';
  await page.goto('/#l=zh');
  await page.reload();
  await expect(page.locator('.hub-totals')).toBeVisible();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  const soloRow = page.locator('.fleet-table a.device-row');
  await expect(soloRow).toHaveCount(1);
  await expect(soloRow.locator('.col-cost')).toHaveCount(1);
  await expect(soloRow.locator('.col-tokens')).toHaveCount(1);
  await expect(soloRow).not.toContainText('Token/s');

  // Live page with 1 device: legend has 1 entry with device name, no `总量` duplicate.
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page.locator('.plot .legend li')).toHaveCount(1);
  await expect(page.locator('.plot .legend li').first()).toContainText(longName);
  await expect(page.locator('.plot .legend')).not.toContainText('总量');

  // Mobile 320px in English with long device name: zero overflow, single-device card omits period cost/tokens.
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto('/#l=en');
  await page.reload();
  await expect(page.locator('.hub-nav button').first()).toHaveText('Overview');
  await expect(page.locator('.details-title')).toHaveText('Usage breakdown');
  await expect(page.locator('.latest-title')).toHaveText('Latest status');
  await expect(page.locator('.fleet-cards a.device-row .mob-cost')).toHaveCount(1);
  const soloOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(soloOverflow).toBeLessThanOrEqual(1);

  // 3. 3 devices (only 1 online): still uses multi-device table (`今天费用`), true zero (`$0.00`/`0`) vs never-uploaded (`—`).
  scenario.mode = 'three-one-online';
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await page.reload();
  await expect(page.locator('.fleet-head-row .col-tools')).toHaveText('常用工具');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天费用');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  const zeroRow = page.locator('a.device-row[href="#device=dev-zero"]');
  const neverRow = page.locator('a.device-row[href="#device=dev-never"]');
  await expect(zeroRow.locator('.col-cost')).toHaveText('$0.00');
  await expect(zeroRow.locator('.col-tokens .tok-val')).toHaveText('0');
  await expect(neverRow.locator('.col-cost')).toHaveText('—');
  await expect(neverRow.locator('.col-tokens .tok-val')).toHaveText('—');

  // Mobile 320px English with 3 devices + long name: zero overflow, status/speed/amount/chevron all remain visible inside viewport.
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto('/#l=en');
  await page.reload();
  await expect(page.locator('.fleet-cards a.device-row')).toHaveCount(3);
  const multi320 = await page.evaluate(() => {
    const row = document.querySelector<HTMLElement>('.fleet-cards a.device-row')!;
    const rect = row.getBoundingClientRect();
    const go = row.querySelector<HTMLElement>('.go')!.getBoundingClientRect();
    const pill = row.querySelector<HTMLElement>('.status-pill')!.getBoundingClientRect();
    const cost = row.querySelector<HTMLElement>('.mob-cost')!.getBoundingClientRect();
    return {
      overflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      goInside: go.right <= rect.right + 1 && go.width > 0,
      pillInside: pill.right <= rect.right + 1 && pill.width > 0,
      costInside: cost.right <= rect.right + 1 && cost.width > 0,
    };
  });
  expect(multi320.overflow).toBeLessThanOrEqual(1);
  expect(multi320.goInside).toBe(true);
  expect(multi320.pillInside).toBe(true);
  expect(multi320.costInside).toBe(true);

  // 4. 12 devices (> fold limit): folds cleanly and expands in place.
  scenario.mode = 'twelve';
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await page.reload();
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(10);
  await page.locator('.fleet-more').click();
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(12);
});

test('HUB-UX-01, HUB-UX-03, HUB-UX-04: range/grouping scope, Device Detail order + collapsible activity, context restore, and confirmed vs stale exhausted quota alert', async ({ page }) => {
  const nowSec = Math.floor(Date.now() / 1000);
  const baseProvider = demo.dashboards.today.providers[0];
  const alertState = { staleMode: false };

  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'mac-main',
        name: 'Studio Mac',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 15,
        state: 'working',
        runningSessions: 2,
        activeTools: ['claude'],
        outputRate: 51.3,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 240_000, outputTokens: 5000, requests: 24, costUsd: 3.20 },
      },
      {
        id: 'linux-box',
        name: 'Linux Runner',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 30,
        state: 'idle',
        runningSessions: 0,
        activeTools: [],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 60_000, outputTokens: 1000, requests: 6, costUsd: 0.80 },
      },
    ],
    dashboardOverride: (params) => {
      const r = params.get('range') ?? 'today';
      const g = params.get('group') ?? 'tool';
      const label = r === '7d' ? '近 7 天' : r === 'yesterday' ? '昨天' : '今天';
      const mult = r === '7d' ? 7 : r === 'yesterday' ? 2 : 1;
      return {
        rangeKey: r,
        rangeLabel: label,
        grouping: g,
        groupings: [
          { key: 'tool', label: '工具' },
          { key: 'model', label: '模型' },
        ],
        providers: [
          {
            ...baseProvider,
            id: 'claude',
            name: 'Claude',
            tokens: 300_000 * mult,
            requests: 30 * mult,
            cost: 4.0 * mult,
            available: true,
            summaryIncluded: true,
          },
        ],
        cards: g === 'model'
          ? [{ ...baseProvider, id: 'claude-opus-4-6', name: 'claude-opus-4-6', tokens: 300_000 * mult, requests: 30 * mult, cost: 4.0 * mult, available: true, summaryIncluded: true }]
          : undefined,
        deviceList: [
          { id: 'mac-main', name: 'Studio Mac', online: true, fresh: true, tokens: 240_000 * mult, requests: 24 * mult, costUsd: 3.20 * mult, todayHours: [0, 1000, 2000] },
          { id: 'linux-box', name: 'Linux Runner', online: true, fresh: true, tokens: 60_000 * mult, requests: 6 * mult, costUsd: 0.80 * mult, todayHours: [0, 500, 0] },
        ],
      };
    },
    entriesOverride: () => [
      {
        module: 'claude-subscription',
        category: 'subscription',
        label: 'Claude 订阅',
        value: '本周已用 100%',
        usageLevel: 'critical',
        share: 1,
        asOf: alertState.staleMode ? nowSec - 7200 : nowSec - 60,
        gauges: [
          { label: '5 小时', used: 42, level: 'normal', place: 0 },
          { label: '本周', used: 100, level: 'critical', place: 1 },
        ],
        children: [
          { label: '本周', value: '已用 100%', detail: '重置于 周一 08:00', children: [] },
        ],
      },
      {
        module: 'chatgpt',
        category: 'subscription',
        label: 'ChatGPT',
        value: '本周已用 68%',
        usageLevel: 'normal',
        share: 0.68,
        asOf: alertState.staleMode ? nowSec - 7200 : nowSec - 45,
        gauges: [
          { label: '5 小时', used: 100, level: 'critical', place: 0 },
          { label: '本周', used: 68, level: 'normal', place: 1 },
        ],
        children: [
          { label: '5 小时', value: '已用 100%', detail: '重置于 16:00', children: [] },
        ],
      },
    ],
    events: (now) => [
      { seq: 1, t: now - 300, device: 'mac-main', name: 'Studio Mac', kind: 'online', tools: [] },
      { seq: 2, t: now - 240, device: 'mac-main', name: 'Studio Mac', kind: 'working', tools: ['claude'] },
      { seq: 3, t: now - 180, device: 'mac-main', name: 'Studio Mac', kind: 'idle', tools: [] },
      { seq: 4, t: now - 60, device: 'mac-main', name: 'Studio Mac', kind: 'working', tools: ['claude', 'codex'] },
    ],
  });
  h.live = true;
  h.working = true;

  // 1. Overview (Desktop 1440x900): confirmed exhausted alerts right below totals, clickable into detail drawer!
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  const alertBar = page.locator('.exhausted-bar');
  await expect(alertBar).toBeVisible();
  await expect(alertBar).toContainText('Claude 本周额度已用完');
  await expect(alertBar).toContainText('ChatGPT 5 小时 额度已用完');
  const alertPos = await page.evaluate(() => {
    const totals = document.querySelector('.hub-totals')!.getBoundingClientRect();
    const bar = document.querySelector('.exhausted-bar')!.getBoundingClientRect();
    const fleet = document.querySelector('.hub-fleet')!.getBoundingClientRect();
    return { belowTotals: bar.top >= totals.bottom - 1, aboveFleet: bar.bottom <= fleet.top + 1 };
  });
  expect(alertPos.belowTotals).toBe(true);
  expect(alertPos.aboveFleet).toBe(true);

  // Clicking alert opens Claude subscription detail drawer directly.
  await alertBar.getByRole('button', { name: /Claude 本周额度已用完/ }).click();
  await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
  await expect(page.locator('.sheet[role="dialog"]')).toContainText('Claude');
  await page.keyboard.press('Escape');
  await expect(page.locator('.sheet[role="dialog"]')).toHaveCount(0);

  // 2. Range switching (`今天` -> `近 7 天` -> `昨天`) + grouping (`工具` -> `模型`) with 1 tool:
  //    Share ring (`工具占比`) stays visible; `用量明细` + `工具 / 模型` stay together; `最新状态` keeps `本周已用`.
  await expect(page.locator('.stats-a .shares')).toHaveCount(1);
  await expect(page.locator('.stats-b .details-head .details-title')).toHaveText('用量明细');
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('近 7 天费用');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '昨天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('昨天费用');
  await expect(page.locator('.services-band .latest-title')).toHaveText('最新状态');
  await expect(page.locator('.services-band .plan').first()).toContainText('本周已用');

  // Switch back to `近 7 天` and switch grouping to `模型`: left ring stays `工具占比`, right list shows model card.
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true }).click();
  await page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true }).click();
  await expect(page.locator('.stats-a .shares')).toContainText('工具占比');
  await expect(page.locator('.stats-b .card')).toContainText('claude-opus-4-6');

  // 3. Enter Device Stats from Overview -> stats-only (NO live curve, NO activity); verify order: header -> totals -> stats -> services!
  await page.locator('a.device-row[href="#device=mac-main"]').click();
  await expect(page.locator('.device-header .back-btn')).toContainText('总览');
  await expect(page.locator('.now-section')).toHaveCount(0);
  await expect(page.locator('.hub-device-activity')).toHaveCount(0);
  for (const vp of [{ width: 1440, height: 900 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(vp);
    const statsOrder = await page.evaluate(() => {
      const y = (sel: string) => document.querySelector(sel)!.getBoundingClientRect().top;
      return {
        header: y('.device-header'),
        totals: y('.hub-totals'),
        stats: y('.stats'),
        services: y('.services-band'),
        overflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      };
    });
    expect(statsOrder.header, `vp=${vp.width} header < totals`).toBeLessThan(statsOrder.totals);
    expect(statsOrder.totals, `vp=${vp.width} totals < stats`).toBeLessThan(statsOrder.stats);
    expect(statsOrder.stats, `vp=${vp.width} stats < services`).toBeLessThan(statsOrder.services);
    expect(statsOrder.overflow, `vp=${vp.width} no overflow`).toBeLessThanOrEqual(1);
  }

  // Return via `‹ 总览` preserves `近 7 天` and `模型`!
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true })).toHaveAttribute('aria-checked', 'true');

  // Enter Single-Device Live from `实时` -> live-only (header -> now -> collapsible 2-item activity, NO stats/services), returning goes back to Live!
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page).toHaveURL(/view=live/);
  await page.locator('.details .live-table a.device-row[href="#device=mac-main&from=live"]').click();
  await expect(page.locator('.device-header .back-btn')).toContainText('实时');
  await expect(page.locator('.hub-totals')).toHaveCount(0);
  await expect(page.locator('.stats')).toHaveCount(0);
  await expect(page.locator('.services-band')).toHaveCount(0);
  for (const vp of [{ width: 1440, height: 900 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(vp);
    await expect(page.locator('.device-events-list .device-event')).toHaveCount(2);
    const toggleBtn = page.locator('.device-events .events-toggle');
    await expect(toggleBtn).toHaveText('查看全部 4 条动态');
    await toggleBtn.click();
    await expect(page.locator('.device-events-list .device-event')).toHaveCount(4);
    await expect(toggleBtn).toHaveText('收起');
    await toggleBtn.click();
    await expect(page.locator('.device-events-list .device-event')).toHaveCount(2);

    const liveOrder = await page.evaluate(() => {
      const y = (sel: string) => document.querySelector(sel)!.getBoundingClientRect().top;
      return {
        header: y('.device-header'),
        now: y('.now-section'),
        activity: y('.hub-device-activity'),
        overflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      };
    });
    expect(liveOrder.header, `live vp=${vp.width} header < now`).toBeLessThan(liveOrder.now);
    expect(liveOrder.now, `live vp=${vp.width} now < activity`).toBeLessThan(liveOrder.activity);
    expect(liveOrder.overflow, `live vp=${vp.width} no overflow`).toBeLessThanOrEqual(1);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator('.device-header .back-btn').click();
  await expect(page).toHaveURL(/view=live/);

  // 4. Stale / old-cache readings (`asOf` > 10 min ago): exhausted alert stays completely quiet!
  alertState.staleMode = true;
  await page.goto('/#l=zh');
  await page.reload();
  await expect(page.locator('.services-band .plan').first()).toContainText('截至');
  await expect(page.locator('.exhausted-bar')).toHaveCount(0);
});

test('HUB-UX-R1 & HUB-UX-R2: Device Detail filter does not overwrite Overview on back/popstate, and Fleet Live checks rate readiness per device', async ({ page }) => {
  const baseProvider = demo.dashboards.today.providers[0];
  let liveTick = 0;

  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-a',
        name: 'Mac Alpha',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 1,
        activeTools: ['claude'],
        outputRate: 40,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 10, costUsd: 10 },
      },
      {
        id: 'dev-b',
        name: 'Mac Beta',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 1,
        activeTools: ['codex'],
        outputRate: 30,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 80_000, outputTokens: 1500, requests: 8, costUsd: 8 },
      },
      {
        id: 'dev-c',
        name: 'Linux Gamma',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 1,
        activeTools: ['gemini'],
        outputRate: 0,
        next: 10,
        live: 'on',
        today: { day: todayDay, tokens: 50_000, outputTokens: 500, requests: 5, costUsd: 5 },
      },
    ],
    dashboardOverride: (params) => {
      const r = params.get('range') ?? 'today';
      const g = params.get('group') ?? 'tool';
      const dev = params.get('device');
      const costAll = r === 'all' ? 210 : r === 'yesterday' ? 18 : 23;
      const costA = r === 'all' ? 70 : r === 'yesterday' ? 6 : 10;
      const cost = dev === 'dev-a' ? costA : costAll;
      return {
        rangeKey: r,
        rangeLabel: r === 'all' ? '全部' : r === 'yesterday' ? '昨天' : '今天',
        grouping: g,
        groupings: [
          { key: 'tool', label: '工具' },
          { key: 'model', label: '模型' },
        ],
        providers: [{ ...baseProvider, tokens: cost * 10_000, requests: cost, cost, available: true, summaryIncluded: true }],
        cards: g === 'model'
          ? [{ ...baseProvider, id: 'claude-opus-4-6', name: 'claude-opus-4-6', tokens: cost * 10_000, requests: cost, cost, available: true, summaryIncluded: true }]
          : undefined,
        deviceList: [
          { id: 'dev-a', name: 'Mac Alpha', online: true, fresh: true, tokens: costA * 10_000, requests: costA, costUsd: costA, todayHours: [] },
          { id: 'dev-b', name: 'Mac Beta', online: true, fresh: true, tokens: 80_000, requests: 8, costUsd: 8, todayHours: [] },
          { id: 'dev-c', name: 'Linux Gamma', online: true, fresh: true, tokens: 50_000, requests: 5, costUsd: 5, todayHours: [] },
        ],
      };
    },
    points: (now) => {
      liveTick++;
      // A has 2+ cumulative output samples (positive rate);
      // B only gets a rate-only heartbeat (no cumulative output/outputs -> MUST stay `—`, never `0`);
      // C gets 2 identical cumulative output samples (genuinely measured 0 -> MUST show `0 Token/s`).
      const pts: { t: number; sampleAt?: number; device: string; rate: number; tools: Record<string, number>; output?: number }[] = [
        { t: now - 4, sampleAt: now - 4, device: 'dev-a', rate: 40, tools: { claude: 40 }, output: 1000 },
        { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1100 + liveTick * 20 },
        { t: now - 2, sampleAt: now - 2, device: 'dev-b', rate: 30, tools: { codex: 30 } },
        { t: now - 4, sampleAt: now - 4, device: 'dev-c', rate: 0, tools: {}, output: 500 },
        { t: now - 2, sampleAt: now - 2, device: 'dev-c', rate: 0, tools: {}, output: 500 },
      ];
      return pts;
    },
  });
  h.live = true;
  h.working = true;

  // 1. HUB-UX-R1 on Desktop (1440) and Mobile (390):
  for (const vp of [{ width: 1440, height: 900 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(vp);
    await page.goto('/#l=zh');
    await page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true }).click();
    await page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true }).click();
    await expect(page.locator('.hub-totals .amount')).toContainText('$210.00');

    // Enter Device A -> inherits `全部 / 模型` ($70).
    await page.locator('a.device-row[href="#device=dev-a"]').click();
    await expect(page.locator('.device-header h1')).toContainText('Mac Alpha');
    await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.hub-totals .amount')).toContainText('$70.00');

    // Change Device A to `昨天 / 工具` ($6).
    await page.locator('.hub-totals .ranges').getByRole('radio', { name: '昨天', exact: true }).click();
    await page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '工具', exact: true }).click();
    await expect(page.locator('.hub-totals .amount')).toContainText('$6.00');

    // Return via in-app `< 总览` -> Overview MUST still be `全部 / 模型` ($210)!
    await page.locator('.device-header .back-btn').click();
    await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.hub-totals .amount')).toContainText('$210.00');

    // Browser Forward back to Device A -> restores Device A's `昨天 / 工具` ($6); Browser Back -> restores Overview `全部 / 模型` ($210)!
    await page.goForward();
    await expect(page.locator('.device-header h1')).toContainText('Mac Alpha');
    await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '昨天', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.hub-totals .amount')).toContainText('$6.00');
    await page.goBack();
    await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true })).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.hub-totals .amount')).toContainText('$210.00');
  }

  // 2. HUB-UX-R2 on Fleet Live: A has measured positive rate, B (rate-only / no cumulative sample) shows `—`, C (2 equal samples) shows `0 Token/s`!
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page.locator('.details .live-table a.device-row')).toHaveCount(3);
  const rowA = page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate');
  const rowB = page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate');
  const rowC = page.locator('.details .live-table a.device-row[href="#device=dev-c&from=live"] .col-live-rate');
  await expect(rowA).toContainText('Token/s');
  await expect(rowA).not.toContainText('—');
  await expect(rowB).toHaveText('—');
  await expect(rowC).toContainText('0 Token/s');
});

test('HUB-UX-R3, HUB-UX-R4, HUB-UX-R5: exact 100% exhaustion threshold, offline reporter silence, and mobile collapsible multi-alert bar', async ({ page }) => {
  const nowSec = Math.floor(Date.now() / 1000);
  const baseProvider = demo.dashboards.today.providers[0];
  const cfg = {
    mode: 'threshold' as 'threshold' | 'sole-offline' | 'mixed-reporters' | 'four-alerts' | 'one-long',
  };

  await hub(page, {
    devices: (now, todayDay) => {
      if (cfg.mode === 'sole-offline') {
        return [{
          id: 'solo-off',
          name: 'Offline Mac',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: false,
          lastSeen: now - 30,
          lastUsage: now - 30,
          state: 'idle',
          runningSessions: 0,
          activeTools: [],
          outputRate: 0,
          next: 10,
          live: 'off',
          today: { day: todayDay, tokens: 10_000, outputTokens: 500, requests: 5, costUsd: 1 },
        }];
      }
      return [
        {
          id: 'dev-off',
          name: 'Offline Mac',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: false,
          lastSeen: now - 30,
          lastUsage: now - 30,
          state: 'idle',
          runningSessions: 0,
          activeTools: [],
          outputRate: 0,
          next: 10,
          live: 'off',
          today: { day: todayDay, tokens: 10_000, outputTokens: 500, requests: 5, costUsd: 1 },
        },
        {
          id: 'dev-on',
          name: 'Online Studio',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: true,
          lastSeen: now,
          lastUsage: now - 15,
          state: 'working',
          runningSessions: 1,
          activeTools: ['claude'],
          outputRate: 25,
          next: 10,
          live: 'on',
          today: { day: todayDay, tokens: 20_000, outputTokens: 800, requests: 8, costUsd: 2 },
        },
      ];
    },
    dashboardOverride: () => ({
      providers: [{ ...baseProvider, tokens: 30_000, requests: 13, cost: 3, available: true, summaryIncluded: true }],
    }),
    entriesOverride: () => {
      if (cfg.mode === 'threshold') {
        return [
          // Single-account gauge at 99.6% -> MUST NOT alert!
          {
            module: 'claude-subscription',
            category: 'subscription',
            label: 'Claude 订阅',
            value: '本周已用 100%',
            usageLevel: 'critical',
            share: 0.996,
            asOf: nowSec - 30,
            reportedBy: ['Online Studio'],
            gauges: [{ label: '本周', used: 99.6, level: 'critical', place: 1 }],
            children: [],
          },
          // Multi-account: 99.5% & 99.9% MUST NOT alert; 100% MUST alert!
          {
            module: 'chatgpt',
            category: 'subscription',
            label: 'ChatGPT',
            value: '2 个账号',
            usageLevel: 'critical',
            asOf: nowSec - 30,
            reportedBy: ['Online Studio'],
            accounts: [
              { fingerprint: 'a1', label: 'A995', value: '本周已用 99.5%', percent: 99.5, usageLevel: 'critical', asOf: nowSec - 30, reportedBy: ['Online Studio'] },
              { fingerprint: 'a2', label: 'A999', value: '本周已用 99.9%', percent: 99.9, usageLevel: 'critical', asOf: nowSec - 30, reportedBy: ['Online Studio'], gauges: [{ label: '本周', used: 99.9, level: 'critical', place: 1 }] },
              { fingerprint: 'a3', label: 'Full', value: '本周已用 100%', percent: 100, usageLevel: 'critical', asOf: nowSec - 30, reportedBy: ['Online Studio'], gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }] },
            ],
            children: [],
          },
          // Summary-only (no gauges) at 99.9% -> MUST NOT alert!
          {
            module: 'cursor-subscription',
            category: 'subscription',
            label: 'Grok Build 订阅',
            value: '已用 99.9%',
            usageLevel: 'critical',
            share: 0.999,
            asOf: nowSec - 30,
            reportedBy: ['Online Studio'],
            children: [],
          },
          // Summary-only (no gauges) at 100% -> MUST alert!
          {
            module: 'gemini-subscription',
            category: 'subscription',
            label: 'Gemini 订阅',
            value: '本周已用 100%',
            usageLevel: 'critical',
            share: 1,
            asOf: nowSec - 30,
            reportedBy: ['Online Studio'],
            children: [],
          },
        ];
      }
      if (cfg.mode === 'sole-offline') {
        return [{
          module: 'claude-subscription',
          category: 'subscription',
          label: 'Claude 订阅',
          value: '本周已用 100%',
          usageLevel: 'critical',
          share: 1,
          asOf: nowSec - 30,
          reportedBy: ['Offline Mac'],
          gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
          children: [],
        }];
      }
      if (cfg.mode === 'mixed-reporters') {
        return [
          // Only reported by offline device -> MUST be silent!
          {
            module: 'claude-subscription',
            category: 'subscription',
            label: 'Claude 订阅',
            value: '本周已用 100%',
            usageLevel: 'critical',
            share: 1,
            asOf: nowSec - 30,
            reportedBy: ['Offline Mac'],
            gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
            children: [],
          },
          // Confirmed by both offline and online device -> MUST alert!
          {
            module: 'gemini-subscription',
            category: 'subscription',
            label: 'Gemini 订阅',
            value: '本周已用 100%',
            usageLevel: 'critical',
            share: 1,
            asOf: nowSec - 30,
            reportedBy: ['Offline Mac', 'Online Studio'],
            gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
            children: [],
          },
          // Multi-account: offline account silent, online account alerts!
          {
            module: 'chatgpt',
            category: 'subscription',
            label: 'ChatGPT',
            value: '2 个账号',
            usageLevel: 'critical',
            asOf: nowSec - 30,
            accounts: [
              { fingerprint: 'off', label: 'OffAcct', value: '本周已用 100%', percent: 100, usageLevel: 'critical', asOf: nowSec - 30, reportedBy: ['Offline Mac'] },
              { fingerprint: 'on', label: 'OnAcct', value: '本周已用 100%', percent: 100, usageLevel: 'critical', asOf: nowSec - 30, reportedBy: ['Online Studio'] },
            ],
            children: [],
          },
        ];
      }
      if (cfg.mode === 'one-long') {
        return [{
          module: 'claude-subscription',
          category: 'subscription',
          label: 'Ultra-Long-Enterprise-Workspace-Claude-Subscription',
          value: '本周已用 100%',
          usageLevel: 'critical',
          share: 1,
          asOf: nowSec - 30,
          reportedBy: ['Online Studio'],
          gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
          children: [],
        }];
      }
      // four-alerts: 4 confirmed 100% subscriptions including a long service name
      return [
        { module: 'claude-subscription', category: 'subscription', label: 'Claude 订阅', value: '本周已用 100%', usageLevel: 'critical', share: 1, asOf: nowSec - 30, reportedBy: ['Online Studio'], gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }], children: [] },
        { module: 'chatgpt', category: 'subscription', label: 'ChatGPT', value: '本周已用 60%', usageLevel: 'normal', share: 0.6, asOf: nowSec - 30, reportedBy: ['Online Studio'], gauges: [{ label: '5 小时', used: 100, level: 'critical', place: 0 }, { label: '本周', used: 60, level: 'normal', place: 1 }], children: [] },
        { module: 'gemini-subscription', category: 'subscription', label: 'Gemini 订阅', value: '本周已用 100%', usageLevel: 'critical', share: 1, asOf: nowSec - 30, reportedBy: ['Online Studio'], gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }], children: [] },
        { module: 'cursor-subscription', category: 'subscription', label: 'Ultra-Long-Cursor-Enterprise-Team 订阅', value: '已用 100%', usageLevel: 'critical', share: 1, asOf: nowSec - 30, reportedBy: ['Online Studio'], children: [] },
      ];
    },
  });

  // 1. HUB-UX-R3: 99.5/99.6/99.9 do NOT trigger alert; only exact 100% triggers.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  const bar = page.locator('.exhausted-bar');
  await expect(bar).toBeVisible();
  await expect(bar).not.toContainText('Claude');
  await expect(bar).not.toContainText('A995');
  await expect(bar).not.toContainText('A999');
  await expect(bar).not.toContainText('Cursor');
  await expect(bar).toContainText('ChatGPT (Full) 本周额度已用完');
  await expect(bar).toContainText('Gemini 本周额度已用完');

  // 2. HUB-UX-R4 (sole offline device): bottom card stays visible, homepage alert is silent!
  cfg.mode = 'sole-offline';
  await page.reload();
  await expect(page.locator('.services-band .plan').first()).toContainText('Claude');
  await expect(page.locator('.exhausted-bar')).toHaveCount(0);

  // 3. HUB-UX-R4 (mixed online + offline reporters, including per-account check):
  cfg.mode = 'mixed-reporters';
  await page.reload();
  await expect(bar).toBeVisible();
  await expect(bar).not.toContainText('Claude');
  await expect(bar).not.toContainText('OffAcct');
  await expect(bar).toContainText('Gemini 本周额度已用完');
  await expect(bar).toContainText('ChatGPT (OnAcct) 本周额度已用完');

  // 4. HUB-UX-R5 (4 alerts on 390px and 320px): 1 compact line `4 项订阅额度已用完` -> click expands 4 rows -> each opens detail drawer!
  cfg.mode = 'four-alerts';
  for (const vp of [{ width: 390, height: 844 }, { width: 320, height: 700 }]) {
    await page.setViewportSize(vp);
    await page.reload();
    const summaryBtn = page.locator('.exhausted-bar .exhausted-summary');
    await expect(summaryBtn).toHaveText('4 项订阅额度已用完');
    const collapsedBox = (await page.locator('.exhausted-bar').boundingBox())!;
    expect(collapsedBox.height, `collapsed 4-alert height at ${vp.width}`).toBeLessThanOrEqual(44);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(1);

    await summaryBtn.click();
    const rows = page.locator('.exhausted-bar .exhausted-row');
    await expect(rows).toHaveCount(4);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(1);

    // Clicking the 4th (long name) row opens its detail drawer directly!
    await rows.nth(3).click();
    await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
    await expect(page.locator('.sheet[role="dialog"]')).toContainText('Ultra-Long-Cursor-Enterprise-Team');
    await page.keyboard.press('Escape');
    await expect(page.locator('.sheet[role="dialog"]')).toHaveCount(0);
  }

  // 5. HUB-UX-R5 (1 long alert on 320px & 390px): single line directly opens detail drawer with zero overflow!
  cfg.mode = 'one-long';
  for (const vp of [{ width: 390, height: 844 }, { width: 320, height: 700 }]) {
    await page.setViewportSize(vp);
    await page.reload();
    const singleBtn = page.locator('.exhausted-bar .exhausted-single');
    await expect(singleBtn).toBeVisible();
    const box = (await page.locator('.exhausted-bar').boundingBox())!;
    expect(box.height, `single long alert height at ${vp.width}`).toBeLessThanOrEqual(44);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(1);
    await singleBtn.click();
    await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
    await page.keyboard.press('Escape');
  }
});

test('HUB-UX-R1..R5 follow-up: live offline transition, unified baseline/reconnect readiness, reload-on-detail back restore, and target account scroll', async ({ page, browser }) => {
  const nowSec = Math.floor(Date.now() / 1000);
  const baseProvider = demo.dashboards.today.providers[0];
  const state = {
    aOnline: true,
    bOnline: true,
    liveMode: 'single-one' as 'single-one' | 'single-two-equal' | 'single-two-inc' | 'two-online' | 'two-b-offline' | 'two-b-reconnected',
    eightAccounts: false,
  };
  let seqTick = 0;

  const h = await hub(page, {
    devices: (now, todayDay) => {
      if (state.liveMode.startsWith('single-')) {
        return [{
          id: 'dev-a',
          name: 'Mac Alpha',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: state.aOnline,
          lastSeen: state.aOnline ? now : now - 30,
          lastUsage: now - 10,
          state: 'working',
          runningSessions: 1,
          activeTools: ['claude'],
          outputRate: 20,
          next: 2,
          live: 'on',
          today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 10, costUsd: 10 },
        }];
      }
      return [
        {
          id: 'dev-a',
          name: 'Mac Alpha',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: state.aOnline,
          lastSeen: state.aOnline ? now : now - 30,
          lastUsage: now - 10,
          state: 'working',
          runningSessions: 1,
          activeTools: ['claude'],
          outputRate: 25,
          next: 2,
          live: 'on',
          today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 10, costUsd: 10 },
        },
        {
          id: 'dev-b',
          name: 'Linux Beta',
          os: 'linux',
          arch: 'x86_64',
          version: '6.0.47',
          online: state.bOnline,
          lastSeen: state.bOnline ? now : now - 30,
          lastUsage: now - 10,
          state: 'working',
          runningSessions: 1,
          activeTools: ['gemini'],
          outputRate: 15,
          next: 2,
          live: 'on',
          today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 10, costUsd: 10 },
        },
      ];
    },
    dashboardOverride: (params) => {
      const r = params.get('range') ?? 'today';
      const g = params.get('group') ?? 'tool';
      const dev = params.get('device');
      const cost = dev === 'dev-a' ? (r === 'all' ? 70 : r === 'yesterday' ? 6 : 10) : (r === 'all' ? 210 : r === 'yesterday' ? 18 : 20);
      return {
        rangeKey: r,
        rangeLabel: r === 'all' ? '全部' : r === 'yesterday' ? '昨天' : '今天',
        grouping: g,
        groupings: [{ key: 'tool', label: '工具' }, { key: 'model', label: '模型' }],
        providers: [{ ...baseProvider, tokens: cost * 10_000, requests: cost, cost, available: true, summaryIncluded: true }],
        cards: g === 'model'
          ? [{ ...baseProvider, id: 'claude-opus-4-6', name: 'claude-opus-4-6', tokens: cost * 10_000, requests: cost, cost, available: true, summaryIncluded: true }]
          : undefined,
        // Intentionally keep cached snapshot deviceList marking BOTH online even when status later flips A offline!
        deviceList: [
          { id: 'dev-a', name: 'Mac Alpha', online: true, fresh: true, tokens: 100_000, requests: 10, costUsd: 10, todayHours: [] },
          { id: 'dev-b', name: 'Linux Beta', online: true, fresh: true, tokens: 100_000, requests: 10, costUsd: 10, todayHours: [] },
        ],
      };
    },
    entriesOverride: () => {
      if (state.eightAccounts) {
        return [{
          module: 'claude-subscription',
          category: 'subscription',
          label: 'Claude 订阅',
          value: '8 个账号',
          usageLevel: 'critical',
          asOf: nowSec - 20,
          reportedBy: ['Mac Alpha'],
          accounts: Array.from({ length: 8 }, (_, i) => ({
            fingerprint: `acct-${i + 1}`,
            label: `Account ${i + 1}`,
            value: '本周已用 100%',
            percent: 100,
            usageLevel: 'critical' as const,
            asOf: nowSec - 20,
            reportedBy: ['Mac Alpha'],
            gauges: [
              { label: '5 小时', used: 50, level: 'normal' as const, place: 0 },
              { label: '本周', used: 100, level: 'critical' as const, place: 1 },
            ],
            children: [
              { label: '本周', value: '已用 100%', detail: '重置于 周一 08:00', children: [] },
            ],
          })),
          children: [],
        }];
      }
      return [
        {
          module: 'claude-subscription',
          category: 'subscription',
          label: 'Claude 订阅',
          value: '本周已用 100%',
          usageLevel: 'critical',
          share: 1,
          asOf: nowSec - 20,
          reportedBy: ['Mac Alpha'],
          gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
          children: [],
        },
        {
          module: 'gemini-subscription',
          category: 'subscription',
          label: 'Gemini 订阅',
          value: '本周已用 100%',
          usageLevel: 'critical',
          share: 1,
          asOf: nowSec - 20,
          reportedBy: ['Linux Beta'],
          gauges: [{ label: '本周', used: 100, level: 'critical', place: 1 }],
          children: [],
        },
      ];
    },
    points: (now) => {
      seqTick++;
      if (state.liveMode === 'single-one') {
        // Only 1 cumulative baseline sample -> headline, row, and device detail must ALL show `—`!
        return seqTick === 1 ? [{ t: now - 1, sampleAt: now - 1, device: 'dev-a', rate: 0, tools: {}, output: 1000 }] : [];
      }
      if (state.liveMode === 'single-two-equal') {
        return [
          { t: now - 4, sampleAt: now - 4, device: 'dev-a', rate: 0, tools: {}, output: 1000 },
          { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 0, tools: {}, output: 1000 },
        ];
      }
      if (state.liveMode === 'single-two-inc') {
        return [
          { t: now - 4, sampleAt: now - 4, device: 'dev-a', rate: 0, tools: {}, output: 1000 },
          { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1200 },
        ];
      }
      if (state.liveMode === 'two-online') {
        return [
          { t: now - 4, sampleAt: now - 4, device: 'dev-a', rate: 20, tools: { claude: 20 }, output: 1000 },
          { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 30, tools: { claude: 30 }, output: 1060 + seqTick * 10 },
          { t: now - 4, sampleAt: now - 4, device: 'dev-b', rate: 15, tools: { gemini: 15 }, output: 500 },
          { t: now - 2, sampleAt: now - 2, device: 'dev-b', rate: 25, tools: { gemini: 25 }, output: 550 + seqTick * 10 },
        ];
      }
      if (state.liveMode === 'two-b-offline') {
        return [
          { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 30, tools: { claude: 30 }, output: 1120 + seqTick * 10 },
        ];
      }
      // two-b-reconnected: B comes back online with same ID and sends ONLY a rate-only heartbeat (no cumulative output) while A keeps reporting!
      return [
        { t: now - 2, sampleAt: now - 2, device: 'dev-a', rate: 30, tools: { claude: 30 }, output: 1200 + seqTick * 10 },
        { t: now - 1, sampleAt: now - 1, device: 'dev-b', rate: 18, tools: { gemini: 18 } },
      ];
    },
  });
  h.live = true;
  h.working = true;

  // 1. P2 · R4 live online -> offline -> online transition WITHOUT snapshot version change!
  state.liveMode = 'two-online';
  await page.clock.install();
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.exhausted-bar')).toContainText('Claude 本周额度已用完');
  await expect(page.locator('.exhausted-bar')).toContainText('Gemini 本周额度已用完');
  const snapCountBeforeOffline = h.snapshots.length;

  // Flip A offline; advance 5s for next status heartbeat (same usageVersion -> NO snapshot refetch!).
  state.aOnline = false;
  await page.clock.runFor(5200);
  await expect(page.locator('a.device-row[href="#device=dev-a"] .status-pill')).toHaveText('离线');
  await expect(page.locator('.exhausted-bar')).not.toContainText('Claude');
  await expect(page.locator('.exhausted-bar')).toContainText('Gemini 本周额度已用完');
  await expect(page.locator('.services-band .plan', { hasText: 'Claude' })).toBeVisible();
  expect(h.snapshots.length).toBe(snapCountBeforeOffline);

  // Flip A back online -> Claude alert returns immediately!
  state.aOnline = true;
  await page.clock.runFor(5200);
  await expect(page.locator('.exhausted-bar')).toContainText('Claude 本周额度已用完');

  // 2. P3 · R1 reload on Device Detail -> Browser Back restores Overview's `全部 / 模型` ($210), while a new tab uses default `今天 / 工具`!
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true }).click();
  await page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true }).click();
  await expect(page.locator('.hub-totals .amount')).toContainText('$210.00');
  await page.locator('a.device-row[href="#device=dev-a"]').click();
  await expect(page.locator('.hub-totals .amount')).toContainText('$70.00');
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '昨天', exact: true }).click();
  await page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '工具', exact: true }).click();
  await expect(page.locator('.hub-totals .amount')).toContainText('$6.00');

  await page.reload();
  await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '昨天', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.hub-totals .amount')).toContainText('$6.00');

  await page.goBack();
  await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '全部', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stats-b .details-head .pills').getByRole('radio', { name: '模型', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.hub-totals .amount')).toContainText('$210.00');

  // Fresh tab starts at product defaults (`今天 / 工具`), never inheriting another tab's filter.
  const freshCtx = await browser.newContext({ locale: 'zh-CN' });
  const freshPage = await freshCtx.newPage();
  await hub(freshPage);
  await freshPage.goto('/#l=zh');
  await expect(freshPage.locator('.hub-totals .ranges').getByRole('radio', { name: '今天', exact: true })).toHaveAttribute('aria-checked', 'true');
  await freshCtx.close();

  // 3. P2 · R2 unified rate readiness (1 baseline -> `—` everywhere; 2 equal -> `0`; 2 inc -> positive; reconnect with rate-only -> `—`)!
  state.liveMode = 'single-one';
  seqTick = 0;
  await page.goto('/#l=zh&view=live');
  await expect(page.locator('.plot .metric strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);
  await expect(page.locator('.plot .metric strong[data-figure="rate"]')).toContainText('—');
  await expect(page.locator('.details .live-table a.device-row .col-live-rate')).toHaveText('—');
  await page.goto('/#l=zh&device=dev-a&from=live');
  seqTick = 0;
  await page.reload();
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toContainText('—');

  state.liveMode = 'single-two-equal';
  await page.goto('/#l=zh&view=live');
  await expect(page.locator('.plot .metric strong[data-figure="rate"]')).not.toHaveClass(/\bunknown\b/);
  await expect(page.locator('.plot .metric strong[data-figure="rate"]')).toContainText('0');
  await expect(page.locator('.details .live-table a.device-row .col-live-rate')).toContainText('0 Token/s');

  state.liveMode = 'two-online';
  state.bOnline = true;
  await page.goto('/#l=zh&view=live');
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate')).toContainText('Token/s');
  // B goes offline -> drops baseline -> reconnects with rate-only heartbeat -> MUST show `—` (NOT stale `0 Token/s`) while A keeps streaming!
  state.bOnline = false;
  state.liveMode = 'two-b-offline';
  await page.clock.runFor(2200);
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .status-pill')).toHaveText('离线');
  state.bOnline = true;
  state.liveMode = 'two-b-reconnected';
  await page.clock.runFor(2200);
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate')).toHaveText('—');
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toContainText('Token/s');

  // 4. P3 · R5 clicking Account 8 among 8 exhausted accounts scrolls Account 8 directly into visible drawer bounds on 390px and 320px!
  state.eightAccounts = true;
  state.liveMode = 'single-two-inc';
  for (const vp of [{ width: 390, height: 844 }, { width: 320, height: 700 }]) {
    await page.setViewportSize(vp);
    await page.goto('/#l=zh');
    await page.locator('.exhausted-bar .exhausted-summary').click();
    await page.locator('.exhausted-bar .exhausted-row', { hasText: 'Account 8' }).click();
    await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
    await expect.poll(async () => page.evaluate(() => {
      const body = document.querySelector<HTMLElement>('.sheet .sheet-body')!;
      const card = document.querySelector<HTMLElement>('.sheet .account-card[data-account-key="acct-8"]')!;
      const b = body.getBoundingClientRect();
      const c = card.getBoundingClientRect();
      return {
        visibleInDrawer: c.top >= b.top - 2 && c.bottom <= b.bottom + 2,
        scrolled: body.scrollTop > 0,
        allEightPresent: document.querySelectorAll('.sheet .account-card').length === 8,
      };
    }), { message: `Account 8 visible in drawer at ${vp.width}` }).toEqual({
      visibleInDrawer: true,
      scrolled: true,
      allEightPresent: true,
    });
    await page.keyboard.press('Escape');
  }
});

test('HUB-UX-R6: shared-account confirmation, replay reconnect boundary, <500ms dual-device merge, and poll-safe drawer scroll', async ({ page }) => {
  test.setTimeout(120_000);
  const state = {
    aOnline: false,
    bOnline: true,
    bConfirmsClaude: false,
    mode: 'shared-confirm' as 'shared-confirm' | 'replay-reconnect' | 'near-sync-ab' | 'near-sync-ba' | 'near-sync-same' | 'eight-scroll',
    tick: 0,
  };

  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-a',
        name: 'Device A',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.47',
        online: state.aOnline,
        lastSeen: state.aOnline ? now : now - 120,
        lastUsage: now - 10,
        state: state.aOnline ? 'working' : 'idle',
        runningSessions: state.aOnline ? 1 : 0,
        activeTools: state.aOnline ? ['claude'] : [],
        outputRate: state.aOnline ? 50 : 0,
        next: 2,
        live: state.aOnline ? 'on' : 'off',
        today: { day: todayDay, tokens: 100_000, outputTokens: 2000, requests: 20, costUsd: 10 },
      },
      {
        id: 'dev-b',
        name: 'Device B',
        os: 'linux',
        arch: 'x86_64',
        version: '6.0.47',
        online: state.bOnline,
        lastSeen: now,
        lastUsage: now - 10,
        state: 'working',
        runningSessions: 1,
        activeTools: ['gemini'],
        outputRate: 0,
        next: 2,
        live: 'on',
        today: { day: todayDay, tokens: 50_000, outputTokens: 500, requests: 10, costUsd: 5 },
      },
    ],
    entriesOverride: () => {
      const nowSec = Math.floor(Date.now() / 1000);
      if (state.mode === 'eight-scroll') {
        const accounts = Array.from({ length: 8 }, (_, idx) => ({
          fingerprint: `acct-${idx + 1}`,
          label: `Account ${idx + 1}`,
          value: '本周已用 100%',
          percent: 100,
          usageLevel: 'critical',
          asOf: nowSec - 10,
          reportedBy: ['Device B'],
          confirmedBy: [{ id: 'dev-b', device: 'Device B', asOf: nowSec - 10 }],
          gauges: [
            { label: '5 小时', used: 25, level: 'normal', place: 0 },
            { label: '本周', used: 100, level: 'critical', place: 1, confirmedBy: [{ id: 'dev-b', device: 'Device B', asOf: nowSec - 10 }] },
          ],
          children: [{ label: '套餐窗口', value: '本周 100%', children: [] }],
        }));
        return [
          {
            label: 'Claude 订阅',
            module: 'claude-subscription',
            category: 'subscription',
            value: '本周已用 100%',
            usageLevel: 'critical',
            asOf: nowSec - 10,
            reportedBy: ['Device B'],
            accounts,
            children: [],
          },
        ];
      }
      const claudeConfirmed = state.bConfirmsClaude
        ? [
            { id: 'dev-a', device: 'Device A', asOf: nowSec - 10 },
            { id: 'dev-b', device: 'Device B', asOf: nowSec - 5 },
          ]
        : [{ id: 'dev-a', device: 'Device A', asOf: nowSec - 10 }];
      return [
        {
          label: 'Claude 订阅',
          module: 'claude-subscription',
          category: 'subscription',
          value: '本周已用 100%',
          usageLevel: 'critical',
          asOf: nowSec - 10,
          reportedBy: ['Device B', 'Device A'],
          confirmedBy: claudeConfirmed,
          gauges: [
            { label: '5 小时', used: 20, level: 'normal', place: 0 },
            { label: '本周', used: 100, level: 'critical', place: 1, confirmedBy: claudeConfirmed },
          ],
          children: [],
        },
        {
          label: 'Gemini 订阅',
          module: 'gemini-subscription',
          category: 'subscription',
          value: '本周已用 100%',
          usageLevel: 'critical',
          asOf: nowSec - 10,
          reportedBy: ['Device B'],
          confirmedBy: [{ id: 'dev-b', device: 'Device B', asOf: nowSec - 10 }],
          gauges: [
            { label: '5 小时', used: 10, level: 'normal', place: 0 },
            { label: '本周', used: 100, level: 'critical', place: 1, confirmedBy: [{ id: 'dev-b', device: 'Device B', asOf: nowSec - 10 }] },
          ],
          children: [],
        },
      ];
    },
    events: (now) => {
      if (state.mode === 'replay-reconnect') {
        return [
          { seq: 1, t: now - 40, device: 'dev-a', name: 'Device A', kind: 'online', tools: [] },
          { seq: 2, t: now - 16, device: 'dev-a', name: 'Device A', kind: 'offline', tools: [] },
          { seq: 3, t: now - 8, device: 'dev-a', name: 'Device A', kind: 'online', tools: [] },
        ];
      }
      return [];
    },
    points: (now, deviceFilter) => {
      if (state.mode === 'replay-reconnect') {
        // Pre-offline positive-rate samples (t < now - 8) followed by 2 rate-only post-reconnect heartbeats (no output/outputs)!
        const pts: MockPoint[] = [
          { t: now - 30, sampleAt: now - 30, device: 'dev-a', rate: 40, tools: { claude: 40 }, output: 500, outputs: { claude: 500 } },
          { t: now - 28, sampleAt: now - 28, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 600, outputs: { claude: 600 } },
          { t: now - 8, device: 'dev-a', rate: 0, tools: {} },
          { t: now - 6, device: 'dev-a', rate: 0, tools: {} },
          { t: now - 6, sampleAt: now - 6, device: 'dev-b', rate: 0, tools: {}, output: 500, outputs: { gemini: 500 } },
          { t: now - 4, sampleAt: now - 4, device: 'dev-b', rate: 0, tools: {}, output: 500, outputs: { gemini: 500 } },
        ];
        return deviceFilter ? pts.filter((p) => p.device === deviceFilter) : pts;
      }
      if (state.mode === 'near-sync-ab' || state.mode === 'near-sync-ba' || state.mode === 'near-sync-same') {
        // 5 ticks, every 2s: Device A adds +100 output tokens each tick (~50 Token/s), Device B stays flat at 500!
        const gap = state.mode === 'near-sync-same' ? 0 : 0.12;
        const pts: MockPoint[] = [];
        for (let k = 0; k < 5; k++) {
          const base = now - (4 - k) * 2 - 0.5;
          const aT = state.mode === 'near-sync-ba' ? base + gap : base;
          const bT = state.mode === 'near-sync-ab' ? base + gap : base;
          const ptA: MockPoint = { t: aT, sampleAt: aT, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1000 + k * 100, outputs: { claude: 1000 + k * 100 } };
          const ptB: MockPoint = { t: bT, sampleAt: bT, device: 'dev-b', rate: 0, tools: {}, output: 500, outputs: { gemini: 500 } };
          if (state.mode === 'near-sync-ba') pts.push(ptB, ptA);
          else pts.push(ptA, ptB);
        }
        return deviceFilter ? pts.filter((p) => p.device === deviceFilter) : pts;
      }
      return [];
    },
  });
  h.live = true;
  h.working = true;

  await page.clock.install();
  await page.setViewportSize({ width: 1440, height: 900 });

  // 1) Shared account: B online (60%) + A offline (100%) -> Claude stays silent while Gemini (confirmed by online B) alerts;
  //    drawer still displays full reportedBy list (Device B · Device A).
  await page.goto('/#l=zh');
  await expect(page.locator('.exhausted-bar')).toContainText('Gemini 本周额度已用完');
  await expect(page.locator('.exhausted-bar')).not.toContainText('Claude');
  await page.locator('.services-band .plan', { hasText: 'Claude' }).click();
  await expect(page.locator('.sheet[role="dialog"]')).toContainText('Device B');
  await expect(page.locator('.sheet[role="dialog"]')).toContainText('Device A');
  await page.keyboard.press('Escape');

  // When B also confirms 100% -> Claude alert appears; when B drops back and A reconnects confirming 100% -> Claude alert still appears!
  state.bConfirmsClaude = true;
  h.version++;
  await page.clock.runFor(5200);
  await expect(page.locator('.exhausted-bar')).toContainText('Claude 本周额度已用完');
  state.bConfirmsClaude = false;
  state.aOnline = true;
  h.version++;
  await page.clock.runFor(5200);
  await expect(page.locator('.exhausted-bar')).toContainText('Claude 本周额度已用完');

  // 2) Replay reconnect boundary: refreshing Fleet Live OR entering Device Live after offline->online + rate-only heartbeats shows `—` (NEVER `0 Token/s`).
  state.mode = 'replay-reconnect';
  state.aOnline = true;
  await page.goto('/#l=zh&view=live');
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toHaveText('—');
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate')).toContainText('0 Token/s');
  // Click into Device A live view -> `此刻` must also be `—` (not 0)!
  await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toContainText('—');

  // 3) Dual-device near-simultaneous sampling (< 500ms A->B, < 500ms B->A, and 0ms same timestamp):
  //    A retains positive rate, B stays 0 Token/s, global headline includes A!
  for (const mode of ['near-sync-ab', 'near-sync-ba', 'near-sync-same'] as const) {
    state.mode = mode;
    await page.goto('/#l=zh&view=live');
    await page.reload();
    const rateA = await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate').textContent();
    const rateB = await page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate').textContent();
    const totalVal = await page.locator('.plot .metric strong[data-figure="rate"] .said').textContent();
    const numA = Number((rateA ?? '').match(/[\d.]+/)?.[0] ?? 0);
    const numB = Number((rateB ?? '').match(/[\d.]+/)?.[0] ?? -1);
    const numTotal = Number((totalVal ?? '').match(/[\d.]+/)?.[0] ?? 0);
    expect(numA, `${mode} Device A positive rate (${rateA})`).toBeGreaterThan(20);
    expect(numB, `${mode} Device B flat zero (${rateB})`).toBe(0);
    expect(numTotal, `${mode} Fleet total includes A (${totalVal})`).toBeGreaterThan(20);
  }

  // 4) Poll-safe drawer scroll: open Account 8 -> scroll manually back to top (0) -> advance across 2 status polls -> scrollTop stays 0;
  //    close drawer and open Account 6 -> scrolls cleanly to Account 6!
  state.mode = 'eight-scroll';
  state.aOnline = false;
  h.version++;
  await page.goto('/#l=zh');
  await page.locator('.exhausted-bar button', { hasText: 'Account 8' }).click();
  await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.querySelector<HTMLElement>('.sheet .sheet-body')?.scrollTop ?? 0)).toBeGreaterThan(0);

  // User manually scrolls back to top to inspect Account 1.
  await page.evaluate(() => {
    const body = document.querySelector<HTMLElement>('.sheet .sheet-body')!;
    body.scrollTop = 0;
  });
  // Advance across 2 full 5s status polls (11s) while keeping drawer open.
  await page.clock.runFor(5500);
  await page.clock.runFor(5500);
  const keptTop = await page.evaluate(() => document.querySelector<HTMLElement>('.sheet .sheet-body')!.scrollTop);
  expect(keptTop, 'manual scrollTop=0 must survive background status polls').toBe(0);

  // Close drawer and click Account 6 -> should scroll to Account 6 cleanly.
  await page.keyboard.press('Escape');
  await expect(page.locator('.sheet[role="dialog"]')).toHaveCount(0);
  await page.locator('.exhausted-bar button', { hasText: 'Account 6' }).click();
  await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
  await expect.poll(async () => page.evaluate(() => {
    const body = document.querySelector<HTMLElement>('.sheet .sheet-body')!;
    const card = document.querySelector<HTMLElement>('.sheet .account-card[data-account-key="acct-6"]')!;
    const b = body.getBoundingClientRect();
    const c = card.getBoundingClientRect();
    return c.top >= b.top - 2 && c.bottom <= b.bottom + 2;
  })).toBe(true);
});

test('HUB-UX-R7: event-ring eviction, cached first beat with clock skew, and 6 staggered devices every 350ms', async ({ page }) => {
  test.setTimeout(120_000);
  const state = {
    mode: 'evicted-events' as 'evicted-events' | 'cached-first-1' | 'cached-first-2' | 'six-staggered',
  };

  const h = await hub(page, {
    devices: (now, todayDay) => {
      if (state.mode === 'six-staggered') {
        return ['dev-a', 'dev-b', 'dev-c', 'dev-d', 'dev-e', 'dev-f'].map((id, idx) => ({
          id,
          name: `Node ${String.fromCharCode(65 + idx)}`,
          os: 'linux',
          arch: 'x86_64',
          version: '6.0.47',
          online: true,
          lastSeen: now,
          lastUsage: now - 5,
          state: 'working',
          runningSessions: 1,
          activeTools: ['claude'],
          outputRate: idx === 0 ? 48 : 0,
          next: 2,
          live: 'on',
          onlineGen: 1,
          onlineSince: now - 60,
          today: { day: todayDay, tokens: 80_000, outputTokens: idx === 0 ? 1800 : 500, requests: 10, costUsd: 4 },
        }));
      }
      return [
        {
          id: 'dev-a',
          name: 'Device A',
          os: 'macos',
          arch: 'aarch64',
          version: '6.0.47',
          online: true,
          lastSeen: now,
          lastUsage: now - 5,
          state: 'working',
          runningSessions: 1,
          activeTools: ['claude'],
          outputRate: 0,
          next: 2,
          live: 'on',
          onlineGen: 2,
          onlineSince: now - 10,
          offlineAt: now - 20,
          today: { day: todayDay, tokens: 80_000, outputTokens: 1500, requests: 10, costUsd: 4 },
        },
        {
          id: 'dev-b',
          name: 'Device B',
          os: 'linux',
          arch: 'x86_64',
          version: '6.0.47',
          online: true,
          lastSeen: now,
          lastUsage: now - 5,
          state: 'working',
          runningSessions: 1,
          activeTools: ['gemini'],
          outputRate: 50,
          next: 2,
          live: 'on',
          onlineGen: 1,
          onlineSince: now - 60,
          // Device B's local clock is 30s behind Hub's clock!
          clockSkew: -30,
          today: { day: todayDay, tokens: 40_000, outputTokens: 700, requests: 8, costUsd: 2 },
        },
      ];
    },
    events: (now) => {
      if (state.mode === 'evicted-events') {
        // 30 recent events all belonging to dev-b -> dev-a's offline/online events have rolled off MAX_EVENTS=30!
        return Array.from({ length: 30 }, (_, i) => ({
          seq: 100 + i,
          t: now - 30 + i * 0.5,
          device: 'dev-b',
          name: 'Device B',
          kind: i % 2 === 0 ? 'working' : 'idle',
          tools: i % 2 === 0 ? ['gemini'] : [],
        }));
      }
      return [];
    },
    points: (now, deviceFilter) => {
      if (state.mode === 'evicted-events') {
        const pts: MockPoint[] = [
          // Pre-offline samples for dev-a (gen 1 < onlineGen 2) + rate-only heartbeats after reconnect.
          { t: now - 30, sampleAt: now - 30, gen: 1, preSession: true, device: 'dev-a', rate: 45, tools: { claude: 45 }, output: 900, outputs: { claude: 900 } },
          { t: now - 28, sampleAt: now - 28, gen: 1, preSession: true, device: 'dev-a', rate: 45, tools: { claude: 45 }, output: 1000, outputs: { claude: 1000 } },
          { t: now - 10, gen: 2, device: 'dev-a', rate: 0, tools: {} },
          { t: now - 8, gen: 2, device: 'dev-a', rate: 0, tools: {} },
          // Device B (clockSkew = -30s) reports real live samples whose raw sampleAt is ~30s behind Hub `now`!
          { t: now - 6, sampleAt: now - 36, gen: 1, device: 'dev-b', rate: 50, tools: { gemini: 50 }, output: 500, outputs: { gemini: 500 } },
          { t: now - 4, sampleAt: now - 34, gen: 1, device: 'dev-b', rate: 50, tools: { gemini: 50 }, output: 600, outputs: { gemini: 600 } },
          { t: now - 2, sampleAt: now - 32, gen: 1, device: 'dev-b', rate: 50, tools: { gemini: 50 }, output: 700, outputs: { gemini: 700 } },
        ];
        return deviceFilter ? pts.filter((p) => p.device === deviceFilter) : pts;
      }
      if (state.mode === 'cached-first-1' || state.mode === 'cached-first-2') {
        const pts: MockPoint[] = [
          // Cached fast_first_beat arriving at reconnect (t = now - 10) with sampleAt 12s earlier (now - 22, output 1100)
          { t: now - 10, sampleAt: now - 22, coarse: true, gen: 2, preSession: true, device: 'dev-a', rate: 0, tools: {}, output: 1100, outputs: { claude: 1100 } },
          { t: now - 8, gen: 2, device: 'dev-a', rate: 0, tools: {} },
          { t: now - 6, gen: 2, device: 'dev-a', rate: 0, tools: {} },
          // 1st real post-reconnect measurement (output 1500) -> MUST only establish baseline (`—`), NEVER 73 Token/s!
          { t: now - 4, sampleAt: now - 4, gen: 2, device: 'dev-a', rate: 0, tools: {}, output: 1500, outputs: { claude: 1500 } },
        ];
        if (state.mode === 'cached-first-2') {
          pts.push({ t: now - 2, sampleAt: now - 2, gen: 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1600, outputs: { claude: 1600 } });
        }
        return deviceFilter ? pts.filter((p) => p.device === deviceFilter) : pts;
      }
      // six-staggered: 6 devices reporting every 2.1s, staggered by 350ms, for 9 rounds (54 samples).
      // Node A climbs 1000 -> 1800 (+100 per 2.1s ≈ 48 Token/s); Nodes B..F stay flat at 500!
      const ids = ['dev-a', 'dev-b', 'dev-c', 'dev-d', 'dev-e', 'dev-f'];
      const pts: MockPoint[] = [];
      for (let round = 0; round < 9; round++) {
        for (let d = 0; d < ids.length; d++) {
          const ts = now - (8 - round) * 2.1 - (5 - d) * 0.35 - 0.5;
          const out = d === 0 ? 1000 + round * 100 : 500;
          pts.push({
            t: ts,
            sampleAt: ts,
            gen: 1,
            device: ids[d],
            rate: d === 0 ? 48 : 0,
            tools: d === 0 ? { claude: 48 } : {},
            output: out,
            outputs: { claude: out },
          });
        }
      }
      return deviceFilter ? pts.filter((p) => p.device === deviceFilter) : pts;
    },
  });
  h.live = true;
  h.working = true;

  await page.setViewportSize({ width: 1440, height: 900 });

  // 1) Even after 30 events evict dev-a's offline/online events, onlineGen keeps dev-a at `—` on both Fleet Live & Device Live,
  //    while clock-skewed dev-b (-30s) still displays its true positive live rate!
  await page.goto('/#l=zh&view=live');
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toHaveText('—');
  const rateBText = await page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate').textContent();
  expect(Number((rateBText ?? '').match(/[\d.]+/)?.[0] ?? 0), `clock-skewed dev-b positive rate (${rateBText})`).toBeGreaterThan(25);
  await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toContainText('—');

  // 2) Cached first beat (1100 at now-22) + 1 real post-reconnect reading (1500 at now-4) -> MUST stay `—` (NEVER 73 Token/s)!
  state.mode = 'cached-first-1';
  await page.goto('/#l=zh&view=live');
  await page.reload();
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toHaveText('—');
  await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toContainText('—');

  // Adding a 2nd real post-reconnect measurement (1600 at now-2) -> positive rate appears cleanly!
  state.mode = 'cached-first-2';
  await page.goto('/#l=zh&view=live');
  await page.reload();
  const afterSecond = await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate').textContent();
  expect(Number((afterSecond ?? '').match(/[\d.]+/)?.[0] ?? 0), `dev-a after 2 real post-reconnect beats (${afterSecond})`).toBeGreaterThan(10);

  // 3) 6 staggered devices every 350ms for 9 rounds (54 samples):
  //    Fleet global total, Node A row, AND Node A detail page ALL agree (~48 Token/s), while Nodes B..F show 0 Token/s!
  state.mode = 'six-staggered';
  await page.goto('/#l=zh&view=live');
  await page.reload();
  const fleetTotalText = await page.locator('.plot .metric strong[data-figure="rate"] .said').textContent();
  const nodeARowText = await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate').textContent();
  const nodeBRowText = await page.locator('.details .live-table a.device-row[href="#device=dev-b&from=live"] .col-live-rate').textContent();
  const fleetNum = Number((fleetTotalText ?? '').match(/[\d.]+/)?.[0] ?? 0);
  const rowANum = Number((nodeARowText ?? '').match(/[\d.]+/)?.[0] ?? 0);
  const rowBNum = Number((nodeBRowText ?? '').match(/[\d.]+/)?.[0] ?? -1);
  expect(fleetNum, `6-device fleet total (${fleetTotalText})`).toBeGreaterThanOrEqual(42);
  expect(fleetNum, `6-device fleet total (${fleetTotalText})`).toBeLessThanOrEqual(54);
  expect(rowANum, `6-device Node A row (${nodeARowText})`).toBeGreaterThanOrEqual(42);
  expect(rowANum, `6-device Node A row (${nodeARowText})`).toBeLessThanOrEqual(54);
  expect(Math.abs(fleetNum - rowANum), 'Fleet total matches Node A row').toBeLessThanOrEqual(2);
  expect(rowBNum, `Node B flat zero (${nodeBRowText})`).toBe(0);

  await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
  const detailAText = await page.locator('.now-section strong[data-figure="rate"] .said').textContent();
  const detailANum = Number((detailAText ?? '').match(/[\d.]+/)?.[0] ?? 0);
  expect(Math.abs(detailANum - rowANum), `Device A detail (${detailAText}) matches Fleet row (${nodeARowText})`).toBeLessThanOrEqual(2);
});

test('HUB-UX-R8: Hub restart epoch replay (7->7, 19->7, 9->23), duplicate live sample dedup, and per-tool <-> total-only switch', async ({ page }) => {
  test.setTimeout(120_000);
  const state = {
    mode: 'restart-before' as 'restart-before' | 'restart-after' | 'dup-live' | 'true-zero' | 'fmt-reconnect-total' | 'fmt-mid-pertool',
    onlineGen: 1,
  };

  const h = await hub(page, {
    devices: (now, todayDay) => [
      {
        id: 'dev-a',
        name: 'Device A',
        os: 'macos',
        arch: 'aarch64',
        version: '6.0.47',
        online: true,
        lastSeen: now,
        lastUsage: now - 5,
        state: 'working',
        runningSessions: 1,
        activeTools: ['claude'],
        outputRate: 50,
        next: 2,
        live: 'on',
        onlineGen: state.onlineGen,
        onlineSince: now - 30,
        offlineAt: state.onlineGen > 1 ? now - 40 : undefined,
        today: { day: todayDay, tokens: 80_000, outputTokens: 1500, requests: 10, costUsd: 4 },
      },
    ],
    points: (now, _dev, effectiveSince) => {
      if (state.mode === 'restart-before') {
        if (effectiveSince > 0) return [];
        return [{ t: now - 4, at: now - 4, sampleAt: now - 4, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } }];
      }
      if (state.mode === 'restart-after') {
        // Real Hub only returns points when effectiveSince === 0 (epoch mismatch forced full replay!).
        if (effectiveSince > 0) return [];
        return [
          { t: now - 6, at: now - 6, sampleAt: now - 6, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1300, outputs: { claude: 1300 } },
          { t: now - 4, at: now - 4, sampleAt: now - 4, gen: 1, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1400, outputs: { claude: 1400 } },
          { t: now - 2, at: now - 2, sampleAt: now - 2, gen: 1, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1500, outputs: { claude: 1500 } },
        ];
      }
      if (state.mode === 'dup-live') {
        // Confirmed live mode (coarse=false): same measurement retransmitted twice -> MUST stay `—` (NOT fake 0)!
        return [
          { t: now - 4, at: now - 4, sampleAt: now - 4, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
          { t: now - 2, at: now - 4, sampleAt: now - 4, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
        ];
      }
      if (state.mode === 'true-zero') {
        // Two distinct measurement timestamps with identical output -> genuine 0 Token/s!
        return [
          { t: now - 4, at: now - 4, sampleAt: now - 4, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
          { t: now - 2, at: now - 2, sampleAt: now - 2, gen: 1, device: 'dev-a', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
        ];
      }
      if (state.mode === 'fmt-reconnect-total') {
        // Gen 1 reported per-tool `outputs`, then reconnected as Gen 2 reporting ONLY total `output` (1300 -> 1400 -> 1500)!
        return [
          { t: now - 50, at: now - 50, sampleAt: now - 50, gen: 1, preSession: true, device: 'dev-a', rate: 30, tools: { claude: 30 }, output: 900, outputs: { claude: 900 } },
          { t: now - 48, at: now - 48, sampleAt: now - 48, gen: 1, preSession: true, device: 'dev-a', rate: 30, tools: { claude: 30 }, output: 960, outputs: { claude: 960 } },
          { t: now - 6, at: now - 6, sampleAt: now - 6, gen: 2, device: 'dev-a', rate: 0, tools: {}, output: 1300 },
          { t: now - 4, at: now - 4, sampleAt: now - 4, gen: 2, device: 'dev-a', rate: 50, tools: {}, output: 1400 },
          { t: now - 2, at: now - 2, sampleAt: now - 2, gen: 2, device: 'dev-a', rate: 50, tools: {}, output: 1500 },
        ];
      }
      // fmt-mid-pertool: starts total-only, switches mid-session to per-tool outputs -> no double-counting!
      return [
        { t: now - 10, at: now - 10, sampleAt: now - 10, gen: 2, device: 'dev-a', rate: 0, tools: {}, output: 1300 },
        { t: now - 8, at: now - 8, sampleAt: now - 8, gen: 2, device: 'dev-a', rate: 50, tools: {}, output: 1400 },
        { t: now - 6, at: now - 6, sampleAt: now - 6, gen: 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1500, outputs: { claude: 1500 } },
        { t: now - 4, at: now - 4, sampleAt: now - 4, gen: 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1600, outputs: { claude: 1600 } },
        { t: now - 2, at: now - 2, sampleAt: now - 2, gen: 2, device: 'dev-a', rate: 50, tools: { claude: 50 }, output: 1700, outputs: { claude: 1700 } },
      ];
    },
  });
  h.live = true;
  h.working = true;

  await page.clock.install();
  await page.setViewportSize({ width: 1440, height: 900 });

  // 1) Hub restart while page stays open: cover old->new cursor transitions 7->7, 19->7, and 9->23!
  for (const [oldSeq, newSeq, nextEpoch] of [[7, 7, 'boot-2'], [19, 7, 'boot-3'], [9, 23, 'boot-4']] as const) {
    state.mode = 'restart-before';
    h.epoch = `pre-${nextEpoch}`;
    h.seq = oldSeq;
    await page.goto('/#l=zh&view=live');
    await page.reload();
    await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toHaveText('—');

    // Simulate Hub process restart without reloading the browser tab.
    state.mode = 'restart-after';
    h.epoch = nextEpoch;
    h.seq = newSeq;
    await page.clock.runFor(2200);
    const rateText = await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate').textContent();
    expect(Number((rateText ?? '').match(/[\d.]+/)?.[0] ?? 0), `Hub restart ${oldSeq}->${newSeq} (${rateText})`).toBeGreaterThan(25);
  }

  // 2) Duplicate live measurement retransmission stays `—`, while distinct timestamps with same output show genuine `0 Token/s`.
  state.mode = 'dup-live';
  h.epoch = 'boot-dup';
  h.seq = 1;
  await page.goto('/#l=zh&view=live');
  await page.reload();
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toHaveText('—');
  await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
  await expect(page.locator('.now-section strong[data-figure="rate"]')).toHaveClass(/\bunknown\b/);

  state.mode = 'true-zero';
  h.epoch = 'boot-zero';
  await page.goto('/#l=zh&view=live');
  await page.reload();
  await expect(page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate')).toContainText('0 Token/s');

  // 3) Reconnect switches per-tool -> total-only AND mid-session switches total-only -> per-tool:
  //    Device Detail `此刻` matches Fleet Live row (~50 Token/s) with zero double-counting!
  for (const mode of ['fmt-reconnect-total', 'fmt-mid-pertool'] as const) {
    state.mode = mode;
    state.onlineGen = 2;
    h.epoch = `boot-${mode}`;
    await page.goto('/#l=zh&view=live');
    await page.reload();
    const rowRate = await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"] .col-live-rate').textContent();
    const rowNum = Number((rowRate ?? '').match(/[\d.]+/)?.[0] ?? 0);
    expect(rowNum, `${mode} Fleet row rate (${rowRate})`).toBeGreaterThan(30);
    expect(rowNum, `${mode} Fleet row rate not double-counted (${rowRate})`).toBeLessThan(75);
    await page.locator('.details .live-table a.device-row[href="#device=dev-a&from=live"]').click();
    const detRate = await page.locator('.now-section strong[data-figure="rate"] .said').textContent();
    const detNum = Number((detRate ?? '').match(/[\d.]+/)?.[0] ?? 0);
    expect(detNum, `${mode} Device detail rate (${detRate})`).toBeGreaterThan(30);
    expect(detNum, `${mode} Device detail rate not double-counted (${detRate})`).toBeLessThan(75);
  }
});

test('用量明细 has 工具 / 模型 beside it on a phone, whole and on the screen (not a sliver off the right edge)', async ({ page }) => {
  await hub(page);
  for (const [width, hash] of [[320, '/#l=zh'], [390, '/#l=zh'], [430, '/#l=zh'], [320, '/#l=en'], [390, '/#l=zh&device=Desktop']] as const) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto('about:blank');
    await page.goto(hash);
    const pills = page.locator('.details-head .pills');
    await expect(pills).toBeVisible();
    const title = await page.locator('.details-title').boundingBox();
    const row = await pills.boundingBox();
    const choices = page.locator('.details-head .choice');
    expect(await choices.count()).toBeGreaterThanOrEqual(2);
    expect(row!.width, `${hash} at ${width}`).toBeGreaterThan(80);
    expect(row!.x + row!.width, `${hash} at ${width}`).toBeLessThanOrEqual(width);
    expect(Math.abs((row!.y + row!.height / 2) - (title!.y + title!.height / 2)), `${hash} at ${width}`).toBeLessThan(6);
    for (const box of await Promise.all((await choices.all()).map((c) => c.boundingBox()))) {
      expect(box!.x).toBeGreaterThanOrEqual(row!.x - 0.5);
      expect(box!.x + box!.width).toBeLessThanOrEqual(row!.x + row!.width + 0.5);
    }
    expect(await pills.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  }
});

test('scrolled, the bar\'s band runs from one edge of the window to the other, and pulling the page past its top drags nothing (用户：最上面这一条的背景似乎也有问题 / 在页面整体下拉的时候，fix住这里吧)', async ({ page }) => {
  await hub(page);
  for (const [width, height] of [[1440, 900], [2000, 1100], [820, 1180], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto('about:blank');
    await page.goto('/#l=zh');
    await expect(page.locator('.device-row').first()).toBeVisible();
    const scroller = page.locator('.stage > .scroll');
    expect(await scroller.evaluate((s) => getComputedStyle(s).overscrollBehaviorY)).toBe('none');
    await scroller.evaluate((s) => { s.scrollTop = 400; });
    const bar = page.locator('header.bar.raised');
    await expect(bar).toBeVisible();
    await page.waitForTimeout(350);
    const band = await bar.evaluate((b) => {
      const before = getComputedStyle(b, '::before');
      const scroll = b.closest('.scroll') as HTMLElement;
      return {
        position: before.position, left: before.left, right: before.right, top: before.top,
        height: parseFloat(before.height) + parseFloat(before.paddingTop), bar: b.getBoundingClientRect(),
        colour: before.backgroundColor, wider: scroll.scrollWidth > scroll.clientWidth,
      };
    });
    // Fixed to the window's top edge to edge, as tall as the bar stuck there, and the page no wider for it.
    expect(band, `${width}`).toMatchObject({ position: 'fixed', left: '0px', right: '0px', top: '0px', wider: false });
    expect(band.bar.top, `${width}`).toBeLessThanOrEqual(1);
    expect(Math.abs(band.height - band.bar.height), `${width}`).toBeLessThanOrEqual(1);
    expect(band.colour, `${width}`).not.toBe('rgba(0, 0, 0, 0)');
    await scroller.evaluate((s) => { s.scrollTop = 0; });
    await expect(page.locator('header.bar.raised')).toHaveCount(0);
    // On a computer the bar first rises through the room above it: no band until it is held at the top (R16-03).
    const room = await page.locator('header.bar').evaluate((b) => parseFloat(getComputedStyle(b).marginTop) || 0);
    if (room > 6) {
      await scroller.evaluate((s, r) => { s.scrollTop = r - 4; }, room);
      await page.waitForTimeout(100);
      await expect(page.locator('header.bar.raised')).toHaveCount(0);
      await scroller.evaluate((s, r) => { s.scrollTop = r + 2; }, room);
      await expect(page.locator('header.bar.raised')).toHaveCount(1);
      expect(await page.locator('header.bar').evaluate((b) => Math.round(b.getBoundingClientRect().top))).toBeLessThanOrEqual(1);
      await scroller.evaluate((s) => { s.scrollTop = 0; });
    }
  }
  // Where the system draws a scroll bar beside the page (Windows, Linux, a Mac set to always show them), the band stops
  // short of it instead of covering its top (R16-03).
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addStyleTag({ content: '.stage > .scroll::-webkit-scrollbar { width: 12px; } .stage > .scroll::-webkit-scrollbar-thumb { background: #888; }' });
  const scroller = page.locator('.stage > .scroll');
  const gutter = await scroller.evaluate(async (s) => {
    // The new scroll bar style takes hold once the scroller lays out again.
    s.style.overflowY = 'hidden';
    void s.offsetWidth;
    s.style.overflowY = '';
    await new Promise(requestAnimationFrame);
    return s.offsetWidth - s.clientWidth;
  });
  expect(gutter).toBeGreaterThan(0);
  await scroller.evaluate((s) => { s.scrollTop = 400; });
  await expect(page.locator('header.bar.raised')).toHaveCount(1);
  expect(await page.locator('header.bar').evaluate((b) => getComputedStyle(b, '::before').right)).toBe(`${gutter}px`);
  // Made wider past the desk's width while scrolled a little, the room above the bar grows: the band waits again until
  // the bar is held at the top, with no scroll needed to notice (R17-06).
  await scroller.evaluate((s) => { s.scrollTop = 0; });
  await page.setViewportSize({ width: 900, height: 900 });
  await scroller.evaluate((s) => { s.scrollTop = 10; });
  await expect(page.locator('header.bar.raised')).toHaveCount(1);
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(page.locator('header.bar.raised')).toHaveCount(0);
});

test('a detail sheet over the page leaves the browser\'s bars as they are, its dim fading out toward the top, opening and closing (BAR-DIM-3, 用户：用方案P吧)', async ({ page }) => {
  // Safari changes its bars a beat after the page, whatever the page does (tried on an iPhone: the page dimmed first and
  // the status bar after, on opening and on closing): the bars keep the page's colours, and right under them the page is
  // not dimmed either.
  await hub(page, {
    entriesOverride: (now) => [{
      label: 'Claude 订阅', module: 'claude-subscription', category: 'subscription', value: '本周已用 46%',
      usageLevel: 'normal', share: 0.46, asOf: now - 30, reportedBy: ['Charles MBA'],
      gauges: [{ label: '5 小时', used: 15, level: 'normal', place: 0 }, { label: '本周', used: 46, level: 'normal', place: 1 }],
      children: [{ label: '本周', value: '已用 46%', children: [] }],
    }],
  });
  const bars = () => page.evaluate(() => ({
    top: document.documentElement.style.getPropertyValue('--bar-top'),
    bottom: document.documentElement.style.getPropertyValue('--bar-bottom'),
    meta: document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')?.content ?? '',
    ground: document.documentElement.style.backgroundImage,
  }));
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto('about:blank');
    await page.goto('/#l=zh');
    await expect(page.locator('.services-band .plan')).toHaveCount(1);
    const before = await bars();
    expect(before.top).toBeTruthy();
    // Frame by frame from the click to past the fade: the same colours, the same samplers (none put in again).
    await page.evaluate(() => {
      const seen = new Set<Element>();
      const frames: string[] = [];
      (window as unknown as { barLog: { frames: string[]; samplers: () => number } }).barLog = { frames, samplers: () => seen.size };
      const start = performance.now();
      const tick = () => {
        for (const s of document.querySelectorAll('.bar-tint')) seen.add(s);
        frames.push(document.documentElement.style.getPropertyValue('--bar-top') + '|' + document.documentElement.style.getPropertyValue('--bar-bottom'));
        if (performance.now() - start < 500) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
    await page.locator('.services-band .plan').first().click();
    const sheet = page.locator('.sheet[role="dialog"]');
    await expect(sheet).toBeVisible();
    await page.waitForTimeout(600);
    const log = await page.evaluate(() => { const l = (window as unknown as { barLog: { frames: string[]; samplers: () => number } }).barLog; return { frames: l.frames, samplers: l.samplers() }; });
    expect(log.frames.length).toBeGreaterThan(8);
    expect(new Set(log.frames)).toEqual(new Set([`${before.top}|${before.bottom}`]));
    expect(log.samplers).toBe(2);
    expect(await bars()).toEqual(before);
    // The dim is a layer of its own under the sheet, clear at the top and full further down; the sheet is not masked.
    const dim = await page.evaluate(() => {
      const backdrop = document.querySelector('.sheet-backdrop')!;
      const layer = getComputedStyle(backdrop, '::before');
      const sheet = getComputedStyle(document.querySelector('.sheet')!);
      return { backdrop: getComputedStyle(backdrop).backgroundColor, colour: layer.backgroundColor, mask: layer.maskImage || layer.webkitMaskImage, blur: layer.backdropFilter || layer.webkitBackdropFilter, sheetMask: sheet.maskImage || sheet.webkitMaskImage, sheetOpacity: sheet.opacity };
    });
    expect(dim.backdrop).toBe('rgba(0, 0, 0, 0)');
    expect(dim.colour).toBe('rgba(5, 10, 28, 0.48)');
    expect(dim.blur).toContain('blur');
    expect(dim.mask).toMatch(/^linear-gradient\(rgba\(0, 0, 0, 0\) 0px, rgba\(0, 0, 0, 0\) 4px, rgb\(0, 0, 0\) 140px\)$/);
    expect(dim.sheetMask).toBe('none');
    expect(dim.sheetOpacity).toBe('1');
    // Closed: the bars as they were all along.
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);
    expect(await bars()).toEqual(before);
  }
});

test('a device row\'s tools stay inside their column, "+N" counts every tool it used, and a row left out of the totals shows no tools and no curve (R15-22)', async ({ page }) => {
  const hours = Array.from({ length: 24 }, (_, h) => (h === 9 ? 4000 : h === 10 ? 2500 : 0));
  const device = (id: string, name: string, online: boolean, now: number, todayDay: string): MockDevice => ({
    id, name, os: 'macos', arch: 'aarch64', version: '6.0.54', online, lastSeen: online ? now : now - 7200, lastUsage: now - 60,
    state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10, live: 'on',
    today: { day: todayDay, tokens: 50_000, outputTokens: 500, requests: 5, costUsd: 0.5 },
  });
  await hub(page, {
    devices: (now, todayDay) => [
      device('six', 'Six Tools Mac', true, now, todayDay),
      device('four', 'Four Tools (older Hub)', true, now, todayDay),
      device('three', 'Three Tools', true, now, todayDay),
      device('odd', 'Odd Tool Box', true, now, todayDay),
      device('reinst', 'Reinstalled Mac', false, now, todayDay),
      device('stale', 'Stale Box', false, now, todayDay),
    ],
    dashboardOverride: () => ({
      deviceList: [
        { id: 'six', name: 'Six Tools Mac', online: true, fresh: true, tokens: 100_000, requests: 10, costUsd: 1, todayHours: hours,
          tools: [{ id: 'claude', tokens: 40_000 }, { id: 'codex', tokens: 20_000 }, { id: 'gemini', tokens: 10_000 }, { id: 'magpie', tokens: 10_000 }], toolCount: 6 },
        { id: 'four', name: 'Four Tools (older Hub)', online: true, fresh: true, tokens: 40_000, requests: 4, costUsd: 0.4, todayHours: hours,
          tools: [{ id: 'claude', tokens: 10_000 }, { id: 'codex', tokens: 10_000 }, { id: 'gemini', tokens: 10_000 }, { id: 'qoder', tokens: 10_000 }] },
        { id: 'three', name: 'Three Tools', online: true, fresh: true, tokens: 30_000, requests: 3, costUsd: 0.3, todayHours: hours,
          tools: [{ id: 'claude', tokens: 10_000 }, { id: 'codex', tokens: 10_000 }, { id: 'gemini', tokens: 10_000 }], toolCount: 3 },
        { id: 'odd', name: 'Odd Tool Box', online: true, fresh: true, tokens: 10_000, requests: 1, costUsd: 0.1, todayHours: hours,
          tools: [{ id: 'newtool', tokens: 10_000 }], toolCount: 1 },
        // Reinstalled: its record is counted in another device's; the Hub still sends its tools and today's hours.
        { id: 'reinst', name: 'Reinstalled Mac', online: false, fresh: false, replacedBy: 'Six Tools Mac', tokens: 80_000, requests: 8, costUsd: 0.8,
          todayHours: hours, tools: [{ id: 'retired-tool', tokens: 80_000 }], toolCount: 1 },
        { id: 'stale', name: 'Stale Box', online: false, fresh: false, tokens: 5_000, requests: 1, costUsd: 0.05, todayHours: hours,
          tools: [{ id: 'claude', tokens: 5_000 }], toolCount: 1 },
      ],
    }),
  });
  const row = (id: string) => page.locator(`a.device-row[href="#device=${id}"]`);
  /** Every mark and "+N" inside the column (or, on a phone, inside the card), the column not scrolled sideways. */
  const inside = (selector: string) => page.evaluate((sel) => [...document.querySelectorAll<HTMLElement>(sel)].map((box) => {
    const r = box.getBoundingClientRect();
    const parts = [...box.querySelectorAll<HTMLElement>('.tool-mark, .tool-more')].map((p) => p.getBoundingClientRect());
    return { fits: box.scrollWidth <= box.clientWidth + 0.5 && parts.every((p) => p.left >= r.left - 0.5 && p.right <= r.right + 0.5), parts: parts.length };
  }), selector);

  for (const lang of ['zh', 'en']) {
    for (const width of [1440, 1240, 768]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(`/#l=${lang}`);
      await expect(page.locator('.fleet-table a.device-row')).toHaveCount(6);
      // Six tools: two marks and +4 (the Hub listed four of them); four on an older Hub: two marks and +2; three: all three.
      await expect(row('six').locator('.col-tools .tool-mark')).toHaveCount(2);
      await expect(row('six').locator('.col-tools .tool-more')).toHaveText('+4');
      await expect(row('six').locator('.col-tools')).toHaveAttribute('title', /^Claude 40% · ChatGPT 20% · Gemini 10% · Magpie 10% · \+2$/);
      await expect(row('four').locator('.col-tools .tool-mark')).toHaveCount(2);
      await expect(row('four').locator('.col-tools .tool-more')).toHaveText('+2');
      await expect(row('three').locator('.col-tools .tool-mark')).toHaveCount(3);
      await expect(row('three').locator('.col-tools .tool-more')).toHaveCount(0);
      // A tool with no logo here is its first letter, not an empty square.
      await expect(row('odd').locator('.col-tools .tool-initial')).toHaveText('n');
      for (const box of await inside('.fleet-table a.device-row .col-tools')) expect(box.fits).toBe(true);
      // Left out of the totals: no tools, no curve, — as its figures.
      for (const id of ['reinst', 'stale']) {
        await expect(row(id).locator('.col-tools .tool-mark')).toHaveCount(0);
        await expect(row(id).locator('.col-tools')).toHaveText('—');
        await expect(row(id).locator('.col-cost')).toHaveText('—');
        if (width >= 880) await expect(row(id).locator('.col-spark .spark')).toHaveCount(0);
      }
      if (width >= 880) await expect(row('six').locator('.col-spark .spark svg')).toHaveCount(1);
    }
    for (const width of [390, 320]) {
      await page.setViewportSize({ width, height: 844 });
      await page.goto(`/#l=${lang}`);
      await expect(page.locator('.fleet-cards a.device-row')).toHaveCount(5);
      await page.locator('.fleet-more').click();
      await expect(page.locator('.fleet-cards a.device-row')).toHaveCount(6);
      await expect(row('six').locator('.tool-marks .tool-mark')).toHaveCount(2);
      await expect(row('six').locator('.tool-marks .tool-more')).toHaveText('+4');
      await expect(row('reinst').locator('.tool-marks')).toHaveCount(0);
      await expect(row('stale').locator('.tool-marks')).toHaveCount(0);
      const cards = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('.fleet-cards a.device-row')].map((card) => {
        const r = card.getBoundingClientRect();
        const end = card.querySelector<HTMLElement>('.mob-end')!.getBoundingClientRect();
        const name = card.querySelector<HTMLElement>('.dev-name')!.getBoundingClientRect();
        return end.right <= r.right + 0.5 && name.width > 30;
      }));
      expect(cards.every(Boolean)).toBe(true);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(1);
      await page.locator('.fleet-more').click();
    }
  }
});

test('versions read as releases: a pre-release is older than its release, build metadata counts for nothing; accounts with an empty fingerprint each show (R15-23)', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  const versions = { stable: '6.0.52', rc: '6.0.52-rc.1', build: '6.0.52+1' };
  const h = await hub(page, {
    devices: (now, todayDay) => Object.entries(versions).map(([id, version]) => ({
      id, name: `Mac ${id}`, os: 'macos', arch: 'aarch64', version, online: true, lastSeen: now, lastUsage: now - 30,
      state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10, live: 'on' as const,
      today: { day: todayDay, tokens: 1000, outputTokens: 10, requests: 1, costUsd: 0.01 },
    })),
    entriesOverride: () => [{
      label: 'Claude 订阅', module: 'claude-subscription', category: 'subscription', value: '本周已用 46%',
      usageLevel: 'normal', share: 0.46, asOf: Date.now() / 1000 - 30, reportedBy: ['Mac stable'], children: [],
      accounts: [
        { fingerprint: '', label: '个人', value: '本周已用 46%', percent: 46, usageLevel: 'normal', asOf: Date.now() / 1000 - 30, children: [] },
        { fingerprint: '', label: '公司', value: '本周已用 12%', percent: 12, usageLevel: 'normal', asOf: Date.now() / 1000 - 30, children: [] },
      ],
    }],
  });
  h.hubVersion = '6.0.52';
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&admin=agent-key');
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(3);
  const older = (id: string) => page.locator(`a.device-row[href="#device=${id}"] .ver.older`);
  // Only the release candidate is behind; 6.0.52 and 6.0.52+1 are the same release.
  await expect(older('rc')).toHaveCount(1);
  await expect(older('stable')).toHaveCount(0);
  await expect(older('build')).toHaveCount(0);
  // A Hub on 6.0.52 is up to date with all of them.
  await expect(page.locator('.hub-update')).toHaveCount(0);
  // Two accounts with no fingerprint: both on the card and in its sheet, the page carries on.
  await expect(page.locator('.services-band .plan .acct-item')).toHaveCount(2);
  await page.locator('.services-band .plan').first().click();
  await expect(page.locator('.sheet[role="dialog"] .account-card')).toHaveCount(2);
  expect(errors).toEqual([]);
});

test('in English and 繁體 the accounts the engine named (账号, 账号 2, 历史账号 #2) are in that language, and a used-up week reads as one (R15-24)', async ({ page }) => {
  const nowSec = () => Date.now() / 1000;
  await hub(page, {
    entriesOverride: () => [
      {
        label: 'ChatGPT 订阅', module: 'chatgpt', category: 'subscription', value: '本周已用 100%', usageLevel: 'critical', share: 1,
        asOf: nowSec() - 30, reportedBy: ['Desktop'], children: [],
        gauges: [{ label: '5 小时', used: 40, level: 'normal', place: 0 }, { label: '本周', used: 100, level: 'critical', place: 1 }],
      },
      {
        label: 'Claude 订阅', module: 'claude-subscription', category: 'subscription', value: '本周已用 100%', usageLevel: 'critical', share: 1,
        asOf: nowSec() - 30, reportedBy: ['Desktop'], children: [],
        accounts: [
          { fingerprint: 'fp-1', label: '账号', value: '本周已用 100%', percent: 100, usageLevel: 'critical', asOf: nowSec() - 30, reportedBy: ['Desktop'], children: [] },
          { fingerprint: 'fp-2', label: '账号 2', value: '本周已用 20%', percent: 20, usageLevel: 'normal', asOf: nowSec() - 30, children: [] },
          { fingerprint: 'fp-3', label: '历史账号 #2', value: '本周已用 70%', percent: 70, usageLevel: 'normal', switched: true, asOf: nowSec() - 3600, children: [] },
          { fingerprint: 'fp-4', label: '个人', value: '本周已用 5%', percent: 5, usageLevel: 'normal', asOf: nowSec() - 30, children: [] },
        ],
      },
    ],
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const names = async () => {
    await page.locator('.services-band .plan').nth(1).click();
    const sheet = page.locator('.sheet[role="dialog"]');
    await expect(sheet.locator('.account-card')).toHaveCount(4);
    const all = await sheet.locator('.account-name').evaluateAll((els) => els.map((el) => el.firstChild?.textContent?.trim() ?? ''));
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);
    return all;
  };

  await page.goto('/#l=en');
  const bar = page.locator('.exhausted-bar');
  await expect(bar).toContainText('ChatGPT weekly limit reached');
  await expect(bar).toContainText('Claude (Account) weekly limit reached');
  await expect(bar).not.toContainText('plan');
  await expect(bar).not.toContainText('This week');
  expect(await names()).toEqual(['Account', 'Account 2', 'Previous account #2', '个人']);

  await page.goto('about:blank');
  await page.goto('/#l=zh-Hant');
  await expect(page.locator('.exhausted-bar')).toContainText('ChatGPT 本週額度已用完');
  const hant = await names();
  expect(hant[2]).toMatch(/^歷史(帳|賬)號 #2$/);
  expect(hant[0]).toMatch(/^(帳|賬)號$/);
  expect(hant[3]).toBe('个人'); // a name of the user's own stays as written

  await page.goto('about:blank');
  await page.goto('/#l=zh');
  await expect(page.locator('.exhausted-bar')).toContainText('ChatGPT 本周额度已用完');
  expect(await names()).toEqual(['账号', '账号 2', '历史账号 #2', '个人']);
});

test('in English and 繁體 MiniMax\'s accounts named for the default key (默认, 默认 #2) are in that language, a name of the user\'s stays (R17-08)', async ({ page }) => {
  const nowSec = () => Date.now() / 1000;
  await hub(page, {
    entriesOverride: () => [
      {
        label: 'MiniMax', module: 'minimax', category: 'subscription', value: '已用 30%', usageLevel: 'normal', share: 0.3,
        asOf: nowSec() - 30, reportedBy: ['Desktop'], children: [],
        accounts: [
          { fingerprint: 'key:mm-1', label: '默认', value: '已用 30%', percent: 30, usageLevel: 'normal', asOf: nowSec() - 30, reportedBy: ['Desktop'], children: [] },
          { fingerprint: 'key:mm-2', label: '默认 #2', value: '已用 10%', percent: 10, usageLevel: 'normal', asOf: nowSec() - 30, reportedBy: ['Laptop'], children: [] },
          { fingerprint: 'key:mm-3', label: '工作', value: '已用 5%', percent: 5, usageLevel: 'normal', asOf: nowSec() - 30, children: [] },
        ],
      },
    ],
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const names = async () => {
    await page.locator('.services-band .plan').first().click();
    const sheet = page.locator('.sheet[role="dialog"]');
    await expect(sheet.locator('.account-card')).toHaveCount(3);
    const all = await sheet.locator('.account-name').evaluateAll((els) => els.map((el) => el.firstChild?.textContent?.trim() ?? ''));
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);
    return all;
  };
  await page.goto('/#l=en');
  expect(await names()).toEqual(['Default', 'Default #2', '工作']);
  await page.goto('about:blank');
  await page.goto('/#l=zh-Hant');
  expect(await names()).toEqual(['默認', '默認 #2', '工作']);
  await page.goto('about:blank');
  await page.goto('/#l=zh');
  expect(await names()).toEqual(['默认', '默认 #2', '工作']);
});

test('the Hub update notice closed for a version stays closed when the device on it goes, and comes back for a newer one (R15-29)', async ({ page }) => {
  const versions: Record<string, string> = { a: '6.0.42', b: '6.0.45' };
  const h = await hub(page, {
    devices: (now, todayDay) => Object.entries(versions).map(([id, version]) => ({
      id, name: `Mac ${id}`, os: 'macos', arch: 'aarch64', version, online: true, lastSeen: now, lastUsage: now - 30,
      state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10, live: 'on' as const,
      today: { day: todayDay, tokens: 1000, outputTokens: 10, requests: 1, costUsd: 0.01 },
    })),
  });
  h.hubVersion = '6.0.40';
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&admin=agent-key');
  const notice = page.locator('.hub-update');
  await expect(notice).toContainText('Hub 可更新到 6.0.45（现在 6.0.40）');
  await notice.getByRole('button', { name: '关闭提示' }).click();
  await expect(notice).toHaveCount(0);
  // The device on 6.0.45 removed: 6.0.42 is older than what was closed, nothing said.
  delete versions.b;
  await page.reload();
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(1);
  await expect(notice).toHaveCount(0);
  // A device on a newer release than the one closed: said again.
  versions.c = '6.0.46';
  await page.reload();
  await expect(page.locator('.fleet-table a.device-row')).toHaveCount(2);
  await expect(notice).toContainText('Hub 可更新到 6.0.46（现在 6.0.40）');
});

test('on a phone, a device on an older Starmeter has its version marked on its card as on a computer\'s row (R15-29)', async ({ page }) => {
  await hub(page);
  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto('/#l=zh');
    await expect(page.locator('.fleet-cards a.device-row')).toHaveCount(3);
    const legacy = page.locator('a.device-row[href="#device=Legacy"] .mob-left');
    await expect(legacy).toHaveText('Linux · x64 · v6.0.35');
    await expect(legacy.locator('.ver.older')).toHaveText('v6.0.35');
    await expect(legacy.locator('.ver.older')).toHaveAttribute('title', '比其他设备的 Starmeter 旧，可以更新');
    const orange = await legacy.locator('.ver.older').evaluate((el) => getComputedStyle(el).color);
    expect(orange).not.toBe(await legacy.evaluate((el) => getComputedStyle(el).color));
    await expect(page.locator('a.device-row[href="#device=Desktop"] .mob-left .ver.older')).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(1);
  }
});

test('a card\'s warning keeps its room beside a long name: the name gives way, the warning is read (R15-29)', async ({ page }) => {
  const base = demo.dashboards.today.providers[2];
  const long = { ...base, id: 'claude-opus-long', name: 'Claude Opus 4.5 20251101 extended thinking preview build for the enterprise workspace of a very long team name', priceNote: '3 次未定价', subtitle: '' };
  const short = { ...base, id: 'claude-short', name: 'Claude', priceNote: '1 次未定价', subtitle: '' };
  const quiet = { ...base, id: 'claude-quiet', name: 'Claude Opus 4.5 20251101 extended thinking preview build for the enterprise workspace of a very long team name', priceNote: null, subtitle: '14 次已由 Magpie 计入' };
  await hub(page, { dashboardOverride: () => ({ providers: [long, short, quiet], cards: [long, short, quiet] }) });
  for (const [lang, warning] of [['zh', '3 次未定价'], ['en', null]] as const) {
    for (const width of [390, 1240]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(`/#l=${lang}`);
      const card = (id: string) => page.locator(`.card[data-card="${id}"]`);
      await expect(card('claude-opus-long')).toBeVisible();
      // The cards laid out in their columns (a moment after the page opens).
      await expect.poll(() => card('claude-opus-long').evaluate((el) => el.getBoundingClientRect().width)).toBeGreaterThan(width * 0.4);
      const seen = await card('claude-opus-long').evaluate((el) => {
        const who = el.querySelector('.head .who')!.getBoundingClientRect();
        const name = el.querySelector<HTMLElement>('.head .name')!;
        const notes = el.querySelector<HTMLElement>('.head .notes')!;
        const note = notes.querySelector<HTMLElement>('.note.warning')!;
        return {
          notes: notes.getBoundingClientRect().width, inside: notes.getBoundingClientRect().right <= who.right + 0.5,
          whole: note.scrollWidth <= note.clientWidth + 0.5, text: note.textContent, nameCut: name.scrollWidth > name.clientWidth,
        };
      });
      expect(seen.notes).toBeGreaterThan(40);
      expect(seen.inside).toBe(true);
      expect(seen.whole).toBe(true);
      expect(seen.nameCut).toBe(true);
      if (warning) expect(seen.text).toBe(warning);
      // A short name keeps all of itself beside its warning; a quiet note still gives way to a long name.
      expect(await card('claude-short').locator('.head .name').evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
      const quietNote = await card('claude-quiet').locator('.head .notes').evaluate((el) => el.getBoundingClientRect().width);
      expect(quietNote).toBeLessThan(1);
    }
  }
});

test('a device\'s today curve takes an hour it couldn\'t count as nothing, never below its base line, and each curve fills from its own gradient (R15-29)', async ({ page }) => {
  const hours = Array.from({ length: 24 }, (_, h) => (h === 3 ? null : h === 6 ? -500 : h === 9 ? 1000 : h === 10 ? 600 : 0));
  await hub(page, {
    dashboardOverride: () => ({
      deviceList: ['Desktop', 'Legacy', 'Server'].map((id) => ({ id, name: id, online: true, fresh: true, tokens: 1000, requests: 1, costUsd: 0.01, todayHours: hours })),
    }),
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.fleet-table .col-spark svg')).toHaveCount(3);
  const curves = await page.locator('.fleet-table .col-spark svg').evaluateAll((svgs) => svgs.map((svg) => {
    const base = Number(svg.querySelector('line.base')!.getAttribute('y1'));
    const line = svg.querySelector<SVGPathElement>('path.line')!;
    const length = line.getTotalLength();
    let lowest = -Infinity;
    for (let i = 0; i <= 200; i++) lowest = Math.max(lowest, line.getPointAtLength((length * i) / 200).y);
    const fill = svg.querySelector('path[fill^="url("]')!.getAttribute('fill')!;
    const id = /url\(#(.+)\)/.exec(fill)![1];
    return { below: lowest - base, id, defined: svg.querySelectorAll(`[id="${id}"]`).length };
  }));
  for (const c of curves) {
    expect(c.below).toBeLessThanOrEqual(0.5);
    expect(c.defined).toBe(1);
  }
  expect(new Set(curves.map((c) => c.id)).size).toBe(3);
});

test('a dialog over a sheet: the bars stay the page\'s, both dims fade out toward the top, the dialog\'s card unmasked (BAR-DIM-3)', async ({ page }) => {
  await hub(page, {
    entriesOverride: () => [{
      label: 'Claude 订阅', module: 'claude-subscription', category: 'subscription', value: '本周已用 46%', usageLevel: 'normal', share: 0.46,
      asOf: Date.now() / 1000 - 30, reportedBy: ['Desktop'], children: [],
      gauges: [{ label: '5 小时', used: 15, level: 'normal', place: 0 }, { label: '本周', used: 46, level: 'normal', place: 1 }],
    }],
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh&device=Desktop&admin=agent-key');
  await expect(page.locator('.services-band .plan')).toHaveCount(1);
  const bars = () => page.evaluate(() => ({
    top: document.documentElement.style.getPropertyValue('--bar-top'),
    bottom: document.documentElement.style.getPropertyValue('--bar-bottom'),
  }));
  const before = await bars();
  await page.locator('.services-band .plan').first().click();
  await expect(page.locator('.sheet[role="dialog"]')).toBeVisible();
  // The dialog to remove the device, opened over the sheet (its menu is behind the sheet's dim, so by the page's own
  // hand rather than a pointer).
  await page.evaluate(() => document.querySelector<HTMLElement>('.more-btn')!.click());
  await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((m) => m.textContent?.includes('移除设备'))!.click());
  await expect(page.locator('.confirm-card[role="dialog"]')).toBeVisible();
  await page.waitForTimeout(300);
  expect(await bars()).toEqual(before);
  const masks = await page.evaluate(() => {
    const mask = (el: Element, pseudo?: string) => { const s = getComputedStyle(el, pseudo); return s.maskImage || s.webkitMaskImage; };
    return {
      sheet: mask(document.querySelector('.sheet-backdrop')!, '::before'),
      dialog: mask(document.querySelector('.confirm-backdrop')!, '::before'),
      dialogColour: getComputedStyle(document.querySelector('.confirm-backdrop')!, '::before').backgroundColor,
      card: mask(document.querySelector('.confirm-card')!),
    };
  });
  expect(masks.sheet).toContain('linear-gradient');
  expect(masks.dialog).toBe(masks.sheet);
  expect(masks.dialogColour).toBe('rgba(5, 10, 30, 0.56)');
  expect(masks.card).toBe('none');
  // The dialog's card still takes the pointer over its own dim.
  await page.getByRole('button', { name: '取消' }).click();
  await expect(page.locator('.confirm-card')).toHaveCount(0);
  expect(await bars()).toEqual(before);
});

test('the Hub\'s login page is the night sky in every theme, and so are the phone\'s bars over it; signed in, they take the theme (R15-29)', async ({ page }) => {
  const h = await hub(page);
  h.password = true;
  await page.setViewportSize({ width: 390, height: 844 });
  const top = () => page.evaluate(() => document.documentElement.style.getPropertyValue('--bar-top').toUpperCase());
  for (const theme of ['light', 'dark', 'sketch']) {
    await page.goto('about:blank');
    await page.goto('/#l=zh');
    await page.evaluate((t) => localStorage.setItem('starmeter.stage.theme', t), theme);
    await page.reload();
    await expect(page.locator('.login input[type="password"]')).toBeVisible();
    await expect.poll(top).toBe('#1A2D64');
  }
  // Signed in on 浅色: the page's own light sky.
  await page.evaluate(() => localStorage.setItem('starmeter.stage.theme', 'light'));
  await page.reload();
  await page.locator('.login input[type="password"]').fill('test-password');
  await page.locator('.login button').click();
  await expect(page.locator('.device-row').first()).toBeVisible();
  await expect.poll(top).toBe('#DCE3FF');
});

test('R22: sharing from Live waits for current statistics, recovers from a failed read and keeps the live page usable', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/#l=zh');
  await expect(page.locator('.device-row').first()).toBeVisible();
  h.version++;
  await page.locator('.hub-nav button').nth(1).click();
  await expect(page.locator('.plot h2')).toBeVisible();
  const share = page.locator('header.bar .share-btn');
  await page.route('**/api/v1/snapshot**', route => route.fulfill({ status: 503, body: '{}' }), { times: 1 });
  await share.click();
  await expect(page.locator('.hub-notice')).toContainText('统计加载失败');
  await expect(page.locator('.share-page')).toHaveCount(0);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  let release!: () => void;
  const wait = new Promise<void>(res => { release = res; });
  await page.route('**/api/v1/snapshot**', async route => { await wait; await route.fallback(); }, { times: 1 });
  try {
    await share.click();
    await expect(share).toHaveAttribute('aria-busy', 'true');
    await expect(page.locator('.share-page')).toHaveCount(0);
  } finally { release(); }
  await expect(page.locator('.share-page img')).toBeVisible();
  await page.locator('.share-page .back button').click();
  await expect(page.locator('.plot h2')).toBeVisible();
});

test('R22: the Credits unit is separated from its digits and partial pricing stays distinct from unknown pricing', async ({ page }) => {
  const base = demo.dashboards.today.providers[2];
  const credit = { ...base, id: 'qoder', name: 'Qoder', tokens: 0, cost: null, credits: 5, unpriced: 1,
    models: [{ name: 'qfmodel', tokens: 0, credits: 5, share: 1 }] };
  const partial = { ...base, id: 'claude', name: 'Claude', tokens: 200, cost: 1.25, unpriced: 1,
    models: [{ name: 'Claude', tokens: 200, share: 1, priceNote: '1 次未定价' }] };
  await hub(page, { dashboardOverride: () => ({ providers: [partial, credit], cards: [partial, credit] }) });
  await page.goto('/#l=zh');
  for (const width of [320, 1280]) {
    await page.setViewportSize({ width, height: 810 });
    const card = page.locator('[data-card="qoder"]');
    await expect(card.locator('.head .number')).toHaveAttribute('data-value', '5.0 Credits');
    await expect(card.locator('.model-amount')).toHaveText('5.0 Credits');
    await expect.poll(() => card.locator('.head .drawn .mark').evaluateAll((marks) =>
      marks.find((mark) => mark.textContent === ' ')?.getBoundingClientRect().width ?? 0)).toBeGreaterThan(1);
    const note = page.locator('[data-card="claude"] .unpriced');
    await expect(note).toHaveText('1 次未定价');
    // Visible text, including the last character, must fit before the bar even at 320px.
    expect(await note.evaluate(el => {
      const box = el.closest('.model-name')!.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(el);
      return [...range.getClientRects()].every(r => r.left >= box.left - 1 && r.right <= box.right + 1 && r.bottom <= box.bottom + 1);
    })).toBe(true);
  }
});
