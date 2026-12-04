import { expect, test, type Page } from '@playwright/test';
import demo from '../ui/fixtures/default.json' with { type: 'json' };

async function hub(page: Page, dashboardOverride = (): Record<string, unknown> => ({})) {
  const state = {
    version: 1, interval: 2, live: false, working: false, down: false, password: false, deviceCount: 3, offlineSince: 0, showEvent: false,
    calls: [] as URLSearchParams[], snapshots: [] as (string | null)[], legacyCalls: 0,
  };
  // WebKit's request interceptor rejects all 3xx fulfill calls. Restore the empty 304 at the fetch boundary.
  await page.addInitScript(() => {
    const fetch = window.fetch.bind(window);
    window.fetch = async (...args) => {
      const response = await fetch(...args);
      return response.headers.has('x-fixture-not-modified') ? new Response(null, { status: 304, headers: response.headers }) : response;
    };
  });
  await page.route('**/api/v1/**', async (route) => {
    const url = new URL(route.request().url()), headers = route.request().headers();
    if (state.password && headers['x-starmeter-token'] !== 'test-password') return route.fulfill({ status: 401, body: '{}' });
    if (url.pathname.endsWith('/status')) {
      state.calls.push(url.searchParams);
      if (state.down) return route.fulfill({ status: 503, body: '{}' });
      const now = Date.now() / 1000;
      const d = new Date(now * 1000);
      const todayDay = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
      const devices = Array.from({ length: state.deviceCount }, (_, i) => ['Desktop', 'Legacy', 'Server'][i] ?? 'Device ' + (i + 1)).map((name, i) => ({
        id: name, name, os: i === 0 ? 'macos' : 'linux', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
        state: state.working ? 'working' : 'idle', runningSessions: state.working ? 1 : 0, activeTools: state.working ? ['claude'] : [], outputRate: 42, next: 2,
        today: { day: todayDay, tokens: 123456, costUsd: 1.42, requests: 14 }, live: i === 1 ? 'unsupported' : state.live ? 'on' : 'starting',
      }));
      if (state.offlineSince) {
        for (const device of devices) {
          device.online = false;
          device.live = 'off';
          device.lastSeen = state.offlineSince;
        }
      }
      const initialSamples = state.offlineSince && !url.searchParams.has('since');
      const points = initialSamples ? [{ device: 'Desktop', t: state.offlineSince - 4, rate: 20, tools: { claude: 20 } }] : [];
      return route.fulfill({
        json: {
          now, devices, heartbeat: 10, liveInterval: state.interval, usageVersion: state.version,
          ...(url.searchParams.get('watch') === '1'
            ? { samples: { seq: 1, points }, events: state.showEvent ? [{ seq: 1, t: now, device: 'Desktop', name: 'Desktop', kind: 'online', tools: [] }] : [] }
            : {}),
          hubCanDelete: false, hubAuthProtected: state.password,
        },
      });
    }
    if (url.pathname.endsWith('/snapshot')) {
      const etag = '"' + state.version + '"';
      state.snapshots.push(headers['if-none-match'] ?? null);
      if (headers['if-none-match'] === etag) return route.fulfill({ status: 200, headers: { etag, 'x-fixture-not-modified': '1' }, body: '' });
      const noUsage = state.deviceCount === 0 ? { providers: [], cards: [], deviceList: [] } : {};
      return route.fulfill({
        headers: { etag },
        json: {
          ...demo.snapshot,
          theme: 'dark',
          appearance: 'frosted',
          dashboard: {
            ...demo.dashboards.today,
            ...noUsage,
            ...dashboardOverride(),
            rangeKey: url.searchParams.get('range') ?? 'today',
            deviceScope: url.searchParams.get('device') ?? 'all',
          },
        },
      });
    }
    state.legacyCalls++;
    return route.fulfill({ status: 404 });
  });
  await page.route((url) => url.pathname === '/', async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, body: (await res.text()).replace('<head>', '<head><meta name="starmeter-hub" content="1">') });
  });
  return state;
}

