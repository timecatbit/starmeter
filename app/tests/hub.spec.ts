import { expect, test, type Page } from '@playwright/test';
import demo from '../ui/fixtures/default.json' with { type: 'json' };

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
  today?: { day: string; tokens: number; outputTokens: number; requests: number; costUsd?: number };
  fresh?: boolean;
};

type MockPoint = {
  t: number;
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
  points?: (now: number, deviceFilter: string | null) => MockPoint[];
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
    deleteFails: false,
    deviceCount: 3,
    seq: 1,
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
    if (state.password && headers['x-starmeter-token'] !== 'test-password') {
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
      let points: MockPoint[] = [];
      let events: MockEvent[] = [];
      if (watch) {
        const rawPoints = state.customPoints
          ?? (options?.points
            ? options.points(now, devFilter)
            : since === 0 && state.live
              ? [
                  { t: now - 4, device: 'Desktop', rate: 0, tools: {}, output: 1000, outputs: { claude: 1000 } },
                  { t: now - 2, device: 'Desktop', rate: 200, tools: { claude: 200 }, output: 1400, outputs: { claude: 1400 } },
                ]
              : []);
        points = rawPoints.filter((p) => !state.deletedIds.has(p.device) && (!devFilter || p.device === devFilter));
        const rawEvents = state.customEvents
          ?? (options?.events
            ? options.events(now)
            : since === 0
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
          ...(watch ? { samples: { seq: state.seq, points }, events } : {}),
          hubCanDelete: state.canDelete,
          hubAuthProtected: state.password,
        },
      });
    }
    if (url.pathname.endsWith('/snapshot')) {
      const etag = `"${state.version}-${url.searchParams.get('device') ?? 'all'}-${url.searchParams.get('range') ?? 'today'}-${url.searchParams.get('group') ?? 'tool'}"`;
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
      const now = Date.now() / 1000;
      const dt = new Date(now * 1000);
      const todayDay = `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`;
      const curDevices = (options?.devices ? options.devices(now, todayDay) : []).filter((d) => !state.deletedIds.has(d.id));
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
            ...noUsage,
            ...(deviceList ? { deviceList } : {}),
            ...(matched ? { deviceName: matched.name } : {}),
            ...(options?.dashboardOverride ? options.dashboardOverride(url.searchParams) : {}),
            rangeKey: url.searchParams.get('range') ?? 'today',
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

test('two-layer / three-page navigation, purity rules, scroll restore, polling cadence, and background pause', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  h.working = true;
  await page.clock.install();
  await page.setViewportSize({ width: 390, height: 640 });
  await page.goto('/#l=zh');

  // 1. Home page (`#`): NO device filter chips beside 统计, NO selected highlight on device rows, friendly chip names.
  await expect(page.locator('.machine strong')).toHaveText(['Desktop', 'Legacy', 'Server']);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.locator('.machine.selected')).toHaveCount(0);
  await expect(page.locator('.machine .meta').first()).toContainText('Apple 芯片');
  await expect(page.locator('.machine .meta').nth(2)).toContainText('x64');
  expect(h.calls[0].get('watch')).toBe('0');
  expect(h.calls[0].get('fresh')).toBe('1');
  expect(h.calls[0].has('device')).toBe(false);
  await expect.poll(() => h.snapshots.length).toBe(1);
  expect(h.snapshots[0].device).toBeNull();
  expect(await page.title()).toBe('Starmeter Hub');

  // Scroll Home down, then open Desktop -> `#device=Desktop` at scroll 0.
  await page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('.stage .scroll')!;
    el.scrollTop = 260;
  });
  const savedHomeScroll = await page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop);
  expect(savedHomeScroll).toBeGreaterThan(100);

  await page.locator('.machine').first().click();
  await expect(page).toHaveURL(/#l=zh&device=Desktop$|#device=Desktop/);
  expect(await page.title()).toBe('Desktop · Starmeter Hub');
  await expect(page.locator('.device-header h1')).toContainText('Desktop');
  await expect(page.locator('.device-header .back-btn')).toContainText('设备');
  // Device page purity: NO 查看实时, NO 查看统计, NO fleet list, NO device chips, top bar says Hub 已连接 (not X/Y 在线).
  await expect(page.locator('.machine')).toHaveCount(0);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.getByText('查看设备实时状态')).toHaveCount(0);
  await expect(page.getByText('查看统计')).toHaveCount(0);
  await expect(page.locator('header.bar .health')).toContainText('Hub 已连接');
  await expect(page.locator('header.bar .health')).not.toContainText('在线');
  // Device page shows 此刻, 用量, 这台设备的订阅与服务, and Share button.
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
  await expect(page.locator('.stats-title')).toHaveText('用量');
  await expect(page.locator('.plans-head').first()).toContainText('这台设备的订阅与服务');
  await expect(page.locator('.share-btn')).toBeVisible();
  // Device page polls status with watch=1&device=Desktop and fetches device snapshot.
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  expect(h.calls.at(-1)?.get('device')).toBe('Desktop');
  await expect.poll(() => h.snapshots.some((s) => s.device === 'Desktop')).toBe(true);
  expect(await page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop)).toBe(0);

  // Return via ‹ 设备 -> restores Home scroll position and drops watch=1!
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.machine')).toHaveCount(3);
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
  await expect(page.locator('.share-btn')).toHaveCount(0);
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

  // Click device from Fleet Live -> `#device=Desktop&from=live`, Back says ‹ 实时 and returns to Live.
  await page.locator('.details .list button.row', { hasText: 'Desktop' }).click();
  await expect(page).toHaveURL(/device=Desktop/);
  await expect(page).toHaveURL(/from=live/);
  await expect(page.locator('.device-header .back-btn')).toContainText('实时');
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

  // 1. Working + live on
  await page.goto('/#l=zh&device=dev-1');
  await expect(page.locator('.device-header .status-line')).toContainText('正在用 Claude · ChatGPT · 2 个会话');
  await expect(page.locator('.now-section canvas')).toBeVisible();
  await expect(page.locator('.now-section .cadence')).toContainText('实时 · 每 2 秒');

  // 2. Idle + live on
  scenario.mode = 'idle';
  await page.goto('/#l=zh&device=dev-1');
  await page.reload();
  await expect(page.locator('.device-header .status-line')).toContainText('在线 · 空闲');
  await expect(page.locator('.now-section canvas')).toBeVisible();

  // 3. Offline: NO chart
  scenario.mode = 'offline';
  await page.reload();
  await expect(page.locator('.device-header .status-line')).toContainText('离线');
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('上次在线');

  // 4. Starting: NO chart, shows 正在连线…
  scenario.mode = 'starting';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('正在连线…');

  // 5. Legacy (unsupported): NO chart, reason + heartbeat cadence on the small line below heartbeat status
  scenario.mode = 'legacy';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('版本较旧，不支持实时');
  await expect(page.locator('.now-section .sub-state')).toContainText('状态每 10 秒更新');
  await expect(page.locator('.now-section .hb-rate')).toContainText('75 Token/s');

  // 6. SwiftBar: NO chart
  scenario.mode = 'swiftbar';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('SwiftBar 版不支持实时');

  // 7. Device live off: NO chart
  scenario.mode = 'off';
  await page.reload();
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('这台设备关闭了实时');

  // 8. Hub live disabled (`liveInterval = 0`): hides 实时 tab, redirects `#view=live` to `#`, device page says Hub 已关闭实时
  scenario.mode = 'hub-off';
  h.interval = 0;
  await page.goto('/#l=zh&view=live');
  await expect(page).not.toHaveURL(/view=live/);
  await expect(page.locator('nav button')).toHaveCount(1);
  await page.goto('/#l=zh&device=dev-1');
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .sub-state')).toContainText('Hub 已关闭实时');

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

  await page.goto('/#l=zh&device=legacy-total');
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

  // Legacy URL `#view=live&device=mac-online` redirects via replaceState to `#device=mac-online&from=live`.
  await page.goto('/#l=en&view=live&device=mac-online');
  await expect(page).toHaveURL(/device=mac-online/);
  await expect(page).toHaveURL(/from=live/);
  await expect(page).not.toHaveURL(/view=live/);
  // UX-29: runningSessions === 0 omits "0 sessions" cleanly!
  await expect(page.locator('.device-header .status-line')).toHaveText('Using Claude');
  await expect(page.locator('.device-header .meta-line')).toContainText('Apple silicon');

  // Switch range to Last 7 days and group to Model, then switch device via dropdown: range & group persist, replaceState used.
  await page.locator('.stats .ranges').getByRole('radio', { name: 'Last 7 days', exact: true }).click();
  await page.locator('.stats .tabs').getByRole('radio', { name: 'Model', exact: true }).click();
  await expect(page.locator('.stats .ranges').getByRole('radio', { name: 'Last 7 days', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stats .tabs').getByRole('radio', { name: 'Model', exact: true })).toHaveAttribute('aria-checked', 'true');

  const historyLenBefore = await page.evaluate(() => history.length);
  await page.locator('.switcher-btn').click();
  await page.locator('.menu [role="option"]', { hasText: 'LinuxOffline' }).click();
  await expect(page).toHaveURL(/device=linux-off/);
  expect(await page.evaluate(() => history.length)).toBe(historyLenBefore);
  await expect(page.locator('.stats .ranges').getByRole('radio', { name: 'Last 7 days', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stats .tabs').getByRole('radio', { name: 'Model', exact: true })).toHaveAttribute('aria-checked', 'true');

  // Language switch stays on the exact same device page!
  await page.locator('.language select').selectOption('zh');
  await expect(page).toHaveURL(/device=linux-off/);
  await expect(page).toHaveURL(/l=zh/);
  await expect(page.locator('.now-section h2')).toHaveText('此刻');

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
  await expect(page).toHaveURL(/view=live/);
  await expect(page.locator('.hub-notice')).toContainText('已移除 LinuxOffline');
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

  // Hub becomes unreachable -> keeps old data dimmed, shows red status banner, stops claiming "Just now".
  await page.goto('/#l=en');
  await expect(page.locator('.machine')).toHaveCount(3);
  h.down = true;
  await page.clock.install();
  await page.clock.runFor(5200);
  await expect(page.locator('header.bar .health.bad')).toContainText('Hub unreachable');
  await expect(page.locator('.machines.stale')).toBeVisible();
  await expect(page.locator('.machine .seen')).toHaveCount(0);
});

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
      await expect(page.locator('.machine')).toHaveCount(3);
      const homeOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(homeOverflow, `home overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      if (width >= 1000) {
        await expect.poll(async () => page.evaluate(() => {
          const a = document.querySelector('.stats-a')!.getBoundingClientRect();
          const b = document.querySelector('.stats-b')!.getBoundingClientRect();
          return Math.abs(a.bottom - b.bottom);
        })).toBeLessThanOrEqual(4);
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

      // Device page
      await page.goto(`/#l=${langKey}&device=Desktop`);
      await expect(page.locator('.device-header h1')).toContainText('Desktop');
      await expect(page.locator('.now-section canvas')).toBeVisible();
      const devOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(devOverflow, `device overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      if (width >= 1000) {
        await expect.poll(async () => page.evaluate(() => {
          const a = document.querySelector('.stats-a')!.getBoundingClientRect();
          const b = document.querySelector('.stats-b')!.getBoundingClientRect();
          return Math.abs(a.bottom - b.bottom);
        })).toBeLessThanOrEqual(4);
      }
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
  await expect(page.locator('.machine')).toHaveCount(2);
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
    await page.locator('.machine').first().click();
    await deviceRequest;
    await page.locator('.device-header .back-btn').click();
    await expect(chart).toBeVisible();
    await expect(page.locator('.share-btn')).toBeVisible();
  } finally {
    release();
  }
});

test('HUB-TEST-1: desktop two-column bottom edges stay aligned across 1, 3, 6, and 10 tools and after expanding cards', async ({ page }) => {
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
      await expect(page.locator('.stats-b .card')).toHaveCount(count);
      await expect.poll(async () => page.evaluate(() => {
        const a = document.querySelector('.stats-a')!.getBoundingClientRect();
        const b = document.querySelector('.stats-b')!.getBoundingClientRect();
        return Math.abs(a.bottom - b.bottom);
      })).toBeLessThanOrEqual(4);

      // Expanding a tool card stays inside viewport without horizontal overflow.
      await page.locator('.stats-b .card .head').first().click();
      await expect(page.locator('.stats-b .card.open')).toHaveCount(1);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(overflow, `card expand overflow count=${count} ${hash}`).toBeLessThanOrEqual(1);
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
  await expect(page.locator('.machine')).toHaveCount(3);

  // Switch looks via toolbar menu (dark -> light -> sketch -> dark) across languages and widths.
  for (const [width, langKey, lightLabel, sketchLabel, darkLabel] of [
    [390, 'zh', '浅色', '手绘', '深色'],
    [768, 'zh-Hant', '淺色', '手繪', '深色'],
    [1280, 'en', 'Light', 'Sketch', 'Dark'],
  ] as const) {
    await page.setViewportSize({ width, height: 844 });
    await page.locator('.language select').selectOption(langKey);
    await page.locator('.look-btn').click();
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
