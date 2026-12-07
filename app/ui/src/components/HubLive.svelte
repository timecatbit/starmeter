<script lang="ts">
  import { onMount } from 'svelte';
  import { language, t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import {
    deviceHref,
    toolName,
    type Activity,
    type Device,
    type HubReader,
    type HubStatus,
  } from '../lib/hubStatus.svelte';
  import HubDeviceRow from './HubDeviceRow.svelte';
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
  let boxWidth = $state(typeof window === 'undefined' ? 1200 : window.innerWidth);
  const compact = $derived(boxWidth > 0 && boxWidth < 640);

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

  /** Fleet device ordering (`DESIGN.md` §3.4, `HUB-19`, `R13-17`): live-capable online -> non-live online -> offline,
   *  sorted stably by name within each group so rows never jump under the pointer when speeds change. */
  const orderedDevices = $derived.by(() => {
    const rank = (d: Device) => {
      if (!d.online) return 2;
      if (d.live === 'on' || d.live === 'starting') return 0;
      return 1;
    };
    return [...devices].sort((a, b) => {
      const ra = rank(a), rb = rank(b);
      if (ra !== rb) return ra - rb;
      return a.name.localeCompare(b.name) || a.id.localeCompare(b.id);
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

  /** Actionable empty-state explanation when no device can stream live (`HUB-DISP-2`). */
  const noLiveGuidance = $derived.by(() => {
    const online = devices.filter((d) => d.online);
    if (online.length === 0) return t('设备都离线');
    if (online.every((d) => d.liveReason === 'swiftbar')) {
      return t('SwiftBar 版不支持实时，改用独立版 App 或命令行 starmeter agent 后可以在这里看实时输出。');
    }
    if (online.every((d) => d.live === 'unsupported' && d.liveReason !== 'swiftbar')) {
      return t('在线设备的 Starmeter 版本较旧，升级到最新版本后可以在这里看实时输出。');
    }
    if (online.every((d) => d.live === 'off')) {
      return t('在线设备关闭了实时查看，在那台电脑的“网络访问 → 多设备”打开后可以在这里看实时输出。');
    }
    return t('在线设备目前都未开启或不支持实时查看。改用独立版 App、升级版本，或在“网络访问 → 多设备”打开实时查看。');
  });

  const hasLiveChart = $derived(eligible.length > 0 || reader.feed.samples.length > 0);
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
        {#if connected.length > 0 || eligible.length > 0}
          <p class:connected={connected.length > 0 && !stale}>
            <i aria-hidden="true"></i>
            {#if connected.length > 0}
              {t('实时 · 每 {n} 秒', { n: status.liveInterval })}
            {:else}
              {t('正在连线 {n} 台设备…', { n: eligible.length })}
            {/if}
          </p>
        {/if}
      </header>

      {#if hasLiveChart}
        <div class="plot-body">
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
        </div>
        {#if !status.hubCanDelete}
          <!-- A visitor's: when 实时 stops and how it wouldn't (the user: 要在合适的地方提醒用户实时一定时间会停，如果不停，就怎么样);
               a tab in 管理模式 never pauses (UX-30). -->
          <p class="pause-note">{t('实时 10 分钟没人操作会暂停，点一下继续。进入管理模式就一直开着：在设备页 ⋯ 里填上报 Key，或从已连上 Hub 的电脑打开看板。')}</p>
        {/if}
      {:else}
        <div class="empty-card live-unavailable-card">
          <b>{t('暂时没有能实时查看的设备')}</b>
          <p>{noLiveGuidance}</p>
        </div>
      {/if}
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
      <div class="live-fleet-wrap" bind:clientWidth={boxWidth}>
        {#if compact}
          <div class="fleet-cards">
            {#each orderedDevices as d (d.id)}
              {@const liveReady = d.online && d.live === 'on'}
              {@const devRate = deviceRate(d)}
              {@const sharePct = liveReady && (totalRate ?? 0) > 0.5 ? Math.min(100, Math.round((devRate / (totalRate ?? 1)) * 100)) : 0}
              <HubDeviceRow
                device={d}
                displayName={d.name}
                mode="live"
                now={status.now}
                {stale}
                compact={true}
                href={deviceHref(d.id, true)}
                liveInterval={status.liveInterval}
                liveRate={devRate}
                {sharePct}
                {onselect}
              />
            {/each}
          </div>
        {:else}
          <div class="fleet-table live-table">
            <div class="fleet-head-row" aria-hidden="true">
              <span class="col-device">{t('设备')}</span>
              <span class="col-status">{t('状态')}</span>
              <span class="col-live-rate num">{t('此刻')}</span>
              <span class="col-go"></span>
            </div>
            {#each orderedDevices as d (d.id)}
              {@const liveReady = d.online && d.live === 'on'}
              {@const devRate = deviceRate(d)}
              {@const sharePct = liveReady && (totalRate ?? 0) > 0.5 ? Math.min(100, Math.round((devRate / (totalRate ?? 1)) * 100)) : 0}
              <HubDeviceRow
                device={d}
                displayName={d.name}
                mode="live"
                now={status.now}
                {stale}
                compact={false}
                href={deviceHref(d.id, true)}
                liveInterval={status.liveInterval}
                liveRate={devRate}
                {sharePct}
                {onselect}
              />
            {/each}
          </div>
        {/if}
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

  .plot, .details { min-width: 0; }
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

  .plot-body, .rows, .fleet-table {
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
  .metric span, time { color: var(--ink-2); font-size: 12px; }
  .metric-sub { margin: 0; font-size: 13px; color: var(--ink-2); }
  .chart-wrap { width: 100%; min-width: 0; }
  .pause-note { margin: 10px 2px 0; font-size: 11.5px; line-height: 1.5; color: var(--ink-2); }

  .details { display: flex; flex-direction: column; gap: 20px; width: 100%; }
  .details > section { display: flex; flex-direction: column; width: 100%; min-width: 0; }

  .live-fleet-wrap {
    container: hub-fleet / inline-size;
    min-width: 0;
  }
  .live-table {
    --fleet-cols: minmax(0, 1.05fr) minmax(0, 1.35fr) 128px 14px;
    --fleet-gap: clamp(10px, 1.4cqi, 16px);
    --fleet-px: clamp(14px, 1.5cqi, 18px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    min-width: 0;
  }
  .fleet-head-row {
    display: grid;
    grid-template-columns: var(--fleet-cols);
    align-items: center;
    column-gap: var(--fleet-gap);
    width: 100%;
    box-sizing: border-box;
    padding: 9px var(--fleet-px) 8px;
    font-size: 11.5px;
    font-weight: 500;
    line-height: 1.3;
    color: var(--ink-3);
    user-select: none;
    pointer-events: none;
  }
  .fleet-head-row > span { white-space: nowrap; }
  .fleet-head-row .col-live-rate { text-align: right; }

  .fleet-cards {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }

  .rows { padding: 4px clamp(14px, 2vw, 20px); }
  .event {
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
  button.event-btn {
    cursor: pointer;
    margin: 0 -10px;
    width: calc(100% + 20px);
    padding: 12px 10px;
    border-radius: 12px;
    transition: background-color 0.18s;
  }
  button.event-btn:hover { background: var(--glass-strong); }

  .go { color: var(--ink-3); font-size: 18px; line-height: 1; transition: color 0.18s; }
  button.event-btn:hover .go { color: var(--ink); }

  .event-text { display: inline-flex; align-items: center; gap: 8px; min-width: 0; }
  .event-right { display: inline-flex; align-items: center; gap: 10px; flex: none; }
  .ev-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .ev-dot.online { background: var(--good); }
  .ev-dot.working { background: var(--star); }
  .ev-dot.offline { background: var(--warn); }

  .event + .event { border-top: 1px solid var(--line-faint); }
  .event time { white-space: nowrap; }
  .quiet-empty { margin: 0; padding: 18px 0; font-size: 12.5px; color: var(--ink-3); }
</style>