test('Devices, status polling, conditional snapshots, scoped live and background pause', async ({ page }) => {
  const h = await hub(page);
  await page.clock.install();
  await page.goto('/#l=en');
  await expect(page.locator('.machine strong')).toHaveText(['Desktop', 'Legacy', 'Server']);
  expect(h.calls[0].get('fresh')).toBe('1');
  await expect(page.getByText('Token/s', { exact: true })).toHaveCount(0);
  await expect.poll(() => h.snapshots.length).toBe(1);
  h.working = true;
  await page.clock.runFor(5100);
  await expect(page.locator('.machine .activity').first()).toContainText('Claude');
  expect(h.snapshots).toHaveLength(1);
  h.version++;
  await page.clock.runFor(5100);
  await expect.poll(() => h.snapshots.length).toBe(2);
  await page.locator('.machine').first().click();
  await expect(page).toHaveURL(/device=Desktop/);
  await expect(page.locator('.machine').first()).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('.mode-badge')).toHaveText('Hub');
  await page.getByRole('button', { name: 'View this device live' }).click();
  await expect(page).toHaveURL(/view=live/);
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('1');
  expect(h.calls.at(-1)?.get('device')).toBe('Desktop');
  h.live = true;
  await page.clock.runFor(2100);
  await expect(page.locator('.plot p')).toContainText('2s');
  await page.reload();
  await expect(page.locator('.plot')).toBeVisible();
  await page.getByRole('button', { name: 'Devices', exact: true }).click();
  await expect.poll(() => h.calls.at(-1)?.get('watch')).toBe('0');
  await page.getByRole('button', { name: 'Live', exact: true }).click();
  await expect(page.getByText('Older version · live view unavailable')).toBeVisible();
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const count = h.calls.length;
  await page.clock.runFor(6000);
  expect(h.calls).toHaveLength(count);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(() => h.calls.length).toBeGreaterThan(count);
  expect(h.calls.at(-1)?.get('fresh')).toBe('1');
  expect(h.legacyCalls).toBe(0);
});

test('returning before the device snapshot arrives restores the fleet chart at the same usage version', async ({ page }) => {
  const h = await hub(page);
  await page.goto('/#l=en');
  const chart = page.locator('.trend-chart .chart svg');
  await expect(chart).toBeVisible();
  const deviceRequest = page.waitForRequest((req) => {
    const url = new URL(req.url());
    return url.pathname === '/api/v1/snapshot' && url.searchParams.has('device');
  });
  let resume!: () => void;
  const hold = new Promise<void>((resolve) => { resume = resolve; });
  await page.route('**/api/v1/snapshot?**', async (route) => {
    if (!new URL(route.request().url()).searchParams.has('device')) return route.fallback();
    await hold;
    await route.abort().catch(() => {});
  });
  try {
    await page.locator('.machine').first().click();
    await deviceRequest;
    await page.locator('button.back').click();
    await expect(chart).toBeVisible();
    await expect(page.locator('.hub button.share-btn')).toBeVisible();
    expect(h.snapshots).toHaveLength(2);
  } finally {
    resume();
  }
});

