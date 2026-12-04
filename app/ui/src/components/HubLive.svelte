<script lang="ts">
  import { language, t } from '../lib/i18n.svelte';
  import HubRateChart from './HubRateChart.svelte';
  import HubChartLegend from './HubChartLegend.svelte';
  import { panel } from '../lib/ui.svelte';
  import { summaryColour, toolColour } from '../lib/colors';
  import StageNumber from './StageNumber.svelte';
  import Icon from './Icon.svelte';
  import { money, tokens } from '../lib/format';
  import { toolName, type Device, type HubStatus, type Point, type Activity } from '../lib/hubStatus.svelte';

  let { status, device, points, events, part, onback, onselect, onstats }: {
    part: 'summary' | 'plot' | 'list';
    status: HubStatus;
    device: string;
    points: Point[];
    events: Activity[];
    onback?: () => void;
    onselect?: (id: string) => void;
    onstats?: () => void;
  } = $props();

  const devices = $derived(status.devices.filter((d) => !device || d.id === device));
  const selectedDevice = $derived<Device | null>(device ? (devices[0] ?? null) : null);
  const listDevices = $derived(status.devices);
  const scopedEvents = $derived(device ? events.filter((e) => e.device === device) : events);
  const current = $derived(devices.filter((d) => d.online && d.live === 'on' && status.now - d.lastSeen <= 3 * d.next));
  const rate = $derived(current.reduce((sum, d) => sum + d.outputRate, 0));
  const eligible = $derived(devices.filter((d) => d.online && (d.live === 'on' || d.live === 'starting')));
  const onlineCount = $derived(devices.filter((d) => d.online).length);
  const workingCount = $derived(devices.filter((d) => d.online && d.state === 'working').length);
  const sessionCount = $derived(devices.reduce((sum, d) => sum + (d.online ? d.runningSessions : 0), 0));
  const activeToolsAll = $derived([
    ...new Set(devices.filter((d) => d.online).flatMap((d) => d.activeTools)),
  ]);
  const expectedToday = $derived.by(() => {
    if (status.today) return status.today;
    const d = new Date(status.now * 1000);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  });
  /** Matches Hub stats date freshness (`HUB-LIVE-DAY-1`): honor device-local `[start, dayEnd)` window across timezones and DST (23h/24h/24.5h/25h), falling back to calendar day when `start` is absent. */
  function freshToday(d: Device) {
    const row = d.today;
    if (!row || !row.day) return null;
    if (status.now - d.lastSeen > 2 * 86400) return null;
    if (typeof row.start === 'number' && Number.isFinite(row.start) && row.start > 0) {
      const end =
        typeof row.dayEnd === 'number' && Number.isFinite(row.dayEnd) && row.dayEnd > row.start
          ? row.dayEnd
          : row.start + 86400;
      if (status.now < row.start - 600 || status.now >= end) return null;
      return row;
    }
    if (row.day !== expectedToday) return null;
    return row;
  }
  const todayStats = $derived.by(() => {
    const list = devices.map(freshToday).filter((row): row is NonNullable<typeof row> => !!row);
    const hasCost = list.some((r) => r.costUsd != null);
    const hasTokens = list.some((r) => r.tokens != null);
    const hasOutput = list.some((r) => r.outputTokens != null);
    const hasReq = list.some((r) => r.requests != null);
    return {
      cost: hasCost ? list.reduce((sum, r) => sum + (r.costUsd ?? 0), 0) : null,
      tokens: hasTokens ? list.reduce((sum, r) => sum + (r.tokens ?? 0), 0) : null,
      outputTokens: hasOutput ? list.reduce((sum, r) => sum + (r.outputTokens ?? 0), 0) : null,
      requests: hasReq ? list.reduce((sum, r) => sum + (r.requests ?? 0), 0) : null,
      activeCount: list.length,
    };
  });
  const byDevice = $derived(new Map(devices.map((d) => [d.id, d])));
  const recent = $derived(points.filter((p) => p.t >= status.now - 300 && byDevice.has(p.device)));

  const chart = $derived.by(() => {
    const samples = new Map<string, Point[]>();
    for (const point of recent) {
      const bucket = samples.get(point.device);
      if (bucket) bucket.push(point);
      else samples.set(point.device, [point]);
    }
    const start = status.now - 300;
    const axisEnd = status.now;
    const dataEnd = current.length ? axisEnd : recent.reduce((latest, p) => Math.max(latest, p.t), start);
    const first = recent.reduce((earliest, p) => Math.min(earliest, p.t), dataEnd);
    const times: number[] = [];
    if (recent.length) {
      // Include every exact raw sample timestamp plus uniform 1-second grid ticks so isolated spikes keep their exact
      // height (no peak attenuation) and offline points end at their real timestamp on the 5-minute `[now-300, now]` axis.
      const set = new Set<number>([first, dataEnd]);
      for (const p of recent) if (p.t >= start && p.t <= dataEnd) set.add(p.t);
      const gridStart = Math.floor(first) + 1;
      for (let ts = gridStart; ts < dataEnd; ts += 1) set.add(ts);
      times.push(...[...set].sort((a, b) => a - b));
    }
    const ids = device
      ? [...new Set([...(selectedDevice?.online ? selectedDevice.activeTools : []), ...recent.flatMap((p) => Object.keys(p.tools))])]
      : [...new Set([...eligible.map((d) => d.id), ...samples.keys()])];
    const runningSet = new Set(
      device
        ? (selectedDevice?.online ? selectedDevice.activeTools : [])
        : devices.filter((d) => d.online && d.state === 'working').map((d) => d.id),
    );
    const tools = ids.map((id) => ({
      id,
      name: device ? toolName(id) : (byDevice.get(id)?.name ?? id),
      colour: colour(id),
      running: runningSet.has(id),
      values: times.map(() => 0),
    }));
    const lines = new Map(tools.map((line) => [line.id, line]));
    const totals = times.map(() => 0);

    // Linearly interpolate between consecutive samples within each device's `stale` threshold; `monotoneCurve` in
    // `liveLines.ts` renders smooth splines passing strictly through every sample peak without shrinking spikes.
    for (const [id, list] of samples) {
      list.sort((a, b) => a.t - b.t);
      const stale = Math.max(12, 3 * (byDevice.get(id)?.next ?? status.heartbeat));
      let at = -1;
      for (const [i, ts] of times.entries()) {
        while (at + 1 < list.length && list[at + 1].t <= ts) at++;
        if (at < 0 || ts - list[at].t > stale) continue;
        const a = list[at];
        const b = list[at + 1];
        const lerp = b && b.t > a.t && b.t - a.t <= stale ? (ts - a.t) / (b.t - a.t) : 0;
        const rateAt = b && lerp > 0 ? a.rate + (b.rate - a.rate) * lerp : a.rate;
        totals[i] += rateAt;
        if (device) {
          const keys = b && lerp > 0 ? new Set([...Object.keys(a.tools), ...Object.keys(b.tools)]) : Object.keys(a.tools);
          for (const key of keys) {
            const line = lines.get(key);
            if (!line) continue;
            const va = a.tools[key] ?? 0;
            const vb = b && lerp > 0 ? (b.tools[key] ?? 0) : va;
            line.values[i] = va + (vb - va) * lerp;
          }
        } else {
          lines.get(id)!.values[i] = rateAt;
        }
      }
    }

    // Raw peak & full-window 5-minute time-weighted average (including zero periods, `HUB-LIVE-CHART-READINGS-1`).
    let rawPeak = current.length ? rate : 0;
    for (const v of totals) if (v > rawPeak) rawPeak = v;
    let integral = 0;
    for (let i = 1; i < times.length; i++) {
      const dt = times[i] - times[i - 1];
      if (dt > 0) integral += 0.5 * (totals[i - 1] + totals[i]) * dt;
    }
    const rawAvg = times.length >= 2 ? integral / 300 : times.length === 1 ? (totals[0] * 2) / 300 : 0;

    return { start, end: axisEnd, times, totals, tools, rawPeak, rawAvg };
  });

  const peakRate = $derived(chart.rawPeak);
  const avgRate = $derived(chart.rawAvg);

  function formatRate(v: number) {
    if (v >= 1000) return tokens(v);
    if (v >= 10) return Math.round(v).toString();
    if (v >= 1) return v.toFixed(1).replace(/\.0$/, '');
    if (v >= 0.005) return v.toFixed(2).replace(/0$/, '');
    return '0';
  }

  /** Single-device per-tool live breakdown (active tools + tools with output in the last 5 minutes). */
  const toolBreakdown = $derived.by(() => {
    if (!selectedDevice) return [];
    const map = new Map<string, { id: string; currentRate: number; peakRate: number; active: boolean }>();
    for (const id of selectedDevice.online ? selectedDevice.activeTools : []) {
      map.set(id, { id, currentRate: 0, peakRate: 0, active: true });
    }
    const stale = 3 * (selectedDevice.next || status.heartbeat);
    const ordered = [...recent].sort((a, b) => a.t - b.t);
    for (const point of ordered) {
      for (const [id, val] of Object.entries(point.tools)) {
        const entry = map.get(id) ?? { id, currentRate: 0, peakRate: 0, active: false };
        if (val > entry.peakRate) entry.peakRate = val;
        map.set(id, entry);
      }
    }
    const latest = ordered.at(-1);
    if (latest && selectedDevice.online && status.now - latest.t <= stale) {
      for (const [id, val] of Object.entries(latest.tools)) {
        const entry = map.get(id) ?? { id, currentRate: 0, peakRate: 0, active: false };
        entry.currentRate = val;
        if (val > 0.5) entry.active = true;
        map.set(id, entry);
      }
    }
    const rows = [...map.values()].map((entry) => ({
      ...entry,
      name: toolName(entry.id),
      colour: toolColour(entry.id, panel.dark),
    }));
    rows.sort((a, b) => (b.currentRate - a.currentRate) || (b.peakRate - a.peakRate) || a.name.localeCompare(b.name));
    const maxVal = Math.max(...rows.map((r) => Math.max(r.currentRate, r.peakRate)), 0);
    return rows.map((r) => ({
      ...r,
      bar: maxVal > 0 ? Math.max(6, Math.round(((r.currentRate || r.peakRate) / maxVal) * 100)) : 0,
    }));
  });

  function colour(id: string) {
    if (device) return toolColour(id, panel.dark);
    let hash = 0;
    for (const ch of id) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
    const hue = (Math.imul(hash, 137) >>> 0) % 360;
    return panel.dark ? `hsl(${hue}, 69%, 74%)` : `hsl(${hue}, 56%, 40%)`;
  }

  function osLabel(os: string) {
    if (os === 'macos') return 'macOS';
    if (os === 'linux') return 'Linux';
    if (os === 'windows') return 'Windows';
    return os;
  }

  function relativeTime(ts: number) {
    if (!ts || ts <= 0) return '';
    const age = Math.max(0, status.now - ts);
    if (age < 60) return t('刚刚');
    if (age < 3600) return t('{n} 分钟前', { n: Math.floor(age / 60) });
    if (age < 86400) return t('{n} 小时前', { n: Math.floor(age / 3600) });
    return t('{n} 天前', { n: Math.floor(age / 86400) });
  }

  function liveStatusText(d: Device) {
    if (!d.online) {
      const seen = relativeTime(d.lastSeen);
      return seen ? `${t('离线')} · ${t('上次在线 {time}', { time: seen })}` : t('离线');
    }
    if (d.live === 'unsupported') return t(d.liveReason === 'swiftbar' ? 'SwiftBar 版不支持实时' : '版本较旧，不支持实时');
    if (d.live === 'off') return t(status.liveInterval === 0 || d.liveReason === 'hub_disabled' ? 'Hub 关闭了实时' : '这台设备关闭了实时');
    if (d.live === 'standby') return t('未选中');
    if (d.live === 'starting') return t('正在连线…');
    return t('{n} 个会话', { n: d.runningSessions });
  }

  function devicePlatform(d: Device) {
    return [osLabel(d.os), d.arch, d.version && `v${d.version}`].filter(Boolean).join(' · ');
  }
