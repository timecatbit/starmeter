<script lang="ts">
  import { onMount } from 'svelte';
  import { language, t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import {
    formatOfflineTime,
    liveUnavailableReason,
    platformLabel,
    toolName,
    workingSentence,
    type Activity,
    type Device,
    type HubReader,
    type HubStatus,
  } from '../lib/hubStatus.svelte';
  import StageLiveChart from './StageLiveChart.svelte';
  import StageNumber from './StageNumber.svelte';

  let {
    reader,
    status,
    events,
    part,
    stale = false,
    onselect,
  }: {
    part: 'plot' | 'list';
    reader: HubReader;
    status: HubStatus;
    events: Activity[];
    stale?: boolean;
    onselect?: (id: string) => void;
  } = $props();

  let clock = $state(Date.now());
  onMount(() => {
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') clock = Date.now();
    }, 1000);
    return () => clearInterval(timer);
  });

  const devices = $derived(status.devices);
  const onlineCount = $derived(devices.filter((d) => d.online).length);
  const workingCount = $derived(devices.filter((d) => d.online && d.state === 'working').length);
  const sessionCount = $derived(devices.reduce((sum, d) => sum + (d.online ? Math.max(0, d.runningSessions) : 0), 0));
  const connected = $derived(devices.filter((d) => d.online && d.live === 'on'));
  const eligible = $derived(devices.filter((d) => d.online && (d.live === 'on' || d.live === 'starting')));
  const chartSource = $derived(reader.fleetChartSource(status));

  const totalRate = $derived.by(() => {
    void reader.feedVersion;
    void clock;
    if (!connected.length) return null;
    if (!chartSource.ready()) return null;
    return reader.feed.rate(clock) ?? 0;
  });

  function deviceRate(d: Device): number {
    void reader.feedVersion;
    void clock;
    if (!d.online || d.live !== 'on') return 0;
    if (reader.feed.samples.length > 0) return reader.feed.rateAt(clock, d.id) ?? 0;
    return 0;
  }

  /** Fleet device ordering (`DESIGN.md` §3.4): live working (by speed) -> live idle -> starting -> non-live online -> offline. */
  const orderedDevices = $derived.by(() => {
    void reader.feedVersion;
    void clock;
    const rank = (d: Device) => {
      if (!d.online) return 4;
      if (d.live === 'on' && d.state === 'working') return 0;
      if (d.live === 'on') return 1;
      if (d.live === 'starting') return 2;
      return 3;
    };
    return [...devices].sort((a, b) => {
      const ra = rank(a), rb = rank(b);
      if (ra !== rb) return ra - rb;
      if (ra <= 1) {
        const diff = deviceRate(b) - deviceRate(a);
        if (Math.abs(diff) > 0.1) return diff;
      }
      return a.name.localeCompare(b.name);
    });
  });

  const subtitle = $derived.by(() => {
    const parts: string[] = [];
    if (workingCount > 0) parts.push(t('{n} 台在工作', { n: workingCount }));
    else parts.push(t('全部空闲'));
    if (sessionCount > 0) parts.push(t('{n} 个会话', { n: sessionCount }));
    parts.push(t('{on}/{total} 在线', { on: onlineCount, total: devices.length }));
    return parts.join(' · ');
  });

  function rowStatusText(d: Device): string {
    if (!d.online) {
      const seen = formatOfflineTime(d.lastSeen, language.current);
      return seen ? t('离线 · 上次在线 {time}', { time: seen }) : t('离线');
    }
    if (d.live === 'unsupported' || d.live === 'off') {
      return liveUnavailableReason(d, status.liveInterval, t);
    }
    if (d.live === 'starting') return t('正在连线…');
    if (d.state === 'working') return workingSentence(d, t);
    return t('空闲');
  }
</script>