for (const width of [320, 768, 1440]) {
  test('statistics range pills and live layout stay usable at ' + width, async ({ page }) => {
    const h = await hub(page);
    h.live = true;
    h.working = true;
    h.showEvent = true;
    h.deviceCount = width === 320 ? 6 : 3;
    await page.setViewportSize({ width, height: 800 });
    await page.goto('/#l=zh');
    const ranges = page.locator('.stats .ranges .pills');
    await expect(ranges).toBeVisible();
    await expect(ranges.getByRole('radio')).toHaveCount(8);
    for (const [label, key] of [['近 7 天', '7d'], ['本月', 'month'], ['全部', 'all'], ['今天', 'today']] as const) {
      const response = page.waitForResponse((res) => {
        const url = new URL(res.url());
        return url.pathname === '/api/v1/snapshot' && url.searchParams.get('range') === key;
      });
      await ranges.getByRole('radio', { name: label, exact: true }).click();
      await response;
      await expect(ranges.getByRole('radio', { name: label, exact: true })).toHaveAttribute('aria-checked', 'true');
    }
    if (width >= 1000) {
      // Desktop matches PhoneStage: estimate above range pills, left range pills aligned with right grouping pills.
      await expect.poll(async () => page.evaluate(() => {
        const box = (sel: string) => document.querySelector(sel)!.getBoundingClientRect();
        const words = box('.stage .hero-words');
        const r = box('.stage .ranges .pills');
        const tabs = box('.stage .tabs .pills');
        const figures = box('.stage .figures');
        const card = box('.stage .stats-b .card');
        return words.bottom <= r.top
          && Math.abs((r.top + r.bottom) / 2 - (tabs.top + tabs.bottom) / 2) <= 1
          && Math.abs(figures.top - card.top) <= 1
          && Math.abs(figures.bottom - card.bottom) <= 1;
      })).toBe(true);
    }
    await page.locator('nav button').nth(1).click();
    await expect(page.locator('.live-kpi')).toHaveCount(4);
    const list = page.locator('.details .list'), events = page.locator('.events');
    await expect(list.locator('.row')).toHaveCount(h.deviceCount);
    await expect(events).toBeVisible();
    // Multi-device Live stacks full-width rows vertically: chart -> device list -> activity at all viewports.
    const chart = (await page.locator('.plot').boundingBox())!;
    const devices = (await list.boundingBox())!, activity = (await events.boundingBox())!;
    expect(Math.abs(chart.width - devices.width)).toBeLessThan(2);
    expect(Math.abs(chart.width - activity.width)).toBeLessThan(2);
    expect(devices.y).toBeGreaterThan(chart.y + chart.height);
    expect(activity.y).toBeGreaterThan(devices.y + devices.height);
    // Clicking a device row scopes live view to that machine, hides the device list, and shows device banner + active tools.
    await list.locator('.row').first().click();
    await expect(page).toHaveURL(/view=live.*device=Desktop|device=Desktop.*view=live/);
    await expect(list).toHaveCount(0);
    await expect(page.locator('.device-banner')).toBeVisible();
    await expect(page.locator('.tools-live')).toBeVisible();
    await expect(events).toBeVisible();
    const singleChart = (await page.locator('.plot').boundingBox())!;
    const singleActivity = (await events.boundingBox())!;
    expect(Math.abs(singleChart.width - singleActivity.width)).toBeLessThan(2);
    expect(singleActivity.y).toBeGreaterThan(singleChart.y + singleChart.height);
    await page.locator('.live-top-wrap .device-chips .chip').first().click();
    await expect(page).not.toHaveURL(/device=/);
    await expect(list.locator('.row')).toHaveCount(h.deviceCount);
    expect(await page.locator('.hub').evaluate((el) => el.scrollWidth <= innerWidth)).toBe(true);
  });
}

test('offline devices keep their last five minutes of samples without showing a current rate', async ({ page }) => {
  const h = await hub(page);
  h.deviceCount = 1;
  h.offlineSince = Math.floor(Date.now() / 1000);
  await page.goto('/#view=live&l=en');
  await expect(page.locator('.plot .legend')).toContainText('Desktop');
  await expect(page.locator('.plot canvas')).toBeVisible();
  await expect(page.locator('.plot strong .number')).toHaveAttribute('data-value', '—');
  h.offlineSince -= 310;
  await page.reload();
  await expect(page.locator('.details .row').first()).toContainText('Offline');
  await expect(page.locator('.plot canvas')).toHaveCount(0);
});

test('keeps readings on failure, retries and revalidates unchanged statistics', async ({ page }) => {
  const h = await hub(page);
  await page.clock.install();
  await page.goto('/#l=en');
  await expect.poll(() => h.snapshots.length).toBe(1);
  h.down = true;
  await page.clock.runFor(5100);
  await expect(page.getByRole('status').first()).toContainText('retrying');
  await expect(page.locator('.machine')).toHaveCount(3);
  h.down = false;
  await page.clock.runFor(5200);
  await expect(page.locator('.health.bad')).toHaveCount(0);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect.poll(() => h.snapshots.at(-1)).toBe('"1"');
});

