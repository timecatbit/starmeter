<script lang="ts">
  import { language, t } from '../lib/i18n.svelte';
  import HubRateChart from './HubRateChart.svelte';
  import HubChartLegend from './HubChartLegend.svelte';
  import { panel } from '../lib/ui.svelte';
  import { summaryColour, toolColour } from '../lib/colors';
  import StageNumber from './StageNumber.svelte';
  import Icon from './Icon.svelte';
  import { money, tokens } from '../lib/format';
  import { toolName, type HubStatus, type Point, type Activity } from '../lib/hubStatus.svelte';

  let { status, device, points, events, part, onback, onselect }: {
    part: 'summary' | 'plot' | 'list';
    status: HubStatus;
    device: string;
    points: Point[];
    events: Activity[];
    onback?: () => void;
    onselect?: (id: string) => void;
  } = $props();

  const devices = $derived(status.devices.filter((d) => !device || d.id === device));
  const listDevices = $derived(status.devices);
  const scopedEvents = $derived(device ? events.filter((e) => e.device === device) : events);
  const current = $derived(devices.filter((d) => d.online && d.live === 'on' && status.now - d.lastSeen <= 3 * d.next));
  const rate = $derived(current.reduce((sum, d) => sum + d.outputRate, 0));
  const eligible = $derived(devices.filter((d) => d.online && (d.live === 'on' || d.live === 'starting')));
  const onlineCount = $derived(devices.filter((d) => d.online).length);
  const workingCount = $derived(devices.filter((d) => d.online && d.state === 'working').length);
  const sessionCount = $derived(devices.reduce((sum, d) => sum + (d.online ? d.runningSessions : 0), 0));
  const expectedToday = $derived.by(() => {
    if (status.today) return status.today;
    const d = new Date(status.now * 1000);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  });
  /** Matches Hub stats date freshness (`HUB-LIVE-DAY-1`): honor device-local `[start, start+24h)` window across timezones, falling back to calendar day when `start` is absent. */
  function freshToday(d: (typeof devices)[number]) {
    const row = d.today;
    if (!row || !row.day) return null;
    if (status.now - d.lastSeen > 2 * 86400) return null;
    if (typeof row.start === 'number' && Number.isFinite(row.start) && row.start > 0) {
      if (status.now < row.start - 600 || status.now >= row.start + 86400) return null;
      return row;
    }
    if (row.day !== expectedToday) return null;
    return row;
  }
  const todayStats = $derived.by(() => {
    const list = devices.map(freshToday).filter((row): row is NonNullable<typeof row> => !!row);
    const hasCost = list.some((r) => r.costUsd != null);
    const hasTokens = list.some((r) => r.tokens != null);
    const hasReq = list.some((r) => r.requests != null);
    return {
      cost: hasCost ? list.reduce((sum, r) => sum + (r.costUsd ?? 0), 0) : null,
      tokens: hasTokens ? list.reduce((sum, r) => sum + (r.tokens ?? 0), 0) : null,
      requests: hasReq ? list.reduce((sum, r) => sum + (r.requests ?? 0), 0) : null,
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
    const end = current.length ? status.now : recent.reduce((latest, p) => Math.max(latest, p.t), start);
    const first = recent.reduce((earliest, p) => Math.min(earliest, p.t), end);
    const times: number[] = [];
    if (recent.length) {
      times.push(first);
      for (let ts = start + 2; ts < end; ts += 2) if (ts > first) times.push(ts);
      if (end > first) times.push(end);
    }
    const ids = device
      ? [...new Set(recent.flatMap((p) => Object.keys(p.tools)))]
      : [...new Set([...eligible.map((d) => d.id), ...samples.keys()])];
    const tools = ids.map((id) => ({
      id,
      name: device ? toolName(id) : (byDevice.get(id)?.name ?? id),
      colour: colour(id),
      values: times.map(() => 0),
    }));
    const lines = new Map(tools.map((line) => [line.id, line]));
    const totals = times.map(() => 0);
    for (const [id, list] of samples) {
      list.sort((a, b) => a.t - b.t);
      const stale = 3 * (byDevice.get(id)?.next ?? status.heartbeat);
      let at = -1;
      for (const [i, ts] of times.entries()) {
        while (at + 1 < list.length && list[at + 1].t <= ts) at++;
        if (at < 0 || ts - list[at].t > stale) continue;
        const point = list[at];
        totals[i] += point.rate;
        if (device) {
          for (const [key, value] of Object.entries(point.tools)) lines.get(key)!.values[i] = value;
        } else {
          lines.get(id)!.values[i] = point.rate;
        }
      }
    }
    return { start, times, totals, tools };
  });

  function colour(id: string) {
    if (device) return toolColour(id, panel.dark);
    let hash = 0;
    for (const ch of id) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
    const hue = (Math.imul(hash, 137) >>> 0) % 360;
    return panel.dark ? `hsl(${hue}, 69%, 74%)` : `hsl(${hue}, 56%, 40%)`;
  }
</script>

{#if part === 'summary'}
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
        {current.length
          ? t('实时 · 每 {n} 秒', { n: status.liveInterval })
          : eligible.length
            ? t('正在连线 {n} 台设备…', { n: eligible.length })
            : t('暂无可实时查看的设备')}
      </span>
    </div>

    <div class="live-kpi">
      <span class="kpi-label">{t('活跃设备')}</span>
      <div class="kpi-value num">
        <span>{workingCount}</span>
        <small>/ {onlineCount} {t('在线')}</small>
      </div>
      <span class="kpi-sub">{sessionCount > 0 ? t('{n} 个会话', { n: sessionCount }) : t('空闲')}</span>
    </div>

    <div class="live-kpi">
      <span class="kpi-label">{t('今日估算')}</span>
      <div class="kpi-value num"><StageNumber value={money(todayStats.cost)} /></div>
      <span class="kpi-sub">{device ? (devices[0]?.name ?? device) : t('全部 {n} 台', { n: devices.length })}</span>
    </div>

    <div class="live-kpi">
      <span class="kpi-label">{t('今日 Token')}</span>
      <div class="kpi-value num">
        <StageNumber value={todayStats.tokens === null ? '—' : tokens(todayStats.tokens)} />
      </div>
      <span class="kpi-sub">
        {todayStats.requests === null ? '—' : t('{n} 请求', { n: todayStats.requests.toLocaleString(language.current) })}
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
        {#if device}<div class="metric-label">{devices[0]?.name ?? device}</div>{/if}
        <div class="metric">
          <strong><StageNumber value={current.length ? tokens(rate) : '—'} /></strong>
          <span>Token/s</span>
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
    {#if listDevices.length}
      <section class="list">
        <h2>{t('设备列表')}</h2>
        <div class="rows">
          {#each listDevices as d (d.id)}
            {@const dayUsage = freshToday(d)}
            <button
              type="button"
              class="row"
              class:selected={d.id === device}
              aria-pressed={d.id === device}
              onclick={() => onselect?.(d.id === device ? '' : d.id)}
            >
              <div class="identity">
                <b><i class:on={d.online}></i>{d.name}</b>
                <small>
                  {!d.online
                    ? t('离线')
                    : d.live === 'unsupported'
                      ? t(d.liveReason === 'swiftbar' ? 'SwiftBar 版不支持实时' : '版本较旧，不支持实时')
                      : d.live === 'off'
                        ? t(status.liveInterval === 0 || d.liveReason === 'hub_disabled' ? 'Hub 关闭了实时' : '这台设备关闭了实时')
                        : d.live === 'standby'
                          ? t('未选中')
                          : d.live === 'starting'
                            ? t('正在连线…')
                            : t('{n} 个会话', { n: d.runningSessions })}
                  {#if d.online && (d.live === 'on' || d.live === 'standby') && d.activeTools.length}
                    · {d.activeTools.map(toolName).join(' · ')}
                  {/if}
                </small>
              </div>
              {#if dayUsage || (d.online && d.live === 'on')}
                <div class="readings">
                  {#if d.online && d.live === 'on' && status.now - d.lastSeen <= 3 * d.next}
                    <b>{tokens(d.outputRate)} <small>Token/s</small></b>
                  {/if}
                  {#if dayUsage}<small>{t('今天')} {tokens(dayUsage.tokens)} Token</small>{/if}
                </div>
              {/if}
            </button>
          {/each}
        </div>
      </section>
    {/if}
    <section class="events">
      <h2>{t('动态')}</h2>
      <div class="rows">
        {#each scopedEvents.slice().reverse() as e (e.seq)}
          <div class="event">
            <span>
              {e.name} · {t(({ online: '上线', offline: '离线', working: '开始工作', idle: '空闲' })[e.kind])}
              {#if e.tools.length} · {e.tools.map(toolName).join(' · ')}{/if}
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
    gap: 5px;
    font: 600 26px/1.15 var(--rounded);
    letter-spacing: -0.02em;
    color: var(--ink);
  }
  .kpi-value small { font: 500 12.5px var(--text-face); color: var(--ink-2); letter-spacing: 0; }
  .kpi-sub { font-size: 11.5px; color: var(--ink-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  @media (max-width: 780px) {
    .live-kpis { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
    .kpi-value { font-size: 22px; }
  }

  .plot, .details, .identity, .readings { min-width: 0; }
  .plot { display: flex; flex-direction: column; flex: 1; }
  .plot-heading {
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
  .details > section:first-child h2 {
    display: flex;
    align-items: center;
    min-height: 28px;
    margin: 0 2px 10px;
  }
  .details > section:not(:first-child) h2 { margin: 0 2px 10px; }
  .plot-heading p { display: flex; align-items: center; gap: 6px; margin: 0; color: var(--ink-2); font-size: 12px; }
  .plot-heading p i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); }
  .plot-heading p.connected i { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }
  .plot-body, .rows {
    background: var(--glass);
    border-radius: 22px;
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .plot-body {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 360px;
    padding: clamp(16px, 2.2vw, 24px);
    border-radius: 26px;
  }
  .plot-empty { justify-content: center; align-items: center; }
  .waiting-note { margin: auto 0; padding: 24px 0; text-align: center; font-size: 13px; color: var(--ink-2); }
  .metric { display: flex; align-items: baseline; gap: 8px; }
  .metric strong {
    font: 600 clamp(40px, 5vw, 60px)/1.1 var(--rounded);
    letter-spacing: -0.025em;
    filter: drop-shadow(0 0 14px var(--halo));
  }
  .metric span, .metric-label, .row small, time { color: var(--ink-2); font-size: 12px; }
  .metric-label { margin-bottom: 4px; overflow-wrap: anywhere; }
  .details { display: flex; flex-direction: column; gap: 16px; flex: 1; }
  .details > section { display: flex; flex-direction: column; min-width: 0; }
  .details > section:last-child { flex: 1; }
  .details > section:last-child .rows { flex: 1; }
  .rows { padding: 4px clamp(14px, 2vw, 20px); }
  .row, .event {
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
    padding: 11px 0;
    overflow-wrap: anywhere;
  }
  button.row {
    cursor: pointer;
    margin: 0 -10px;
    width: calc(100% + 20px);
    padding: 11px 10px;
    border-radius: 12px;
    transition: background-color 0.18s;
  }
  button.row:hover { background: var(--glass-strong); }
  button.row.selected { background: color-mix(in srgb, var(--star) 14%, transparent); }
  .identity b { display: inline-flex; align-items: center; gap: 7px; }
  .identity b i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .identity b i.on { background: var(--good); box-shadow: 0 0 6px color-mix(in srgb, var(--good) 58%, transparent); }
  .identity, .readings { display: grid; gap: 3px; }
  .readings { text-align: end; }
  .readings b, time { font-variant-numeric: tabular-nums; }
  .row + .row, .event + .event { border-top: 1px solid var(--line-faint); }
  .event time { white-space: nowrap; }
  .quiet-empty { margin: 0; padding: 18px 0; font-size: 12.5px; color: var(--ink-3); }
</style>
