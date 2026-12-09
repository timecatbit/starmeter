<script lang="ts">
  import { closeList, listOpen, openList } from '../lib/expanded.svelte';
  import { t } from '../lib/i18n.svelte';
  import { deviceHref, newestVersion, olderVersion, type Device } from '../lib/hubStatus.svelte';
  import type { Dashboard } from '../lib/types';
  import HubDeviceRow from './HubDeviceRow.svelte';

  let { devices, data, now, stale = false, reading = false, choose }: {
    devices: Device[];
    data?: Dashboard | null;
    now: number;
    stale?: boolean;
    reading?: boolean;
    choose: (id: string) => void;
  } = $props();

  let boxWidth = $state(typeof window === 'undefined' ? 1200 : window.innerWidth);
  const compact = $derived(boxWidth > 0 && boxWidth < 640);
  const limit = $derived(compact ? 5 : 10);
  const isOpen = $derived(listOpen('hub-fleet'));
  const needsFold = $derived(devices.length > limit);
  const visibleDevices = $derived(isOpen || !needsFold ? devices : devices.slice(0, limit));
  const hiddenWorking = $derived(
    !isOpen && needsFold
      ? devices.slice(limit).filter((d) => d.online && d.state === 'working').length
      : 0,
  );

  const byId = $derived(new Map(data?.deviceList?.map((row) => [row.id, row])));
  const rangeLabel = $derived(data?.rangeLabel || t('今天'));
  /** Every device's tokens in the range, for each row's part of it (the devices whose figures count). */
  const fleetTokens = $derived(
    (data?.deviceList ?? []).reduce((sum, row) => sum + (row.fresh !== false ? (row.tokens ?? 0) : 0), 0),
  );
  /** The tools' names and logos, from the tool cards (always per tool, whatever the grouping). */
  const toolInfo = $derived(new Map((data?.providers ?? []).map((p) => [p.id, p])));
  /** How many tools the device used in the range: the Hub lists the first few by tokens and counts them all
   *  (`toolCount`; an older Hub only lists them). */
  const toolCountOf = (id: string) => {
    const row = byId.get(id);
    return Math.max(row?.toolCount ?? 0, row?.tools?.length ?? 0);
  };
  function toolsOf(id: string) {
    const row = byId.get(id);
    const list = row?.tools ?? [];
    // Each tool's part of everything the device used, not only of the few listed.
    const total = Math.max(row?.tokens ?? 0, list.reduce((sum, tool) => sum + tool.tokens, 0));
    return list.map((tool) => {
      const info = toolInfo.get(tool.id);
      return {
        id: tool.id,
        name: info?.name ?? tool.id,
        share: total > 0 ? tool.tokens / total : 0,
        image: info?.image,
        template: info?.template,
        symbol: info?.symbol,
      };
    });
  }
  const shareOf = (id: string) => {
    const row = byId.get(id);
    return fleetTokens > 0 && row && row.fresh !== false ? (row.tokens ?? 0) / fleetTokens : null;
  };
  /** The newest Starmeter among the devices: a device behind it is marked on its row. */
  const newest = $derived(newestVersion(devices));
  const isOlder = (d: Device) => !!d.version && !!newest && olderVersion(d.version, newest);
</script>