for (const lang of ['zh', 'zh-Hant', 'en']) for (const width of [360, 1200]) {
  test('password, disabled live, dark default and theme toggle ' + lang + ' ' + width, async ({ page }) => {
    const h = await hub(page);
    h.interval = 0;
    h.password = true;
    await page.setViewportSize({ width, height: 780 });
    await page.goto('/#view=live&l=' + lang);
    const mark = page.locator('.login-brand img');
    await expect(mark).toBeVisible();
    await mark.evaluate(async (el) => { await (el as HTMLImageElement).decode(); });
    await page.locator('input[type=password]').fill('test-password');
    await page.locator('form button').click();
    await expect(page.locator('.machine')).toHaveCount(3);
    await expect(page.locator('nav button')).toHaveCount(1);
    const tabName = lang === 'en' ? 'Devices' : lang === 'zh-Hant' ? '設備' : '设备';
    await expect(page.getByRole('button', { name: tabName, exact: true })).toHaveAttribute('aria-pressed', 'true');
    // Defaults to midnight starry dark frosted sky matching PhoneStage, with appearance popover for dark/light/sketch + floating particles.
    await expect(page.locator('.stage')).not.toHaveClass(/\blight\b/);
    await expect(page.locator('.stage')).toHaveClass(/\bfrosted\b/);
    await expect(page.locator('.stage .sky canvas')).toHaveCount(1);
    await page.locator('.look-btn').click();
    const menu = page.locator('.look-menu');
    await expect(menu).toBeVisible();
    await menu.getByRole('radio').nth(1).click();
    await expect(page.locator('.stage')).toHaveClass(/\blight\b/);
    await expect(page.locator('.stage')).not.toHaveClass(/\bsketch\b/);
    await menu.getByRole('radio').nth(2).click();
    await expect(page.locator('.stage')).toHaveClass(/\bsketch\b/);
    await menu.getByRole('switch').click();
    await expect(page.locator('.stage .sky canvas')).toHaveCount(0);
    await menu.getByRole('switch').click();
    await expect(page.locator('.stage .sky canvas')).toHaveCount(1);
    await menu.getByRole('radio').nth(0).click();
    await expect(page.locator('.stage')).not.toHaveClass(/\blight\b/);
    await expect(page.locator('.stage')).not.toHaveClass(/\bsketch\b/);
    await page.locator('.look-btn').click();
    await expect(menu).toHaveCount(0);
    await expect(page.locator('.stats .card').first()).toBeVisible();
    expect(await page.locator('main').evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    await expect(page).not.toHaveURL(/view=live/);
  });
}

for (const count of [0, 1, 2, 6]) {
  test('fleet grid and unified PhoneStage stats, fleet size ' + count, async ({ page }) => {
    const state = await hub(page);
    state.deviceCount = count;
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.goto('/#l=en');
    await expect(page.locator('.fleet')).toBeVisible();
    await expect(page.locator('.machine')).toHaveCount(count);
    if (count === 0) {
      await expect(page.locator('.machines .empty')).toBeVisible();
      await expect(page.locator('.stats')).toHaveCount(0);
      return;
    }
    await expect(page.locator('.stats .stats-a')).toBeVisible();
    await expect(page.locator('.stats .stats-b')).toBeVisible();
    await expect(page.locator('.device-chips .chip')).toHaveCount(count + 1);
    await expect(page.locator('.stats .fleet')).toBeVisible();
    // Both columns stay balanced and end on one line regardless of fleet size.
    const balance = await page.evaluate(() => {
      const foot = (sel: string) => [...document.querySelectorAll(sel)].map((e) => e.getBoundingClientRect().bottom).reduce((a, b) => Math.max(a, b), 0);
      return { left: foot('.stage .stats-a > *'), right: foot('.stage .stats-b > *') };
    });
    expect(Math.abs(balance.left - balance.right)).toBeLessThanOrEqual(2);
    // One device per row, stacked vertically with zero horizontal split.
    const rows = await page.locator('.machine').evaluateAll((els) => els.map((el) => {
      const r = el.getBoundingClientRect();
      return { left: Math.round(r.left), top: r.top, bottom: r.bottom, width: r.width };
    }));
    expect(new Set(rows.map((r) => r.left)).size).toBe(1);
    for (let i = 1; i < rows.length; i++) {
      expect(rows[i].top).toBeGreaterThanOrEqual(rows[i - 1].bottom - 0.5);
    }
  });
}

test('entering device details from a scrolled fleet opens the page at its heading', async ({ page }) => {
  const state = await hub(page);
  state.deviceCount = 12;
  await page.setViewportSize({ width: 390, height: 700 });
  await page.goto('/');
  const last = page.locator('.machine').last();
  await last.scrollIntoViewIfNeeded();
  expect(await page.locator('.stage .scroll').evaluate((e) => e.scrollTop)).toBeGreaterThan(200);
  await last.click();
  await expect(page.locator('.detail')).toBeVisible();
  await expect.poll(() => page.locator('.stage .scroll').evaluate((e) => e.scrollTop)).toBe(0);
  await page.locator('.detail button').first().click();
  await expect(page.locator('.plot')).toBeVisible();
  await expect.poll(() => page.locator('.stage .scroll').evaluate((e) => e.scrollTop)).toBe(0);
});

for (const toolCount of [1, 3, 7, 12]) {
  test('two-column balance adapts cleanly for ' + toolCount + ' tools on desktop', async ({ page }) => {
    const base = demo.dashboards.today.providers[0];
    await hub(page, () => ({
      providers: Array.from({ length: toolCount }, (_, i) => ({
        ...base,
        id: 'tool-' + i,
        name: `Tool ${i + 1}`,
        available: true,
        summaryIncluded: true,
        cost: (toolCount - i) * 1.5,
        tokens: (toolCount - i) * 1_200_000,
        requests: (toolCount - i) * 18,
      })),
      cards: null,
      grouping: 'tool',
    }));
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.setViewportSize({ width: 1360, height: 860 });
    await page.goto('/#l=en');
    await expect(page.locator('.stats .card')).toHaveCount(toolCount);
    await expect(page.locator('.stage .placing')).toHaveCount(0);
    await expect(page.locator('.stats .fleet .machine')).toHaveCount(3);
    const seen = await page.evaluate(() => {
      const foot = (sel: string) => [...document.querySelectorAll(sel)].map((e) => e.getBoundingClientRect().bottom).reduce((a, b) => Math.max(a, b), 0);
      const box = (sel: string) => document.querySelector(sel)!.getBoundingClientRect();
      return {
        left: foot('.stage .stats-a > *'),
        right: foot('.stage .stats-b > *'),
        ranges: box('.stage .ranges .pills'),
        tabs: box('.stage .tabs .pills'),
        figures: box('.stage .figures'),
        card: box('.stage .stats-b .card'),
        overflow: document.querySelector('.hub')!.scrollWidth > innerWidth,
      };
    });
    expect(Math.abs(seen.left - seen.right)).toBeLessThanOrEqual(2);
    expect(Math.abs((seen.ranges.top + seen.ranges.bottom) / 2 - (seen.tabs.top + seen.tabs.bottom) / 2)).toBeLessThanOrEqual(1);
    expect(Math.abs(seen.figures.top - seen.card.top)).toBeLessThanOrEqual(1);
    expect(Math.abs(seen.figures.bottom - seen.card.bottom)).toBeLessThanOrEqual(1);
    expect(seen.overflow).toBe(false);
  });
}

for (const width of [360, 1280]) {
  test('two-column balance, card expansion and zero overflow at ' + width, async ({ page }) => {
    await hub(page);
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.setViewportSize({ width, height: 820 });
    await page.goto('/#l=en');
    await expect(page.locator('.stats .card').first()).toBeVisible();
    await expect(page.locator('.stage .placing')).toHaveCount(0);
    await expect(page.locator('.trend-chart .chart svg')).toBeVisible();
    await page.locator('.stats .card .head').first().click();
    await expect(page.locator('.stats .card.open .more')).toBeVisible();
    expect(await page.locator('.hub').evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  });
}

test('HUB-LIVE-DAY-1, HUB-LIVE-SCOPE-1, HUB-FLEET-COUNT-1 and STAGE-LOOK-CLIP-1 regressions', async ({ page }) => {
  const now = Date.now() / 1000;
  const fmt = (sec: number) => {
    const dt = new Date(sec * 1000);
    return `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`;
  };
  const todayDay = fmt(now);
  const yesterdayDay = fmt(now - 86400);
  const tomorrowDay = fmt(now + 86400);

  let mode: 'live-day' | 'fleet-count' = 'live-day';
  await page.route('**/api/v1/**', async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith('/status')) {
      const scoped = url.searchParams.get('device') ?? '';
      if (mode === 'live-day') {
        const devices = [
          {
            id: 'desk', name: 'Desk', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
            state: 'working', runningSessions: 1, activeTools: ['claude'], outputRate: 12, next: 2,
            live: !scoped || scoped === 'desk' ? 'on' : 'standby',
            today: { day: todayDay, tokens: 100, outputTokens: 20, requests: 10, costUsd: 1 },
          },
          {
            id: 'notebook', name: 'Notebook', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 4, next: 2,
            live: !scoped || scoped === 'notebook' ? 'on' : 'standby',
            today: { day: todayDay, tokens: 200, outputTokens: 30, requests: 20, costUsd: 2 },
          },
          {
            id: 'stale', name: 'OldNode', os: 'linux', arch: 'amd64', version: '6.0.39', online: false, lastSeen: now - 86400, lastUsage: now - 86400,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10,
            live: 'off',
            today: { day: yesterdayDay, tokens: 9000, outputTokens: 500, requests: 900, costUsd: 90 },
          },
          {
            id: 'tokyo', name: 'TokyoNode', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10,
            live: !scoped || scoped === 'tokyo' ? 'on' : 'standby',
            today: { day: tomorrowDay, start: now - 3600, dayEnd: now + 82800, tokens: 100, outputTokens: 20, requests: 10, costUsd: 1 },
          },
          {
            id: 'expired-tz', name: 'ExpiredTZ', os: 'linux', arch: 'amd64', version: '6.0.39', online: false, lastSeen: now - 3600, lastUsage: now - 3600,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10,
            live: 'off',
            // 23h DST spring-forward day that ended 700s ago (start + 23h < now < start + 24h) must be excluded.
            today: { day: todayDay, start: now - 83500, dayEnd: now - 700, tokens: 5000, outputTokens: 300, requests: 500, costUsd: 50 },
          },
          {
            id: 'dst-25h', name: 'FallBack25h', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10,
            live: !scoped || scoped === 'dst-25h' ? 'on' : 'standby',
            // 25h DST fall-back day at 24h30m (now > start + 24h, now < start + 25h) must still count as today!
            today: { day: yesterdayDay, start: now - 88200, dayEnd: now + 1800, tokens: 100, outputTokens: 20, requests: 10, costUsd: 1 },
          },
        ];
        return route.fulfill({
          json: {
            now, today: todayDay, heartbeat: 10, liveInterval: 2, usageVersion: 1, hubCanDelete: false, hubAuthProtected: false,
            devices,
            ...(url.searchParams.get('watch') === '1' ? { samples: { seq: 1, points: [] }, events: [] } : {}),
          },
        });
      }
      const devices = [
        { id: 'desk', name: 'Desk', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now, state: 'working', runningSessions: 1, activeTools: ['claude'], outputRate: 10, next: 10, live: 'standby', today: { day: todayDay, tokens: 100, outputTokens: 20, requests: 10, costUsd: 1 } },
        { id: 'box', name: 'Box', os: 'linux', arch: 'amd64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now, state: 'working', runningSessions: 1, activeTools: ['claude'], outputRate: 10, next: 10, live: 'standby', today: { day: todayDay, tokens: 100, outputTokens: 20, requests: 10, costUsd: 1 } },
        { id: 'idle-mac', name: 'IdleMac', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now, state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10, live: 'standby', today: { day: todayDay, tokens: 50, outputTokens: 10, requests: 5, costUsd: 0.5 } },
      ];
      return route.fulfill({ json: { now, today: todayDay, heartbeat: 10, liveInterval: 2, usageVersion: 1, hubCanDelete: false, hubAuthProtected: false, devices } });
    }
    if (url.pathname.endsWith('/snapshot')) {
      return route.fulfill({
        headers: { etag: '"1"' },
        json: { ...demo.snapshot, theme: 'dark', appearance: 'frosted', dashboard: { ...demo.dashboards.today, rangeKey: 'today', deviceScope: url.searchParams.get('device') ?? 'all' } },
      });
    }
    return route.fulfill({ status: 404 });
  });
  await page.route((u) => u.pathname === '/', async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, body: (await res.text()).replace('<head>', '<head><meta name="starmeter-hub" content="1">') });
  });

  // 1. HUB-LIVE-DAY-1: Combined live KPIs include same-day + cross-timezone + 25h DST fall-back ($5, 500 tokens, 50 requests),
  // while excluding yesterday's offline device ($90) and a 23h DST spring-forward expired window ($50).
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto('/#view=live&l=zh');
  await expect(page.locator('.live-kpi').nth(2)).toContainText('$5.00');
  await expect(page.locator('.live-kpi').nth(3)).toContainText('500');
  await expect(page.locator('.live-kpi').nth(3)).toContainText('50 请求');
  await expect(page.locator('.details .row').nth(2)).not.toContainText('今天');
  await expect(page.locator('.details .row').nth(3)).toContainText('今天');
  await expect(page.locator('.details .row').nth(4)).not.toContainText('今天');
  await expect(page.locator('.details .row').nth(5)).toContainText('今天');
  // Scoping to the cross-timezone online device hides device list and shows its $1 / 100 tokens.
  await page.locator('.details .row').nth(3).click();
  await expect(page.locator('.details .list')).toHaveCount(0);
  await expect(page.locator('.live-kpi').nth(2)).toContainText('$1.00');
  await expect(page.locator('.live-kpi').nth(3)).toContainText('100');
  // Switching via top device chips to yesterday's offline device or expired cross-tz window shows — instead of stale totals.
  await page.locator('.device-chips .chip', { hasText: 'OldNode' }).click();
  await expect(page.locator('.live-kpi').nth(2)).toContainText('—');
  await expect(page.locator('.live-kpi').nth(3)).toContainText('—');
  await page.locator('.device-chips .chip', { hasText: 'ExpiredTZ' }).click();
  await expect(page.locator('.live-kpi').nth(2)).toContainText('—');
  await expect(page.locator('.live-kpi').nth(3)).toContainText('—');

  // 2. HUB-LIVE-SCOPE-1: Directly opening #view=live&device=desk hides the device list, shows Desk banner + stats shortcut,
  // and switching to Notebook via chips accelerates Notebook to 4 Token/s without claiming it disabled live.
  await page.goto('/#view=live&device=desk&l=zh');
  await expect(page.locator('.details .list')).toHaveCount(0);
  await expect(page.locator('.device-banner')).toContainText('Desk');
  await expect(page.locator('.device-banner .banner-stats')).toContainText('查看统计');
  await page.locator('.device-chips .chip', { hasText: 'Notebook' }).click();
  await expect(page.locator('.device-banner')).toContainText('Notebook');
  await expect(page.locator('.device-banner')).not.toContainText('这台设备关闭了实时');
  await expect(page.locator('.live-kpi').first()).toContainText('4');

  // 3. HUB-FLEET-COUNT-1: Fleet heading working count always reflects all visible rows, even when a working or idle device is selected.
  mode = 'fleet-count';
  await page.goto('/#l=zh');
  await expect(page.locator('.fleet-head')).toContainText('2 台设备正在用 AI');
  await page.locator('.machine').first().click();
  await expect(page.locator('.fleet-head')).toContainText('2 台设备正在用 AI');
  await page.locator('.machine').nth(2).click();
  await expect(page.locator('.fleet-head')).toContainText('2 台设备正在用 AI');

  // 4. STAGE-LOOK-CLIP-1: Appearance popover stays strictly inside viewport on mobile (320-430px & rotated, zh & en).
  for (const [lang, width, height] of [['zh', 320, 740], ['zh', 390, 844], ['en', 414, 896], ['en', 430, 932], ['zh', 844, 390]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto('/#l=' + lang);
    await page.locator('.look-btn').click();
    const menu = page.locator('.look-menu');
    await expect(menu).toBeVisible();
    const box = (await menu.boundingBox())!;
    expect(box.x, `${lang} ${width}x${height} left`).toBeGreaterThanOrEqual(7);
    expect(box.x + box.width, `${lang} ${width}x${height} right`).toBeLessThanOrEqual(width - 7);
    await page.keyboard.press('Escape');
  }
});

