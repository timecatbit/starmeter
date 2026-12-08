<script lang="ts">
  import { closeList, listOpen, openList } from '../lib/expanded.svelte';
  import { t } from '../lib/i18n.svelte';
  import { deviceHref, type Device } from '../lib/hubStatus.svelte';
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
  /** HUB-UX-02: layout follows total registered Hub devices so online/offline changes never shift columns. */
  const singleDevice = $derived(devices.length === 1);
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
          single={singleDevice}
          {now}
          {stale}
          {reading}
          compact={true}
          href={deviceHref(d.id)}
          {rangeLabel}
          rangeStats={stats ?? null}
          todayHours={stats?.todayHours ?? []}
          onselect={choose}
        />
      {/each}
    </div>
  {:else if singleDevice}
    {@const d = visibleDevices[0]}
    {@const stats = byId.get(d.id)}
    <div class="fleet-table single-table">
      <HubDeviceRow
        device={d}
        displayName={stats?.name || d.name}
        mode="home"
        single={true}
        {now}
        {stale}
        {reading}
        compact={false}
        href={deviceHref(d.id)}
        {rangeLabel}
        rangeStats={stats ?? null}
        todayHours={stats?.todayHours ?? []}
        onselect={choose}
      />
    </div>
  {:else}
    <div class="fleet-table">
      <div class="fleet-group-row" aria-hidden="true">
        <span class="grp-now">{t('此刻')}</span>
        <span class="grp-range" class:reading>{t('{range}用量', { range: rangeLabel })}</span>
      </div>
      <div class="fleet-head-row" aria-hidden="true">
        <span class="col-device">{t('设备')}</span>
        <span class="col-status">{t('状态')}</span>
        <span class="col-rate num">Token/s</span>
        <span class="col-cost num">{t('费用')}</span>
        <span class="col-tokens num">{t('Token')}</span>
        <span class="col-req num">{t('请求')}</span>
        <span class="col-spark num">{t('今天每小时')}</span>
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
    --fleet-cols: minmax(0, 1.02fr) minmax(0, 1.22fr) 104px 92px 74px 64px 92px 14px;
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

  .fleet-table.single-table {
    --fleet-cols: minmax(0, 1.15fr) minmax(0, 1.55fr) 124px 14px;
  }

  .fleet-group-row {
    display: grid;
    grid-template-columns: var(--fleet-cols);
    align-items: center;
    column-gap: var(--fleet-gap);
    width: 100%;
    box-sizing: border-box;
    padding: 9px var(--fleet-px) 2px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--ink-2);
    user-select: none;
    pointer-events: none;
  }
  /* Each group's name over its own columns, a hairline under it to the columns' ends: 此刻 over the speed, the range
     over its cost, tokens and requests. */
  .fleet-group-row > span { padding-bottom: 4px; border-bottom: 0.5px solid var(--line); text-align: center; white-space: nowrap; }
  .fleet-group-row .grp-now { grid-column: 3 / 4; }
  .fleet-group-row .grp-range { grid-column: 4 / 7; transition: opacity 0.35s; }
  .fleet-group-row .grp-range.reading { opacity: 0.45; }

  .fleet-head-row {
    display: grid;
    grid-template-columns: var(--fleet-cols);
    align-items: center;
    column-gap: var(--fleet-gap);
    width: 100%;
    box-sizing: border-box;
    padding: 3px var(--fleet-px) 8px;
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
  .fleet-head-row .col-rate,
  .fleet-head-row .col-cost,
  .fleet-head-row .col-tokens,
  .fleet-head-row .col-req,
  .fleet-head-row .col-spark {
    text-align: right;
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
    .fleet-table:not(.single-table) {
      --fleet-cols: minmax(0, 1fr) minmax(0, 1.15fr) 100px 88px 70px 14px;
      --fleet-gap: 10px;
      --fleet-px: 14px;
    }
    .fleet-group-row .grp-range { grid-column: 4 / 6; }
    .fleet-head-row .col-req,
    .fleet-head-row .col-spark {
      display: none;
    }
  }
</style>
