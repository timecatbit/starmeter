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
          hubCanDelete: state.canDelete || headers['x-starmeter-token'] === 'agent-key',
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

test('two-layer / three-page navigation, purity rules, scroll restore, polling cadence, and background pause', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  h.working = true;
  await page.clock.install();
  await page.setViewportSize({ width: 390, height: 640 });
  await page.goto('/#l=zh');

  // 1. Home page (`#`): NO device filter chips beside 统计, NO selected highlight on device rows, friendly chip names.
  await expect(page.locator('.device-row .dev-name')).toHaveText(['Desktop', 'Legacy', 'Server']);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.locator('.device-row.selected')).toHaveCount(0);
  await expect(page.locator('.device-row').first()).toContainText('Apple 芯片');
  await expect(page.locator('.device-row').nth(2)).toContainText('x64');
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
  await expect(page.locator('.device-header .back-btn')).toContainText('设备');
  // Device page purity: NO 查看实时, NO 查看统计, NO fleet list, NO device chips, top bar says Hub 已连接 (not X/Y 在线).
  await expect(page.locator('.device-row')).toHaveCount(0);
  await expect(page.locator('.device-chips')).toHaveCount(0);
  await expect(page.getByText('查看设备实时状态')).toHaveCount(0);
  await expect(page.getByText('查看统计')).toHaveCount(0);
  await expect(page.locator('header.bar .mode-badge')).toHaveAttribute('aria-label', 'Hub 已连接');
  // Device page shows 此刻, 用量, 这台设备的订阅 / API 服务, and Share button.
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
  await expect(page.locator('.stats-title')).toHaveText('用量');
  await expect(page.locator('.services-band .group-head').first()).toContainText('这台设备的订阅');
  await expect(page.locator('.share-btn')).toBeVisible();
  // Device page polls status with watch=1&device=Server and fetches device snapshot.
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  expect(h.calls.at(-1)?.get('device')).toBe('Server');
  await expect.poll(() => h.snapshots.some((s) => s.device === 'Server')).toBe(true);
  expect(await page.evaluate(() => document.querySelector<HTMLElement>('.stage .scroll')!.scrollTop)).toBe(0);

  // Return via ‹ 设备 -> restores Home scroll position and drops watch=1!
  await page.locator('.device-header .back-btn').click();
  await expect(page.locator('.device-row')).toHaveCount(3);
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
  const liveDesktopRow = page.locator('.details .list a.device-row', { hasText: 'Desktop' });
  await expect(liveDesktopRow).toHaveAttribute('href', '#device=Desktop&from=live');
  await liveDesktopRow.click();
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

  // 8. Hub live disabled (`liveInterval = 0`): hides 实时 tab, redirects `#view=live` to `#`, device page says Hub 已关闭实时
  scenario.mode = 'hub-off';
  h.interval = 0;
  await page.goto('/#l=zh&view=live');
  await expect(page).not.toHaveURL(/view=live/);
  await expect(page.locator('nav button')).toHaveCount(1);
  await page.goto('/#l=zh&device=dev-1');
  await expect(page.locator('.now-section canvas')).toHaveCount(0);
  await expect(page.locator('.now-section .primary-state')).toContainText('Hub 已关闭实时');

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
  await expect(page.locator('.now-section h2')).toHaveText('此刻');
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
  await expect(page).toHaveURL(/view=live/);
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