</script>

{#if part === 'summary'}
  {#if selectedDevice}
    <div class="device-banner">
      <div class="banner-main">
        <div class="banner-title">
          <i class:on={selectedDevice.online}></i>
          <strong>{selectedDevice.name}</strong>
          {#if devicePlatform(selectedDevice)}
            <span class="banner-meta">{devicePlatform(selectedDevice)}</span>
          {/if}
        </div>
        <div class="banner-sub">
          <span>{liveStatusText(selectedDevice)}</span>
          <span class="sep" aria-hidden="true">·</span>
          <span>
            {selectedDevice.lastUsage > 0
              ? t('上次同步 {time}', { time: relativeTime(selectedDevice.lastUsage) })
              : t('尚未同步')}
          </span>
        </div>
      </div>
      {#if onstats}
        <button type="button" class="banner-stats" onclick={onstats}>
          {t('查看统计')}<Icon name="chevron.right" size={11} />
        </button>
      {/if}
    </div>
  {/if}

  <div class="live-kpis">
    <div class="live-kpi">
      <span class="kpi-label">
        <i class:on={workingCount > 0 || rate > 0.5}></i>{t('当前输出')}
      </span>
      <div class="kpi-value num">
        <StageNumber value={current.length ? tokens(rate) : '—'} />
        <small>Token/s</small>
      </div>
      <span class="kpi-sub">
        {#if current.length}
          {peakRate > 0.5
            ? `${t('峰值 {n} Token/s', { n: formatRate(peakRate) })} · ${t('每 {n} 秒', { n: status.liveInterval })}`
            : t('实时 · 每 {n} 秒', { n: status.liveInterval })}
        {:else if eligible.length}
          {t('正在连线 {n} 台设备…', { n: eligible.length })}
        {:else}
          {t('暂无可实时查看的设备')}
        {/if}
      </span>
    </div>

    {#if selectedDevice}
      <div class="live-kpi">
        <span class="kpi-label">{t('运行状态')}</span>
        <div class="kpi-value status-value" class:working={selectedDevice.online && (selectedDevice.state === 'working' || rate > 0.5)}>
          <span>
            {!selectedDevice.online
              ? t('离线')
              : selectedDevice.state === 'working' || rate > 0.5
                ? t('工作中')
                : t('空闲')}
          </span>
          {#if selectedDevice.online && selectedDevice.runningSessions > 0}
            <small>{t('{n} 个会话', { n: selectedDevice.runningSessions })}</small>
          {/if}
        </div>
        <span class="kpi-sub">
          {#if !selectedDevice.online}
            {selectedDevice.lastSeen > 0 ? t('上次在线 {time}', { time: relativeTime(selectedDevice.lastSeen) }) : t('离线')}
          {:else if selectedDevice.activeTools.length}
            {selectedDevice.activeTools.map(toolName).join(' · ')}
          {:else}
            {t('待命中')}
          {/if}
        </span>
      </div>
    {:else}
      <div class="live-kpi">
        <span class="kpi-label">{t('活跃设备')}</span>
        <div class="kpi-value num">
          <span>{workingCount}</span>
          <small>/ {onlineCount} {t('在线')}</small>
        </div>
        <span class="kpi-sub">
          {#if sessionCount > 0}
            {t('{n} 个会话', { n: sessionCount })}{#if activeToolsAll.length} · {activeToolsAll.map(toolName).join(' · ')}{/if}
          {:else if activeToolsAll.length}
            {activeToolsAll.map(toolName).join(' · ')}
          {:else}
            {t('空闲')}
          {/if}
        </span>
      </div>
    {/if}

    <div class="live-kpi">
      <span class="kpi-label">{t('今日估算')}</span>
      <div class="kpi-value num"><StageNumber value={money(todayStats.cost)} /></div>
      <span class="kpi-sub">
        {#if selectedDevice}
          {todayStats.outputTokens !== null && todayStats.outputTokens > 0
            ? t('输出 {n}', { n: `${tokens(todayStats.outputTokens)} Token` })
            : selectedDevice.name}
        {:else if todayStats.activeCount > 0 && todayStats.activeCount < devices.length}
          {t('{n} / {total} 台今日有记录', { n: todayStats.activeCount, total: devices.length })}
        {:else}
          {t('全部 {n} 台', { n: devices.length })}
        {/if}
      </span>
    </div>

    <div class="live-kpi">
      <span class="kpi-label">{t('今日 Token')}</span>
      <div class="kpi-value num">
        <StageNumber value={todayStats.tokens === null ? '—' : tokens(todayStats.tokens)} />
      </div>
      <span class="kpi-sub">
        {#if todayStats.requests === null}
          —
        {:else}
          {t('{n} 请求', { n: todayStats.requests.toLocaleString(language.current) })}{#if !selectedDevice && todayStats.outputTokens !== null && todayStats.outputTokens > 0} · {t('输出 {n}', { n: tokens(todayStats.outputTokens) })}{/if}
        {/if}
      </span>
    </div>
  </div>
{:else if part === 'plot'}
  <section class="plot">
    <header class="plot-heading">
      <div class="heading-left">
        {#if onback}
          <button type="button" class="inline-back" onclick={onback}>
            <Icon name="chevron.left" size={12} />{t('全部设备')}
          </button>
        {/if}
        <h2>{t('近 5 分钟输出速度')}</h2>
      </div>
      <p class:connected={current.length > 0}>
        <i></i>{current.length
          ? t('实时 · 每 {n} 秒', { n: status.liveInterval })
          : eligible.length
            ? t('正在连线 {n} 台设备…', { n: eligible.length })
            : t('暂无可实时查看的设备')}
      </p>
    </header>
    {#if eligible.length || recent.length}
      <div class="plot-body">
        <div class="metric-head">
          <div class="metric-left">
            {#if device}<div class="metric-label">{devices[0]?.name ?? device}</div>{/if}
            <div class="metric">
              <strong><StageNumber value={current.length ? tokens(rate) : '—'} /></strong>
              <span>Token/s</span>
            </div>
          </div>
          {#if recent.length && (peakRate > 0.05 || avgRate > 0.005)}
            <div class="plot-meta num">
              <div class="meta-chip">
                <span>{t('5 分钟峰值')}</span>
                <b>{formatRate(peakRate)} <small>Token/s</small></b>
              </div>
              <div class="meta-chip">
                <span>{t('5 分钟均值')}</span>
                <b>{formatRate(avgRate)} <small>Token/s</small></b>
              </div>
            </div>
          {/if}
        </div>
        {#if recent.length}
          <HubChartLegend items={chart.tools} total={summaryColour(panel.dark)} />
          {#key device}
            <HubRateChart {chart} online={current.length > 0} active={current.some((d) => d.state === 'working' || d.outputRate > 0.5)} />
          {/key}
        {:else}
          <div class="waiting-note">{t('静候下一笔请求…')}</div>
        {/if}
      </div>
    {:else}
      <div class="plot-body plot-empty">
        <div class="waiting-note">{t('暂无可实时查看的设备')}</div>
      </div>
    {/if}
  </section>
{:else}
  <div class="details">
    {#if !device && listDevices.length}
      <section class="list">
        <header class="section-head">
          <h2>{t('设备列表')}</h2>
          <span class="section-meta num">
            {workingCount > 0
              ? t('{w} 工作中 · {on}/{total} 在线', { w: workingCount, on: onlineCount, total: listDevices.length })
              : t('{on}/{total} 在线', { on: onlineCount, total: listDevices.length })}
          </span>
        </header>
        <div class="rows">
          {#each listDevices as d (d.id)}
            {@const dayUsage = freshToday(d)}
            {@const liveReady = d.online && d.live === 'on' && status.now - d.lastSeen <= 3 * d.next}
            {@const sharePct = liveReady && rate > 0.5 ? Math.min(100, Math.round((d.outputRate / rate) * 100)) : 0}
            <button
              type="button"
              class="row"
              class:selected={d.id === device}
              aria-pressed={d.id === device}
              onclick={() => onselect?.(d.id === device ? '' : d.id)}
            >
              <div class="identity">
                <div class="identity-top">
                  <b><i class:on={d.online}></i>{d.name}</b>
                  {#if d.os || d.arch}
                    <span class="plat">{[osLabel(d.os), d.arch].filter(Boolean).join(' ')}</span>
                  {/if}
                </div>
                <small>
                  {liveStatusText(d)}
                  {#if d.online && (d.live === 'on' || d.live === 'standby') && d.activeTools.length}
                    · {d.activeTools.map(toolName).join(' · ')}
                  {/if}
                </small>
              </div>
              <div class="readings">
                {#if liveReady}
                  <div class="rate-col">
                    <b>{tokens(d.outputRate)} <small>Token/s</small></b>
                    {#if sharePct > 0}
                      <div class="mini-bar" aria-hidden="true"><i style:width="{Math.max(8, sharePct)}%"></i></div>
                    {/if}
                  </div>
                {/if}
                {#if dayUsage}
                  <small class="today-line">
                    {t('今天')} {tokens(dayUsage.tokens)} Token{#if dayUsage.costUsd != null} · {money(dayUsage.costUsd)}{/if}{#if dayUsage.requests > 0} · {t('{n} 请求', { n: dayUsage.requests.toLocaleString(language.current) })}{/if}
                  </small>
                {/if}
              </div>
            </button>
          {/each}
        </div>
      </section>
    {/if}

    {#if selectedDevice && toolBreakdown.length}
      <section class="tools-live">
        <header class="section-head">
          <h2>{t('活跃工具')}</h2>
          <span class="section-meta">{selectedDevice.name}</span>
        </header>
        <div class="rows">
          {#each toolBreakdown as item (item.id)}
            <div class="tool-row">
              <div class="identity">
                <b><i class="tool-dot" style:background={item.colour}></i>{item.name}</b>
                <small>{item.active ? t('输出中') : t('近 5 分钟有输出')}</small>
              </div>
              <div class="tool-readings">
                <div class="tool-nums num">
                  <b>{item.currentRate > 0.05 ? tokens(item.currentRate) : '0'} <small>Token/s</small></b>
                  {#if item.peakRate > 0.05}
                    <small>{t('峰值 {n} Token/s', { n: tokens(item.peakRate) })}</small>
                  {/if}
                </div>
                {#if item.bar > 0}
                  <div class="tool-bar" aria-hidden="true"><i style:width="{item.bar}%" style:background={item.colour}></i></div>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      </section>
    {/if}

    <section class="events">
      <header class="section-head">
        <h2>{t('动态')}</h2>
        {#if selectedDevice}
          <span class="section-meta">{selectedDevice.name}</span>
        {/if}
      </header>
      <div class="rows">
        {#each scopedEvents.slice().reverse() as e (e.seq)}
          <div class="event">
            <span class="event-text">
              <i class="ev-dot {e.kind}" aria-hidden="true"></i>
              <span>
                {e.name} · {t(({ online: '上线', offline: '离线', working: '开始工作', idle: '空闲' })[e.kind])}
                {#if e.tools.length} · {e.tools.map(toolName).join(' · ')}{/if}
              </span>
            </span>
            <time datetime={new Date(e.t * 1000).toISOString()}>{new Date(e.t * 1000).toLocaleTimeString(language.current)}</time>
          </div>
        {:else}
          <p class="quiet-empty">{t('一有动静就会出现在这里')}</p>
        {/each}
      </div>
    </section>
  </div>
{/if}

<style>
  .device-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px 16px;
    padding: 12px 16px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .banner-main { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .banner-title { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-width: 0; }
  .banner-title i { width: 8px; height: 8px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .banner-title i.on { background: var(--good); box-shadow: 0 0 8px color-mix(in srgb, var(--good) 58%, transparent); }
  .banner-title strong { font-size: 15px; font-weight: 600; color: var(--ink); overflow-wrap: anywhere; }
  .banner-meta {
    font-size: 11.5px;
    color: var(--ink-2);
    padding: 2px 8px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--ink) 7%, transparent);
  }
  .banner-sub { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-size: 12px; color: var(--ink-2); }
  .banner-sub .sep { opacity: 0.45; }
  .banner-stats {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 6px 12px;
    border-radius: 999px;
    background: var(--pill);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    color: var(--ink);
    font: inherit;
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 0.2s, transform 0.15s;
  }
  .banner-stats:hover { background: var(--glass-strong); }
  .banner-stats:active { transform: scale(0.97); }

  .live-kpis {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 12px;
    min-width: 0;
  }
  .live-kpi {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    padding: 14px 16px 13px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .kpi-label {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--ink-2);
    white-space: nowrap;
  }
  .kpi-label i { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .kpi-label i.on { background: var(--good); box-shadow: 0 0 8px color-mix(in srgb, var(--good) 58%, transparent); }
  .kpi-value {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 5px;
    font: 600 26px/1.15 var(--rounded);
    letter-spacing: -0.02em;
    color: var(--ink);
  }
  .kpi-value.status-value.working { color: var(--good); }
  .kpi-value small { font-family: var(--text-face); font-size: 13px; font-weight: 500; line-height: 1.2; color: var(--ink-2); letter-spacing: 0; }
  .kpi-sub { font-size: 11.5px; color: var(--ink-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  @media (max-width: 780px) {
    .live-kpis { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
    .kpi-value { font-size: 22px; }
  }

  .plot, .details, .identity, .readings, .tool-readings { min-width: 0; }
  .plot { display: flex; flex-direction: column; width: 100%; }
  .plot-heading, .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 6px 12px;
    min-height: 28px;
    margin: 0 2px 10px;
  }
  .heading-left { display: flex; align-items: center; gap: 8px; min-width: 0; flex-wrap: wrap; }
  .inline-back {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 3px 10px 3px 6px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    color: var(--ink);
    font: inherit;
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 0.2s;
  }
  .inline-back:hover { background: var(--glass-strong); }
  .plot h2, .details h2 {
    margin: 0;
    font-size: 15px;
    line-height: 1.4;
    font-weight: 600;
    color: var(--ink);
  }
  .section-meta { font-size: 12px; color: var(--ink-2); }
  .plot-heading p { display: flex; align-items: center; gap: 6px; margin: 0; color: var(--ink-2); font-size: 12px; }
  .plot-heading p i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); }
  .plot-heading p.connected i { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }
  .plot-body, .rows {
    background: var(--glass);
    border-radius: 22px;
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .plot-body {
    display: flex;
    flex-direction: column;
    min-height: 220px;
    padding: clamp(16px, 2.2vw, 22px);
    border-radius: 26px;
  }
  .plot-empty { justify-content: center; align-items: center; }
  .waiting-note { margin: auto 0; padding: 24px 0; text-align: center; font-size: 13px; color: var(--ink-2); }
  .metric-head {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px 20px;
  }
  .metric-left { min-width: 0; }
  .metric { display: flex; align-items: baseline; gap: 8px; }
  .metric strong {
    font: 600 clamp(38px, 4.6vw, 54px)/1.1 var(--rounded);
    letter-spacing: -0.025em;
    filter: drop-shadow(0 0 14px var(--halo));
  }
  .metric span, .metric-label, .row small, .tool-row small, time { color: var(--ink-2); font-size: 12px; }
  .metric-label { margin-bottom: 4px; overflow-wrap: anywhere; }
  .plot-meta { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; }
  .meta-chip {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 7px 12px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--ink) 5%, transparent);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .meta-chip span { font-size: 11px; color: var(--ink-3); }
  .meta-chip b { font-size: 14px; font-weight: 600; color: var(--ink); }
  .meta-chip small { font-size: 11px; font-weight: 500; color: var(--ink-2); }

  .details { display: flex; flex-direction: column; gap: 20px; width: 100%; }
  .details > section { display: flex; flex-direction: column; width: 100%; min-width: 0; }
  .rows { padding: 4px clamp(14px, 2vw, 20px); }
  .row, .tool-row, .event {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px 16px;
    width: 100%;
    box-sizing: border-box;
    font: inherit;
    font-size: 13px;
    color: var(--ink);
    text-align: left;
    padding: 12px 0;
    overflow-wrap: anywhere;
  }
  button.row {
    cursor: pointer;
    margin: 0 -10px;
    width: calc(100% + 20px);
    padding: 12px 10px;
    border-radius: 12px;
    transition: background-color 0.18s;
  }
  button.row:hover { background: var(--glass-strong); }
  button.row.selected { background: color-mix(in srgb, var(--star) 14%, transparent); }
  .identity-top { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 8px; min-width: 0; }
  .identity b { display: inline-flex; align-items: center; gap: 7px; }
  .identity b i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .identity b i.on { background: var(--good); box-shadow: 0 0 6px color-mix(in srgb, var(--good) 58%, transparent); }
  .identity b i.tool-dot { width: 7px; height: 7px; }
  .plat {
    font-size: 11px;
    color: var(--ink-3);
    padding: 1px 6px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--ink) 6%, transparent);
  }
  .identity, .readings { display: grid; gap: 3px; }
  .readings { text-align: end; justify-items: end; }
  .rate-col { display: flex; flex-direction: column; align-items: flex-end; gap: 4px; }
  .mini-bar {
    width: 72px;
    height: 3px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--ink) 12%, transparent);
    overflow: hidden;
  }
  .mini-bar i { display: block; height: 100%; border-radius: 99px; background: var(--star); }
  .today-line { white-space: nowrap; }
  .readings b, time { font-variant-numeric: tabular-nums; }

  .tool-readings { display: flex; flex-direction: column; align-items: flex-end; gap: 5px; }
  .tool-nums { display: flex; align-items: baseline; flex-wrap: wrap; justify-content: flex-end; gap: 6px 10px; }
  .tool-bar {
    width: min(160px, 34vw);
    height: 4px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--ink) 12%, transparent);
    overflow: hidden;
  }
  .tool-bar i { display: block; height: 100%; border-radius: 99px; }

  .event-text { display: inline-flex; align-items: center; gap: 8px; min-width: 0; }
  .ev-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .ev-dot.online { background: var(--good); }
  .ev-dot.working { background: var(--star); }
  .ev-dot.offline { background: var(--warn); }

  .row + .row, .tool-row + .tool-row, .event + .event { border-top: 1px solid var(--line-faint); }
  .event time { white-space: nowrap; }
  .quiet-empty { margin: 0; padding: 18px 0; font-size: 12.5px; color: var(--ink-3); }

  @media (max-width: 560px) {
    .today-line { white-space: normal; }
  }
</style>