<div class="fleet-wrap" class:stale bind:clientWidth={boxWidth}>
  {#if devices.length === 0}
    <div class="fleet-empty">
      <b>{t('还没有设备连上这个 Hub')}</b>
      <p>{t('在桌面端的“网络访问 → 多设备”填入地址与上报 Key，或在 Linux 服务器运行 starmeter agent init 接入。')}</p>
    </div>
  {:else if compact}
    <div class="fleet-cards">
      {#each visibleDevices as d (d.id)}
        {@const stats = byId.get(d.id)}
        <HubDeviceRow
          device={d}
          displayName={stats?.name || d.name}
          mode="home"
          single={false}
          {now}
          {stale}
          {reading}
          compact={true}
          href={deviceHref(d.id)}
          {rangeLabel}
          rangeStats={stats ?? null}
          todayHours={stats?.todayHours ?? []}
          tools={toolsOf(d.id)}
          toolCount={toolCountOf(d.id)}
          tokenShare={shareOf(d.id)}
          older={isOlder(d)}
          onselect={choose}
        />
      {/each}
    </div>
  {:else}
    <div class="fleet-table">
      <div class="fleet-head-row" aria-hidden="true">
        <span class="col-device">{t('设备')}</span>
        <span class="col-status">{t('状态')}</span>
        <span class="col-tools" class:reading>{t('常用工具')}</span>
        <span class="col-cost num" class:reading>{t('{range}费用', { range: rangeLabel })}</span>
        <span class="col-tokens num" class:reading>{t('Token')}</span>
        <span class="col-req num" class:reading>{t('请求')}</span>
        <span class="col-spark">{t('今天每小时')}</span>
        <span class="col-go"></span>
      </div>
      {#each visibleDevices as d (d.id)}
        {@const stats = byId.get(d.id)}
        <HubDeviceRow
          device={d}
          displayName={stats?.name || d.name}
          mode="home"
          single={false}
          {now}
          {stale}
          {reading}
          compact={false}
          href={deviceHref(d.id)}
          {rangeLabel}
          rangeStats={stats ?? null}
          todayHours={stats?.todayHours ?? []}
          tools={toolsOf(d.id)}
          toolCount={toolCountOf(d.id)}
          tokenShare={shareOf(d.id)}
          older={isOlder(d)}
          onselect={choose}
        />
      {/each}
    </div>
  {/if}

  {#if needsFold}
    <button
      type="button"
      class="more fleet-more"
      onclick={() => (isOpen ? closeList : openList)('hub-fleet')}
    >
      {#if isOpen}
        {t('收起')}
      {:else if hiddenWorking > 0}
        {t('查看全部 {n} 台 · {w} 台在工作', { n: devices.length, w: hiddenWorking })}
      {:else}
        {t('查看全部 {n} 台', { n: devices.length })}
      {/if}
    </button>
  {/if}
</div>

<style>
  .fleet-wrap {
    container: hub-fleet / inline-size;
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  .fleet-wrap.stale { opacity: 0.68; }

  .fleet-table {
    --fleet-cols: minmax(0, 1fr) minmax(0, 1.15fr) 84px 92px 84px 60px 124px 14px;
    --fleet-gap: clamp(10px, 1.4cqi, 16px);
    --fleet-px: clamp(14px, 1.5cqi, 18px);
    display: flex;
    flex-direction: column;
    min-width: 0;
    border-radius: 22px;
    overflow: hidden;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }

  .fleet-head-row {
    display: grid;
    grid-template-columns: var(--fleet-cols);
    align-items: center;
    column-gap: var(--fleet-gap);
    width: 100%;
    box-sizing: border-box;
    padding: 11px var(--fleet-px) 9px;
    font-size: 11px;
    font-weight: 500;
    line-height: 1.3;
    color: var(--ink-3);
    user-select: none;
    pointer-events: none;
  }
  .fleet-head-row > span {
    white-space: nowrap;
  }
  .fleet-head-row .reading { opacity: 0.45; transition: opacity 0.35s; }
  /* 设备 over the names, not over their dots. */
  .fleet-head-row .col-device { padding-left: 15px; }
  /* The data columns' headings sit in the middle of their columns, over values that sit there too. */
  .fleet-head-row .col-tools,
  .fleet-head-row .col-cost,
  .fleet-head-row .col-tokens,
  .fleet-head-row .col-req,
  .fleet-head-row .col-spark {
    text-align: center;
  }

  .fleet-cards {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }

  .fleet-empty {
    padding: 20px 22px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    font-size: 13.5px;
    color: var(--ink);
  }
  .fleet-empty p {
    color: var(--ink-2);
    line-height: 1.55;
    margin: 6px 0 0;
  }

  .fleet-more {
    align-self: center;
    height: 34px;
    padding: 0 18px;
    border-radius: 999px;
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    color: var(--star);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    cursor: pointer;
    transition: background-color 0.18s ease;
  }
  @media (hover: hover) {
    .fleet-more:hover { background: var(--glass-strong); }
  }

  @container hub-fleet (max-width: 879px) {
    .fleet-table {
      --fleet-cols: minmax(0, 1fr) minmax(0, 1.1fr) 76px 88px 80px 14px;
      --fleet-gap: 10px;
      --fleet-px: 14px;
    }
    .fleet-head-row .col-req,
    .fleet-head-row .col-spark {
      display: none;
    }
  }
</style>