test('管理模式 is marked only in a tab holding the key, beside the Hub\'s state on a wide bar or under a narrow one, and leaves on a click; a visitor is told when 实时 pauses and how it wouldn\'t', async ({ page }) => {
  const h = await hub(page);
  h.live = true;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh&view=live');
  // A visitor's tab: no mark, and under the live chart when it pauses and how to keep it on.
  await expect(page.locator('.pause-note')).toContainText('10 分钟没人操作会暂停');
  await expect(page.locator('.pause-note')).toContainText('管理模式');
  await expect(page.locator('.admin-chip, .hub-admin-bar')).toHaveCount(0);
  await page.goto('about:blank');
  await page.goto('/#l=zh&view=live&admin=agent-key');
  const chip = page.locator('header.bar .admin-chip');
  await expect(chip).toContainText('管理模式');
  await expect(page.locator('.pause-note')).toHaveCount(0);
  // Beside the Hub's state, the bar still one line.
  const mids = await page.locator('header.bar .hub-bar-right > *').evaluateAll((all) => [...new Set(all.map((one) => { const b = one.getBoundingClientRect(); return Math.round(b.top + b.height / 2); }))]);
  expect(mids).toHaveLength(1);
  await page.getByRole('button', { name: '退出管理模式' }).click();
  await expect(chip).toHaveCount(0);
  await expect(page.locator('.pause-note')).toBeVisible();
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
        // Fixed semantic bands: trend top aligns with first card top, charts stay in .stats-a, services sit full-width below.
        await expect.poll(async () => page.evaluate(() => {
          const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
          const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
          return Math.abs(trend.top - card.top);
        })).toBeLessThanOrEqual(2);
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

      // Device page
      await page.goto(`/#l=${langKey}&device=Desktop`);
      await expect(page.locator('.device-header h1')).toContainText('Desktop');
      await expect(page.locator('.now-section canvas')).toBeVisible();
      const devOverflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(devOverflow, `device overflow ${width} ${langKey}`).toBeLessThanOrEqual(1);
      if (width >= 1000) {
        // Fixed semantic bands: trend top aligns with first card top, charts stay in .stats-a, services sit full-width below.
        await expect.poll(async () => page.evaluate(() => {
          const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
          const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
          return Math.abs(trend.top - card.top);
        })).toBeLessThanOrEqual(2);
        await expect(page.locator('.stats-b .shares')).toHaveCount(0);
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
      // Fixed band consistency: trend top aligns with first card top; share ring stays in .stats-a (hidden for 1 tool).
      await expect.poll(async () => page.evaluate(() => {
        const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
        const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
        return Math.abs(trend.top - card.top);
      }), { message: `trend/card top alignment count=${count} ${hash}` }).toBeLessThanOrEqual(1);
      await expect(page.locator('.stats-b .shares')).toHaveCount(0);
      await expect(page.locator('.stats-a .shares')).toHaveCount(count >= 2 ? 1 : 0);
      // Every tool card is expanded by default with no collapse chevron.
      await expect(page.locator('.stats .card.open')).toHaveCount(count);
      await expect(page.locator('.stats .card .chevron')).toHaveCount(0);
      // No gap beside the charts: when the cards are taller than the charts, the right column ends where the charts do and
      // the rest go on in two columns under both, neither column much shorter than the other.
      const band = await page.evaluate(() => {
        document.getAnimations().forEach((a) => { if (a.effect?.getTiming().iterations !== Infinity) a.finish(); });
        const a = document.querySelector('.stats-a')!.getBoundingClientRect();
        const b = document.querySelector('.stats-b')!.getBoundingClientRect();
        const lanes = [...document.querySelectorAll('.stats-c .lane')].map((l) => l.getBoundingClientRect().height);
        return { beside: document.querySelectorAll('.stats-b .card').length, under: document.querySelectorAll('.stats-c .card').length, bottoms: Math.abs(a.bottom - b.bottom), lanes };
      });
      if (band.under) {
        expect(band.bottoms, `charts and cards end together count=${count} ${hash}`).toBeLessThanOrEqual(2);
        expect(band.beside + band.under).toBe(count);
        expect(Math.max(...band.lanes) - Math.min(...band.lanes), `columns under the charts end near each other count=${count} ${hash}`).toBeLessThanOrEqual(180);
      }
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
    await expect(page.locator('.fleet-head-row')).toHaveAttribute('aria-hidden', 'true');

    // HUB-ROW-2 order: .hub-totals -> .hub-fleet -> .stats.hub-breakdown, full width.
    const layoutInfo = await page.evaluate(() => {
      const totals = document.querySelector('.hub-totals')!.getBoundingClientRect();
      const ranges = document.querySelector('.hub-totals .ranges')!.getBoundingClientRect();
      const fleet = document.querySelector('.hub-fleet')!.getBoundingClientRect();
      const stats = document.querySelector('.stats.hub-breakdown')!.getBoundingClientRect();
      const table = document.querySelector('.fleet-table')!.getBoundingClientRect();
      const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
      const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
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
      // HUB-ROW-2 §5: on 1440x900 first screen, all 4 devices AND top of trend & tool card are visible.
      expect(layoutInfo.lastRowBottom, '4 devices fit in first screen').toBeLessThan(900);
      expect(layoutInfo.trendTop, 'trend top peeks into first screen').toBeLessThan(900);
      expect(layoutInfo.cardTop, 'card top peeks into first screen').toBeLessThan(900);
    }

    // Column left/right edge alignment between header and EVERY row <= 1px.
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

  // Working row: `工作中` pill, `Claude · ChatGPT · 2 个会话`, `12.8 Token/s`, `$4.56`, `321.0K`, `28`.
  const workRow = page.locator('a.device-row[href="#device=dev-working"]');
  await expect(workRow.locator('.status-pill')).toHaveText('工作中');
  await expect(workRow.locator('.status-detail')).toHaveText('Claude · ChatGPT · 2 个会话');
  await expect(workRow.locator('.col-rate')).toHaveText('12.8 Token/s');
  await expect(workRow.locator('.col-cost')).toHaveText('$4.56');
  await expect(workRow.locator('.col-tokens')).toHaveText('321.0K');
  await expect(workRow.locator('.col-req')).toHaveText('28');
  await expect(workRow).toHaveAttribute('aria-label', /WorkMac.*工作中.*\$4\.56/);

  // Online idle row: `在线` pill, NO follow-up sentence, NO `刚刚`, `0` rate.
  const idleRow = page.locator('a.device-row[href="#device=dev-idle"]');
  await expect(idleRow.locator('.status-pill')).toHaveText('在线');
  await expect(idleRow.locator('.status-detail')).toHaveCount(0);
  await expect(idleRow).not.toContainText('刚刚');
  await expect(idleRow.locator('.col-rate')).toHaveText('0');

  // Offline rows: `离线` pill, `上次在线 ...`, `—` rate; earlier day includes month/day date.
  const offTodayRow = page.locator('a.device-row[href="#device=dev-off-today"]');
  await expect(offTodayRow.locator('.status-pill')).toHaveText('离线');
  await expect(offTodayRow.locator('.status-detail')).toContainText('上次在线');
  await expect(offTodayRow.locator('.col-rate')).toHaveText('—');
  // Offline old (`fresh: false`) shows `—` across all 3 columns with excluded hover tooltip.
  const offOldRow = page.locator('a.device-row[href="#device=dev-off-old"]');
  await expect(offOldRow.locator('.status-detail')).toHaveText(/上次在线 .*\d+.*:/);
  await expect(offOldRow.locator('.col-cost')).toHaveText('—');
  await expect(offOldRow.locator('.col-tokens')).toHaveText('—');
  await expect(offOldRow.locator('.col-req')).toHaveText('—');
  await expect(offOldRow.locator('.col-cost')).toHaveAttribute('title', '这台设备的数据过期，未计入');
  await expect(offOldRow.locator('.col-tokens')).toHaveAttribute('title', '这台设备的数据过期，未计入');
  await expect(offOldRow.locator('.col-req')).toHaveAttribute('title', '这台设备的数据过期，未计入');

  // Fresh device with 0 usage shows `$0.00`, `0`, `0` (not `—`); online never-uploaded (`lastUsage = 0`, even with `fresh: true`) shows `—` with HUB-ROW-3 tooltip!
  const legacyRow = page.locator('a.device-row[href="#device=dev-legacy"]');
  await expect(legacyRow.locator('.col-cost')).toHaveText('$0.00');
  await expect(legacyRow.locator('.col-tokens')).toHaveText('0');
  await expect(legacyRow.locator('.col-req')).toHaveText('0');
  const dup2Row = page.locator('a.device-row[href="#device=dev-dup-2"]');
  await expect(dup2Row.locator('.col-cost')).toHaveText('—');
  await expect(dup2Row.locator('.col-tokens')).toHaveText('—');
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
  // while keeping status pill, `此刻` rate, and `今天每小时` unchanged!
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true }).click();
  await expect(page.locator('.hub-totals .ranges').getByRole('radio', { name: '近 7 天', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('近 7 天');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');
  await expect(workRow.locator('.col-cost')).toHaveText('$99.99');
  await expect(workRow.locator('.col-tokens')).toHaveText('10.00M');
  await expect(workRow.locator('.col-req')).toHaveText('999');
  await expect(workRow.locator('.status-pill')).toHaveText('工作中');
  await expect(workRow.locator('.col-rate')).toHaveText('12.8 Token/s');

  // Switch back to `今天` -> restores today header & figures.
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '今天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天');
  await expect(workRow.locator('.col-cost')).toHaveText('$4.56');
  await expect(workRow.locator('.col-tokens')).toHaveText('321.0K');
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

test('HUB-ROW-2: totals bottom alignment, 1000px stacked KPIs, right-aligned tabs, trend/card top alignment, and atomic range switching', async ({ page }) => {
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

  // 1. Totals alignment at 1440, 1240, and 1000 (stacked KPIs when right col < 350px).
  for (const width of [1440, 1240, 1000]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/#l=zh');
    await expect(page.locator('.fleet-table a.device-row')).toHaveCount(3);
    const m = await page.evaluate(() => {
      const amount = document.querySelector('.hub-totals .amount')!.getBoundingClientRect();
      const figs = document.querySelector('.hub-totals .figures')!.getBoundingClientRect();
      const statsA = document.querySelector('.stats-a')!.getBoundingClientRect();
      const statsB = document.querySelector('.stats-b')!.getBoundingClientRect();
      const tabs = document.querySelector('.hub-tabs-row .pills')!.getBoundingClientRect();
      const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
      const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
      const stacked = document.querySelector('.hub-totals')!.classList.contains('stacked');
      return {
        stacked,
        bottomDiff: Math.abs(amount.bottom - figs.bottom),
        figsTop: figs.top,
        amountBottom: amount.bottom,
        figsWidth: figs.width,
        totalWidth: document.querySelector('.hub-totals')!.getBoundingClientRect().width,
        tabsRightDiff: Math.abs(tabs.right - statsB.right),
        tabsAboveRightCol: tabs.left >= statsB.left - 1,
        trendCardTopDiff: Math.abs(trend.top - card.top),
        rightColMatch: Math.abs(figs.right - statsB.right),
        leftColMatch: Math.abs(amount.left - statsA.left),
      };
    });
    if (width >= 1240) {
      expect(m.stacked, `w=${width} side-by-side`).toBe(false);
      expect(m.bottomDiff, `w=${width} KPI bottom aligns with amount bottom <= 1px`).toBeLessThanOrEqual(1);
      expect(m.rightColMatch, `w=${width} KPI aligns with right column`).toBeLessThanOrEqual(2);
    } else {
      // 1000px: right col = (920 - 28) / 2.6 = 343.1 < 350 -> stacked below amount full width!
      expect(m.stacked, `w=${width} stacks KPIs`).toBe(true);
      expect(m.figsTop, `w=${width} KPIs below amount`).toBeGreaterThanOrEqual(m.amountBottom - 1);
      expect(Math.abs(m.figsWidth - m.totalWidth), `w=${width} KPIs full width`).toBeLessThanOrEqual(2);
    }
    expect(m.tabsRightDiff, `w=${width} tabs right-aligned with right column`).toBeLessThanOrEqual(2);
    expect(m.tabsAboveRightCol, `w=${width} tabs sit over right column`).toBe(true);
    // Wait for `.card.enter` 0.5s rise animation to settle before measuring `getBoundingClientRect().top`.
    await expect.poll(async () => page.evaluate(() => {
      const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
      const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
      return Math.abs(trend.top - card.top);
    }), { message: `w=${width} trend top aligns with card top <= 1px` }).toBeLessThanOrEqual(1);
    const clippedTotals = await cutWords(page, '.hub-totals');
    expect(clippedTotals, `w=${width} no clipped words in totals`).toEqual([]);
  }

  // 2. Atomic range switch (`今天` -> `近 7 天` -> `今天`): frame-by-frame check that totals & device table NEVER desync!
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/#l=zh');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$4.00');
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-cost')).toHaveText('$1.50');
  await expect(page.locator('a.device-row[href="#device=dev-c"] .col-cost')).toHaveText('—');
  await expect(page.locator('a.device-row[href="#device=dev-c"] .col-cost')).toHaveAttribute('title', '这台设备的数据过期，未计入');

  // Install a DOM observer checking every frame during range transitions for any split frame!
  await page.evaluate(() => {
    (window as unknown as { __desyncFrames: string[] }).__desyncFrames = [];
    const check = () => {
      const topRange = document.querySelector('.hub-totals .hero-label .range')?.textContent?.trim();
      const headRange = document.querySelector('.fleet-head-row .col-cost')?.textContent?.trim();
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
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');

  release7d();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('近 7 天');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$40.00');
  await expect(page.locator('.hub-totals .figures .figure-value .number').first()).toHaveAttribute('data-value', '3.00M');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$25.00');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-tokens')).toHaveText('2.00M');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-req')).toHaveText('200');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-cost')).toHaveText('$15.00');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-tokens')).toHaveText('1.00M');
  await expect(page.locator('a.device-row[href="#device=dev-b"] .col-req')).toHaveText('100');
  // Status & live rate & today spark column stay intact!
  await expect(page.locator('a.device-row[href="#device=dev-a"] .status-pill')).toHaveText('工作中');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-rate')).toHaveText('45.2 Token/s');
  await expect(page.locator('.fleet-head-row .col-spark')).toHaveText('今天每小时');

  // Switch back to `今天` and verify atomic switch back.
  await page.locator('.hub-totals .ranges').getByRole('radio', { name: '今天', exact: true }).click();
  await expect(page.locator('.fleet-head-row .col-cost')).toHaveText('今天');
  await expect(page.locator('.hub-totals .amount .number')).toHaveAttribute('data-value', '$4.00');
  await expect(page.locator('a.device-row[href="#device=dev-a"] .col-cost')).toHaveText('$2.50');

  const desyncFrames = await page.evaluate(() => (window as unknown as { __desyncFrames: string[] }).__desyncFrames);
  expect(desyncFrames).toEqual([]);

  // 3. STYLE-1: Hub Device page uses the exact same totals band as Hub Home (aligned at 1440/1240, stacked at 1000, ranges + tabs on one row).
  const measureTotals = () => page.evaluate(() => {
    const title = document.querySelector('.hub-totals .stats-head')!;
    const amount = document.querySelector('.hub-totals .amount')!;
    const figs = document.querySelector('.hub-totals .figures')!;
    const fig = document.querySelector('.hub-totals .figure')!;
    const ar = amount.getBoundingClientRect();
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
      bottomDiff: Math.abs(ar.bottom - fr.bottom),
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
  expect(devTotals.bottomDiff).toBeLessThanOrEqual(1);

  for (const width of [1440, 1240, 1000]) {
    await page.setViewportSize({ width, height: 900 });
    await expect.poll(async () => page.evaluate(() => {
      const r = document.querySelector('.hub-totals .ranges')!.getBoundingClientRect();
      const t = document.querySelector('.hub-totals .tabs')!.getBoundingClientRect();
      return Math.abs((r.top + r.bottom) / 2 - (t.top + t.bottom) / 2);
    }), { message: `device page ranges/tabs row alignment w=${width}` }).toBeLessThanOrEqual(1);
    if (width < 1240) await expect(page.locator('.hub-totals')).toHaveClass(/\bstacked\b/);
    else await expect(page.locator('.hub-totals')).not.toHaveClass(/\bstacked\b/);
    await expect.poll(async () => page.evaluate(() => {
      const trend = document.querySelector('.stats-a .trend')!.getBoundingClientRect();
      const card = document.querySelector('.stats-b .card')!.getBoundingClientRect();
      return Math.abs(trend.top - card.top);
    }), { message: `device page trend/card top w=${width}` }).toBeLessThanOrEqual(1);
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

  // HUB-DISP-4 on Desktop Device page: HubDeviceHeader & HubDeviceNow side-by-side matching .stats columns, top & bottom aligned!
  await swiftRow.click();
  await expect(page.locator('.hub-device-pair .device-header')).toBeVisible();
  await expect(page.locator('.hub-device-pair .now-section')).toBeVisible();
  const pairMetrics = await page.evaluate(() => {
    const headEl = document.querySelector('.hub-device-pair .device-header')!;
    const head = headEl.getBoundingClientRect();
    const headCard = document.querySelector('.hub-device-pair .device-card')!.getBoundingClientRect();
    const nowSecEl = document.querySelector('.hub-device-pair .now-section')!.getBoundingClientRect();
    const nowCard = document.querySelector('.hub-device-pair .now-card')!.getBoundingClientRect();
    const statsA = document.querySelector('.stats-a')!.getBoundingClientRect();
    const statsB = document.querySelector('.stats-b')!.getBoundingClientRect();
    const headCs = getComputedStyle(headEl);
    return {
      sideBySide: nowSecEl.left > head.right,
      leftAlignDiff: Math.abs(head.left - statsA.left),
      rightAlignDiff: Math.abs(nowSecEl.right - statsB.right),
      cardTopDiff: Math.abs(headCard.top - nowCard.top),
      bottomDiff: Math.abs(head.bottom - nowSecEl.bottom),
      wrapperBackdrop: headCs.backdropFilter || headCs.webkitBackdropFilter || 'none',
    };
  });
  expect(pairMetrics.sideBySide).toBe(true);
  expect(pairMetrics.leftAlignDiff).toBeLessThanOrEqual(2);
  expect(pairMetrics.rightAlignDiff).toBeLessThanOrEqual(2);
  expect(pairMetrics.cardTopDiff).toBeLessThanOrEqual(1);
  expect(pairMetrics.bottomDiff).toBeLessThanOrEqual(2);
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

  // Dark / Light / Sketch icon color matches adjacent share button, and sketch never applies wobble filter to GitHubMark.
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