test('HUB-LIVE-CHART-READINGS-1: raw peak, full-window average with zeros, and offline 4-minute-ago x-position', async ({ page }) => {
  const now = Math.floor(Date.now() / 1000);
  const d = new Date(now * 1000);
  const todayDay = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  let mode: 'spike' | 'offline' = 'spike';

  await page.route('**/api/v1/**', async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith('/status')) {
      if (mode === 'spike') {
        // 151 samples every 2s across 5 minutes; only the middle point is 100 Token/s, all other 150 points are 0.
        const points = Array.from({ length: 151 }, (_, i) => ({
          t: now - 300 + i * 2,
          device: 'desk',
          rate: i === 75 ? 100 : 0,
          tools: { claude: i === 75 ? 100 : 0 },
        }));
        return route.fulfill({
          json: {
            now, today: todayDay, heartbeat: 10, liveInterval: 2, usageVersion: 1, hubCanDelete: false, hubAuthProtected: false,
            devices: [{
              id: 'desk', name: 'Desk', os: 'macos', arch: 'arm64', version: '6.0.39', online: true, lastSeen: now, lastUsage: now,
              state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 2, live: 'on',
              today: { day: todayDay, start: now - 3600, dayEnd: now + 82800, tokens: 100, outputTokens: 20, requests: 1, costUsd: 1 },
            }],
            samples: { seq: 1, points },
            events: [],
          },
        });
      }
      // Offline device with a single sample 4 minutes ago (t = now - 240 -> 20% of the 5-minute timeline).
      return route.fulfill({
        json: {
          now, today: todayDay, heartbeat: 10, liveInterval: 2, usageVersion: 1, hubCanDelete: false, hubAuthProtected: false,
          devices: [{
            id: 'desk', name: 'Desk', os: 'macos', arch: 'arm64', version: '6.0.39', online: false, lastSeen: now - 240, lastUsage: now - 240,
            state: 'idle', runningSessions: 0, activeTools: [], outputRate: 0, next: 10, live: 'off',
            today: { day: todayDay, start: now - 3600, dayEnd: now + 82800, tokens: 100, outputTokens: 20, requests: 1, costUsd: 1 },
          }],
          samples: { seq: 1, points: [{ t: now - 240, device: 'desk', rate: 20, tools: { claude: 20 } }] },
          events: [],
        },
      });
    }
    return route.fulfill({ status: 404 });
  });
  await page.route((u) => u.pathname === '/', async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, body: (await res.text()).replace('<head>', '<head><meta name="starmeter-hub" content="1">') });
  });

  // 1. 151-point single 100 Token/s spike: raw peak = 100, full-window average = 0.67 (never 75 / 40).
  await page.setViewportSize({ width: 1120, height: 860 });
  await page.goto('/#view=live&l=zh');
  const chips = page.locator('.plot-meta .meta-chip');
  await expect(chips.nth(0)).toContainText('100');
  await expect(chips.nth(1)).toContainText('0.67');

  // 2. Offline device with single sample 4 minutes ago: plotted dot lands at ~1/5 of the 5-minute x-axis (not at right edge).
  mode = 'offline';
  await page.reload();
  const canvas = page.locator('.plot canvas');
  await expect(canvas).toBeVisible();
  await expect.poll(async () => {
    const raw = await canvas.getAttribute('data-end');
    if (!raw) return null;
    const [ex, , w] = raw.split(',').map(Number);
    return w > 0 ? ex / (w - 10) : null;
  }).toBeCloseTo(0.2, 1);
});