{#if part === 'plot'}
  {#if devices.length === 0}
    <section class="empty-card">
      <b>{t('还没有设备连上这个 Hub')}</b>
      <p>{t('在桌面端的“网络访问 → 多设备”填入地址与上报 Key，或在 Linux 服务器运行 starmeter agent init 接入。')}</p>
    </section>
  {:else}
    <section class="plot" class:stale>
      <header class="plot-heading">
        <div class="heading-left">
          <h2 tabindex="-1">{t('全部设备实时输出')}</h2>
        </div>
        <p class:connected={connected.length > 0 && !stale}>
          <i aria-hidden="true"></i>
          {#if connected.length > 0}
            {t('实时 · 每 {n} 秒', { n: status.liveInterval })}
          {:else if eligible.length > 0}
            {t('正在连线 {n} 台设备…', { n: eligible.length })}
          {:else}
            {t('暂无可实时查看的设备')}
          {/if}
        </p>
      </header>

      <div class="plot-body" class:plot-empty={!eligible.length && reader.feed.samples.length === 0}>
        {#if eligible.length || reader.feed.samples.length > 0}
          <div class="metric-head">
            <div class="metric-left">
              <div class="metric">
                <strong class="num" class:unknown={totalRate === null} data-figure="rate">
                  <StageNumber value={totalRate === null ? '—' : rateText(totalRate)} />
                </strong>
                <span>Token/s</span>
              </div>
              <p class="metric-sub">{subtitle}</p>
            </div>
          </div>
          <div class="chart-wrap">
            <StageLiveChart source={chartSource} height={240} />
          </div>
        {:else}
          <div class="waiting-note">{t('暂无可实时查看的设备')}</div>
        {/if}
      </div>
    </section>
  {/if}
{:else if devices.length > 0}
  <div class="details" class:stale>
    <section class="list">
      <header class="section-head">
        <h2>{t('设备')}</h2>
        <span class="section-meta num">
          {workingCount > 0
            ? t('{w} 工作中 · {on}/{total} 在线', { w: workingCount, on: onlineCount, total: devices.length })
            : t('{on}/{total} 在线', { on: onlineCount, total: devices.length })}
        </span>
      </header>
      <div class="rows">
        {#each orderedDevices as d (d.id)}
          {@const liveReady = d.online && d.live === 'on'}
          {@const working = d.online && d.state === 'working'}
          {@const devRate = deviceRate(d)}
          {@const sharePct = liveReady && (totalRate ?? 0) > 0.5 ? Math.min(100, Math.round((devRate / (totalRate ?? 1)) * 100)) : 0}
          {@const plat = platformLabel(d, t)}
          <button
            type="button"
            class="row"
            class:offline={!d.online}
            onclick={() => onselect?.(d.id)}
          >
            <div class="identity">
              <div class="identity-top">
                <b><i class:on={d.online && !stale} class:working={working && !stale} aria-hidden="true"></i>{d.name}</b>
                {#if plat}
                  <span class="plat">{plat}</span>
                {/if}
              </div>
              <small>{rowStatusText(d)}</small>
            </div>
            <div class="readings">
              {#if liveReady}
                <div class="rate-col">
                  <b class="num">{rateText(devRate)} <small>Token/s</small></b>
                  {#if sharePct > 0}
                    <div class="mini-bar" aria-hidden="true"><i style:width="{Math.max(8, sharePct)}%"></i></div>
                  {/if}
                </div>
              {/if}
              <span class="go" aria-hidden="true">›</span>
            </div>
          </button>
        {/each}
      </div>
    </section>

    <section class="events">
      <header class="section-head">
        <h2>{t('动态')}</h2>
      </header>
      <div class="rows">
        {#each events.slice().reverse() as e (e.seq)}
          <button type="button" class="event event-btn" onclick={() => onselect?.(e.device)}>
            <span class="event-text">
              <i class="ev-dot {e.kind}" aria-hidden="true"></i>
              <span>
                {e.name} · {t(({ online: '上线', offline: '离线', working: '开始工作', idle: '空闲' })[e.kind])}
                {#if e.tools.length} · {e.tools.map(toolName).join(' · ')}{/if}
              </span>
            </span>
            <span class="event-right">
              <time class="num" datetime={new Date(e.t * 1000).toISOString()}>
                {new Date(e.t * 1000).toLocaleTimeString(language.current)}
              </time>
              <span class="go" aria-hidden="true">›</span>
            </span>
          </button>
        {:else}
          <p class="quiet-empty">{t('一有动静就会出现在这里')}</p>
        {/each}
      </div>
    </section>
  </div>
{/if}

<style>
  .empty-card {
    padding: 20px 22px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    font-size: 13.5px;
    color: var(--ink);
  }
  .empty-card p { color: var(--ink-2); line-height: 1.55; margin: 6px 0 0; }

  .plot, .details, .identity, .readings { min-width: 0; }
  .plot.stale, .details.stale { opacity: 0.68; }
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
  .heading-left { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .plot h2, .details h2 {
    margin: 0;
    font-size: 17px;
    line-height: 1.4;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: var(--ink);
  }
  :global(.desk) .plot h2, :global(.desk) .details h2 { font-size: 20px; font-weight: 700; letter-spacing: -0.015em; }
  .section-meta { font-size: 12px; color: var(--ink-2); }
  .plot-heading p { display: flex; align-items: center; gap: 6px; margin: 0; color: var(--ink-2); font-size: 12px; }
  .plot-heading p i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .plot-heading p.connected i { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }

  .plot-body, .rows {
    background: var(--glass);
    border-radius: 22px;
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .plot-body {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-height: 220px;
    padding: clamp(16px, 2.2vw, 22px);
    border-radius: 26px;
  }
  .plot-empty { justify-content: center; align-items: center; }
  .waiting-note { margin: auto 0; padding: 24px 0; text-align: center; font-size: 13px; color: var(--ink-2); }

  .metric-head { display: flex; align-items: flex-end; justify-content: space-between; flex-wrap: wrap; gap: 8px 20px; }
  .metric-left { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .metric { display: flex; align-items: baseline; gap: 8px; }
  .metric strong {
    font: 600 clamp(38px, 4.6vw, 54px)/1.08 var(--rounded);
    letter-spacing: -0.025em;
    color: var(--ink);
    filter: drop-shadow(0 0 14px var(--halo));
  }
  .metric strong.unknown { color: var(--ink-3); filter: none; }
  .metric span, .row small, time { color: var(--ink-2); font-size: 12px; }
  .metric-sub { margin: 0; font-size: 13px; color: var(--ink-2); }
  .chart-wrap { width: 100%; min-width: 0; }

  .details { display: flex; flex-direction: column; gap: 20px; width: 100%; }
  .details > section { display: flex; flex-direction: column; width: 100%; min-width: 0; }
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
    padding: 12px 0;
    overflow-wrap: anywhere;
  }
  button.row, button.event-btn {
    cursor: pointer;
    margin: 0 -10px;
    width: calc(100% + 20px);
    padding: 12px 10px;
    border-radius: 12px;
    transition: background-color 0.18s;
  }
  button.row:hover, button.event-btn:hover { background: var(--glass-strong); }
  button.row.offline { opacity: 0.78; }

  .identity-top { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 8px; min-width: 0; }
  .identity b { display: inline-flex; align-items: center; gap: 7px; }
  .identity b i { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .identity b i.on { background: var(--good); box-shadow: 0 0 6px color-mix(in srgb, var(--good) 58%, transparent); }
  .identity b i.working { animation: pulse 2s ease-in-out infinite; }
  @keyframes pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 65%, transparent); }
    50% { box-shadow: 0 0 0 5px transparent; }
  }
  .plat {
    font-size: 11px;
    color: var(--ink-3);
    padding: 1px 7px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--ink) 6%, transparent);
  }
  .identity { display: grid; gap: 3px; }
  .readings { display: inline-flex; align-items: center; gap: 12px; text-align: end; }
  .rate-col { display: flex; flex-direction: column; align-items: flex-end; gap: 4px; }
  .rate-col b small { font-weight: 500; color: var(--ink-2); }
  .mini-bar {
    width: 72px;
    height: 3px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--ink) 12%, transparent);
    overflow: hidden;
  }
  .mini-bar i { display: block; height: 100%; border-radius: 99px; background: var(--star); }
  .go { color: var(--ink-3); font-size: 18px; line-height: 1; transition: color 0.18s; }
  button.row:hover .go, button.event-btn:hover .go { color: var(--ink); }

  .event-text { display: inline-flex; align-items: center; gap: 8px; min-width: 0; }
  .event-right { display: inline-flex; align-items: center; gap: 10px; flex: none; }
  .ev-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .ev-dot.online { background: var(--good); }
  .ev-dot.working { background: var(--star); }
  .ev-dot.offline { background: var(--warn); }

  .row + .row, .event + .event { border-top: 1px solid var(--line-faint); }
  .event time { white-space: nowrap; }
  .quiet-empty { margin: 0; padding: 18px 0; font-size: 12.5px; color: var(--ink-3); }
</style>
