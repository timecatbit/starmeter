<script lang="ts">
  import { onMount } from 'svelte';
  import { toolColour } from '../lib/colors';
  import { language, t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import {
    formatOfflineTime,
    liveUnavailableReason,
    toolName,
    TOTAL_ONLY_ID,
    workingSentence,
    type Device,
    type HubReader,
    type HubStatus,
  } from '../lib/hubStatus.svelte';
  import { panel } from '../lib/ui.svelte';
  import StageLiveChart from './StageLiveChart.svelte';
  import StageNumber from './StageNumber.svelte';

  let {
    reader,
    status,
    device,
    stale = false,
  }: {
    reader: HubReader;
    status: HubStatus;
    device: Device;
    stale?: boolean;
  } = $props();

  let clock = $state(Date.now());
  onMount(() => {
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') clock = Date.now();
    }, 1000);
    return () => clearInterval(timer);
  });

  const liveReady = $derived(device.online && status.liveInterval > 0 && device.live === 'on');
  const liveStarting = $derived(device.online && status.liveInterval > 0 && device.live === 'starting');
  const working = $derived(device.online && device.state === 'working');
  const chartSource = $derived(reader.deviceChartSource(device));

  const currentRate = $derived.by(() => {
    void reader.feedVersion;
    void clock;
    if (!liveReady) return null;
    if (!chartSource.ready()) return null;
    return reader.feed.rate(clock) ?? 0;
  });

  /** Per-tool live speed breakdown for active tools (no 5-minute peak/avg, `HUB-CURVE-1`). */
  const activeToolSpeeds = $derived.by(() => {
    void reader.feedVersion;
    void clock;
    if (!liveReady) return [];
    const ids = new Set<string>();
    if (working) for (const id of device.activeTools) ids.add(id);
    for (const s of reader.feed.samples) {
      for (const id of Object.keys(s.outputs ?? {})) {
        if (id !== TOTAL_ONLY_ID) ids.add(id);
      }
    }
    const items = [...ids]
      .map((id) => ({
        id,
        name: toolName(id),
        rate: reader.feed.rateAt(clock, id) ?? 0,
        active: working && device.activeTools.includes(id),
        colour: toolColour(id, panel.dark),
      }))
      .filter((item) => item.active || item.rate >= 0.5);
    items.sort((a, b) => b.rate - a.rate || Number(b.active) - Number(a.active) || a.name.localeCompare(b.name));
    return items;
  });

  const unavailableReason = $derived(liveUnavailableReason(device, status.liveInterval, t));
</script>

<section class="now-section" class:stale>
  <header class="section-head">
    <h2>{t('此刻')}</h2>
    {#if liveReady}
      <p class="cadence connected"><i aria-hidden="true"></i>{t('实时 · 每 {n} 秒', { n: status.liveInterval })}</p>
    {/if}
  </header>

  <div class="now-card">
    {#if liveReady}
      <div class="rate-row">
        <strong class="num" class:unknown={currentRate === null} data-figure="rate">
          <StageNumber value={currentRate === null ? '—' : rateText(currentRate)} />
        </strong>
        <span class="unit">Token/s</span>
      </div>

      <div class="chart-wrap">
        <StageLiveChart source={chartSource} height={220} />
      </div>

      {#if activeToolSpeeds.length}
        <div class="tool-pills">
          {#each activeToolSpeeds as item (item.id)}
            <span class="tool-pill">
              <i style:background={item.colour} aria-hidden="true"></i>
              <span class="tool-name">{item.name}</span>
              <b class="num">{rateText(item.rate)}</b>
              <small>Token/s</small>
            </span>
          {/each}
        </div>
      {/if}
    {:else if liveStarting}
      <div class="status-box">
        <p class="primary-state">{t('正在连线…')}</p>
        <p class="sub-state">
          {working ? workingSentence(device, t) : t('空闲')}
          {#if working && device.outputRate > 0.5}
            · {rateText(device.outputRate)} Token/s
          {/if}
        </p>
      </div>
    {:else if device.online}
      <div class="status-box">
        <p class="primary-state">
          {unavailableReason}
          {#if device.outputRate > 0.5}
            <span class="hb-rate num">· {rateText(device.outputRate)} Token/s</span>
          {/if}
        </p>
        <p class="sub-state">
          {device.liveReason === 'swiftbar'
            ? t('状态随 SwiftBar 刷新上报，几分钟一次')
            : t('状态每 {n} 秒更新', { n: status.heartbeat || 10 })}
        </p>
      </div>
    {:else}
      <div class="status-box">
        <p class="primary-state">{t('离线')}</p>
        {#if device.lastSeen > 0}
          <p class="sub-state">{t('上次在线 {time}', { time: formatOfflineTime(device.lastSeen, language.current) })}</p>
        {/if}
      </div>
    {/if}
  </div>
</section>

<style>
  .now-section { display: flex; flex-direction: column; width: 100%; min-width: 0; flex: 1; }
  .now-section.stale { opacity: 0.68; }

  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 6px 12px;
    min-height: 30px;
    margin: 0 2px 10px;
  }
  .section-head h2 {
    margin: 0;
    font-size: 17px;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: var(--ink);
  }
  :global(.desk) .section-head h2 { font-size: 20px; font-weight: 700; letter-spacing: -0.015em; }

  .cadence {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    font-size: 12px;
    color: var(--ink-2);
  }
  .cadence i { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .cadence.connected i { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }

  .now-card {
    display: flex;
    flex-direction: column;
    flex: 1;
    gap: 14px;
    padding: clamp(16px, 2.2vw, 22px);
    border-radius: 24px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    min-width: 0;
  }

  .rate-row { display: flex; align-items: baseline; gap: 8px; }
  .rate-row strong {
    font: 600 clamp(38px, 4.6vw, 54px)/1.08 var(--rounded);
    letter-spacing: -0.025em;
    color: var(--ink);
    filter: drop-shadow(0 0 14px var(--halo));
  }
  .rate-row strong.unknown { color: var(--ink-3); filter: none; }
  .unit { font-size: 13px; color: var(--ink-2); }

  .chart-wrap { width: 100%; min-width: 0; }

  .tool-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .tool-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 11px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--ink) 6%, transparent);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12.5px;
    color: var(--ink);
  }
  .tool-pill i { width: 7px; height: 7px; border-radius: 50%; flex: none; }
  .tool-name { color: var(--ink-2); }
  .tool-pill b { font-weight: 600; color: var(--ink); }
  .tool-pill small { font-size: 11px; color: var(--ink-3); }

  .status-box { display: flex; flex-direction: column; gap: 5px; }
  .primary-state {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--ink);
    line-height: 1.4;
    overflow-wrap: anywhere;
  }
  .hb-rate { font-weight: 500; color: var(--ink-2); }
  .sub-state {
    margin: 0;
    font-size: 13px;
    color: var(--ink-2);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
</style>
