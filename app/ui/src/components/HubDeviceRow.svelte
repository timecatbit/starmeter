<script lang="ts">
  import { money, tokens } from '../lib/format';
  import Glyph from './Glyph.svelte';
  import HubSpark from './HubSpark.svelte';
  import { language, t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import {
    formatRowOfflineTime,
    liveUnavailableReason,
    platformLabel,
    workingDetail,
    type Device,
  } from '../lib/hubStatus.svelte';

  let {
    device,
    displayName,
    mode,
    single = false,
    now,
    stale = false,
    reading = false,
    compact = false,
    href,
    rangeLabel = '',
    rangeStats = null,
    todayHours = [],
    tools = [],
    toolCount = 0,
    tokenShare = null,
    older = false,
    liveInterval = 2,
    liveRate = null,
    sharePct = 0,
    onselect,
  }: {
    device: Device;
    displayName: string;
    mode: 'home' | 'live';
    /** True when the Hub has exactly 1 registered device: omit repeated period totals on Overview (`HUB-UX-02`). */
    single?: boolean;
    now: number;
    stale?: boolean;
    reading?: boolean;
    compact?: boolean;
    href: string;
    rangeLabel?: string;
    rangeStats?: { fresh?: boolean; tokens?: number; requests?: number; costUsd?: number | null; replacedBy?: string | null } | null;
    todayHours?: number[];
    /** The tools this device used most in the range, with their logos, for the overview (most first). */
    tools?: { id: string; name: string; share: number; image?: string; template?: boolean; symbol?: string }[];
    /** How many tools it used in the range, the listed ones and the rest. */
    toolCount?: number;
    /** This device's part of every device's tokens in the range (0–1), or null when there is nothing to divide. */
    tokenShare?: number | null;
    /** Its Starmeter is older than another device's: said beside its version. */
    older?: boolean;
    liveInterval?: number;
    liveRate?: number | null;
    sharePct?: number;
    onselect?: (id: string) => void;
  } = $props();

  const working = $derived(device.online && device.state === 'working');
  const liveReady = $derived(mode === 'live' && device.online && device.live === 'on');
  const plat = $derived(platformLabel(device, t));
  const versionText = $derived(device.version ? `v${device.version}` : '');
  const olderTitle = $derived(older ? t('比其他设备的 Starmeter 旧，可以更新') : undefined);
  /** A row whose figures don't count (reinstalled, its record in another; or out of date) shows none of its tools and
   *  no curve either, as its figures say —. */
  const excluded = $derived(!!rangeStats?.replacedBy || rangeStats?.fresh === false);
  /** Three marks fit the column; more tools than that are two marks and "+N" in the same room. */
  const toolTotal = $derived(excluded ? 0 : Math.max(toolCount, tools.length));
  const shownTools = $derived(excluded ? [] : tools.slice(0, toolTotal > 3 ? 2 : 3));
  const moreTools = $derived(toolTotal - shownTools.length);
  const toolsTitle = $derived(
    excluded
      ? ''
      : [
          ...tools.map((tool) => `${tool.name} ${Math.round(tool.share * 100)}%`),
          ...(toolTotal > tools.length ? [`+${toolTotal - tools.length}`] : []),
        ].join(' · '),
  );
  const shareText = $derived(
    tokenShare != null && tokenShare > 0
      ? t('占 {n}', { n: `${tokenShare >= 0.995 ? 100 : tokenShare < 0.01 ? '<1' : Math.round(tokenShare * 100)}%` })
      : '',
  );

  const pillKind = $derived<'working' | 'online' | 'offline'>(
    !device.online ? 'offline' : working ? 'working' : 'online',
  );
  const pillText = $derived(
    pillKind === 'working' ? t('工作中') : pillKind === 'online' ? t('在线') : t('离线'),
  );

  const detailText = $derived.by(() => {
    if (!device.online) {
      if (stale) return '';
      if (rangeStats?.replacedBy) return t('已重装，记录在「{name}」里', { name: rangeStats.replacedBy });
      const seen = formatRowOfflineTime(device.lastSeen, now, language.current);
      return seen ? t('上次在线 {time}', { time: seen }) : '';
    }
    if (mode === 'live' && device.live === 'starting') return t('正在连线…');
    return working ? workingDetail(device, t) : '';
  });

  const unavailableText = $derived(
    mode === 'live' && device.online && (device.live === 'unsupported' || device.live === 'off')
      ? liveUnavailableReason(device, liveInterval, t)
      : '',
  );

  const neverUploaded = $derived(device.lastUsage <= 0);
  const hasRangeData = $derived(!neverUploaded && rangeStats != null && rangeStats.fresh !== false);
  const excludedTitle = $derived(
    rangeStats?.replacedBy
      ? t('这台电脑重装过，记录算在「{name}」里，这一行不再计入', { name: rangeStats.replacedBy })
      : neverUploaded
        ? t('这台设备还没上传过用量')
        : !hasRangeData
          ? t('这台设备的数据过期，未计入')
          : undefined,
  );
  const costText = $derived(
    hasRangeData
      ? rangeStats?.costUsd != null
        ? money(rangeStats.costUsd)
        : (rangeStats?.tokens ?? 0) === 0 && (rangeStats?.requests ?? 0) === 0
          ? money(0)
          : '—'
      : '—',
  );
  const tokensText = $derived(hasRangeData ? tokens(rangeStats?.tokens ?? 0) : '—');
  const requestsText = $derived(hasRangeData ? (rangeStats?.requests ?? 0).toLocaleString('en-US') : '—');

  const mobileMetaLine = $derived(
    mode === 'home'
      ? [detailText, unavailableText].filter(Boolean).join(' · ') || [plat, versionText].filter(Boolean).join(' · ')
      : [plat, detailText, unavailableText].filter(Boolean).join(' · '),
  );

  /** On a phone the line under the name is the system and the version when nothing else is said: the version marked
   *  as on a computer's row when it is older than another device's. */
  const metaVersion = $derived(mode === 'home' && !detailText && !unavailableText && !!versionText);

  const statusSummary = $derived([pillText, detailText, unavailableText].filter(Boolean).join(' · '));
  const ariaLabel = $derived(
    mode === 'home' && !single
      ? t('{name}，{status}，{range} {cost}，{tokens}', {
          name: displayName,
          status: statusSummary,
          range: rangeLabel || t('今天'),
          cost: costText,
          tokens: hasRangeData ? t('{n} Token', { n: tokensText }) : '—',
        })
      : t('{name}，{status}', { name: displayName, status: statusSummary }),
  );

  function handleClick(event: MouseEvent) {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault();
    onselect?.(device.id);
  }
</script>

{#snippet mobileMeta()}
  {#if metaVersion}{plat}{#if plat}{' · '}{/if}<span class="ver" class:older title={olderTitle}>{versionText}</span>{:else}{mobileMetaLine}{/if}
{/snippet}

{#snippet mark(tool: { name: string; image?: string; template?: boolean; symbol?: string }, size: number)}
  {#if tool.image || tool.symbol}
    <Glyph image={tool.image} template={tool.template} symbol={tool.symbol} {size} tint="var(--ink)" />
  {:else}
    <span class="tool-initial" style:font-size="{size - 4}px">{[...tool.name][0] ?? '·'}</span>
  {/if}
{/snippet}

<a
  {href}
  class="device-row"
  class:home={mode === 'home'}
  class:live={mode === 'live'}
  class:compact
  class:offline={!device.online}
  class:working={working && !stale}
  aria-label={ariaLabel}
  onclick={handleClick}
>
  {#if compact}
    <span class="mob-top">
      <span class="mob-ident">
        <i class="dot" class:on={device.online && !stale} class:working={working && !stale} aria-hidden="true"></i>
        <strong class="dev-name" title={displayName}>{displayName}</strong>
        <span
          class="status-pill"
          class:working={pillKind === 'working' && !stale}
          class:online={pillKind === 'online' && !stale}
          class:offline={pillKind === 'offline' || stale}
        >{pillText}</span>
      </span>
      <span class="mob-end">
        {#if mode === 'home'}
          {#if shownTools.length}
            <span class="tool-marks" title={toolsTitle}>
              {#each shownTools as tool (tool.id)}
                <span class="tool-mark">{@render mark(tool, 13)}</span>
              {/each}
              {#if moreTools > 0}<span class="tool-more">+{moreTools}</span>{/if}
            </span>
          {/if}
        {:else if liveReady && liveRate !== null}
          <span class="mob-live-rate num"><b>{rateText(liveRate)}</b>{' '}<span class="unit">Token/s</span></span>
        {:else}
          <span class="muted num">—</span>
        {/if}
        <span class="go" aria-hidden="true">›</span>
      </span>
    </span>
    {#if mode === 'home' && single}
      {#if mobileMetaLine}
        <span class="mob-sub">
          <span class="mob-left" title={mobileMetaLine}>{@render mobileMeta()}</span>
        </span>
      {/if}
    {:else}
      <span class="mob-sub">
        <span class="mob-left" title={mobileMetaLine}>{@render mobileMeta()}</span>
        {#if mode === 'home'}
          <span class="mob-right num">
            <span class="mob-range-tag" class:reading>{rangeLabel || t('今天')}</span>
            <span class="mob-cost" class:reading class:muted={!hasRangeData} title={excludedTitle}>{costText}</span>
            <span class="sep" aria-hidden="true">·</span>
            <span class="mob-tokens" class:reading class:muted={!hasRangeData} title={excludedTitle}>{tokensText}</span>
          </span>
        {:else if liveReady && sharePct > 0}
          <span class="mini-bar mob-bar" aria-hidden="true"><i style:width="{Math.max(8, sharePct)}%"></i></span>
        {/if}
      </span>
    {/if}
  {:else}
    <span class="col-device">
      <span class="dev-head">
        <i class="dot" class:on={device.online && !stale} class:working={working && !stale} aria-hidden="true"></i>
        <strong class="dev-name" title={displayName}>{displayName}</strong>
      </span>
      {#if mode === 'home' && (plat || versionText)}
        <span class="dev-meta" title={[plat, versionText].filter(Boolean).join(' · ')}>{plat}{#if plat && versionText}{' · '}{/if}{#if versionText}<span class="ver" class:older title={olderTitle}>{versionText}</span>{/if}</span>
      {:else if plat}
        <span class="dev-meta" title={plat}>{plat}</span>
      {/if}
    </span>

    <span class="col-status">
      <span
        class="status-pill"
        class:working={pillKind === 'working' && !stale}
        class:online={pillKind === 'online' && !stale}
        class:offline={pillKind === 'offline' || stale}
      >{pillText}</span>
      {#if detailText}<span class="status-detail" title={detailText}>{detailText}</span>{/if}
      {#if unavailableText}<span class="status-reason" title={unavailableText}>{unavailableText}</span>{/if}
    </span>

    {#if mode === 'home'}
      <span class="col-tools" class:reading title={toolsTitle || excludedTitle}>
        {#if shownTools.length}
          {#each shownTools as tool (tool.id)}
            <span class="tool-mark">{@render mark(tool, 15)}</span>
          {/each}
          {#if moreTools > 0}<span class="tool-more">+{moreTools}</span>{/if}
        {:else}
          <span class="muted">—</span>
        {/if}
      </span>
      <span class="col-cost num" class:reading class:muted={!hasRangeData} title={excludedTitle}>{costText}</span>
      <span class="col-tokens num" class:reading class:muted={!hasRangeData} title={excludedTitle}>
        <span class="tok-val">{tokensText}</span>
        {#if hasRangeData && shareText}<span class="token-share">{shareText}</span>{/if}
      </span>
      <span class="col-req num" class:reading class:muted={!hasRangeData} title={excludedTitle}>{requestsText}</span>
      <span class="col-spark">
        {#if todayHours.length && !excluded}
          <HubSpark hours={todayHours} label={t('今天每小时的 Token 用量')} />
        {:else}
          <span class="muted">—</span>
        {/if}
      </span>
    {:else}
      <span class="col-live-rate num">
        {#if liveReady && liveRate !== null}
          <span class="live-rate-text"><b class="rate-val">{rateText(liveRate)}</b>{' '}<span class="unit">Token/s</span></span>
          {#if sharePct > 0}
            <span class="mini-bar" aria-hidden="true"><i style:width="{Math.max(8, sharePct)}%"></i></span>
          {/if}
        {:else}
          <span class="muted">—</span>
        {/if}
      </span>
    {/if}

    <span class="col-go go" aria-hidden="true">›</span>
  {/if}
</a>

<style>
  .device-row {
    display: grid;
    grid-template-columns: var(--fleet-cols);
    align-items: center;
    column-gap: var(--fleet-gap, 14px);
    width: 100%;
    box-sizing: border-box;
    padding: 12px var(--fleet-px, 16px);
    color: var(--ink);
    text-decoration: none;
    text-align: left;
    cursor: pointer;
    transition: background-color 0.18s ease, box-shadow 0.18s ease;
  }
  .device-row:not(.compact) {
    border-top: 1px solid var(--line-faint);
  }
  .device-row:not(.compact):first-child {
    border-top: none;
  }
  .device-row.working {
    background: color-mix(in srgb, var(--star) 9%, transparent);
  }
  .device-row:hover {
    background: var(--glass-strong);
  }
  .device-row.working:hover {
    background: color-mix(in srgb, var(--star) 14%, transparent);
  }
  .device-row:focus-visible {
    outline: 2px solid var(--star);
    outline-offset: -2px;
  }
  .device-row.offline {
    opacity: 0.78;
  }

  /* Mobile standalone card (< 640px) */
  .device-row.compact {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    padding: 12px 13px;
    border-radius: 18px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .device-row.compact.working {
    background: color-mix(in srgb, var(--star) 11%, var(--glass));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 38%, var(--glass-edge)), var(--lift);
  }
  .device-row.compact:hover {
    background: var(--glass-strong);
    box-shadow: inset 0 0 0 0.5px var(--line), var(--lift);
  }
  .device-row.compact:focus-visible {
    outline-offset: 2px;
  }

  /* Shared identity & status primitives */
  .col-device {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .dev-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .dot {
    width: 7px;
    height: 7px;
    flex: none;
    border-radius: 50%;
    background: var(--ink-3);
  }
  .dot.on {
    background: var(--good);
    box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent);
  }
  .dot.working {
    animation: pulse 2s ease-in-out infinite;
  }
  @keyframes pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 65%, transparent); }
    50% { box-shadow: 0 0 0 5px transparent; }
  }
  .dev-name {
    display: block;
    min-width: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.01em;
    color: var(--ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .dev-meta {
    display: block;
    padding-left: 15px;
    min-width: 0;
    font-size: 11.5px;
    line-height: 1.3;
    color: var(--ink-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .col-status {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .status-pill {
    flex: none;
    display: inline-flex;
    align-items: center;
    padding: 2px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    line-height: 1.35;
    white-space: nowrap;
    color: var(--ink-2);
    background: color-mix(in srgb, var(--ink) 8%, transparent);
  }
  .status-pill.working {
    color: var(--star);
    background: color-mix(in srgb, var(--star) 18%, transparent);
  }
  .status-pill.online {
    color: var(--good);
    background: color-mix(in srgb, var(--good) 15%, transparent);
  }
  .status-detail {
    display: block;
    min-width: 0;
    flex: 0 1 auto;
    font-size: 12.5px;
    line-height: 1.35;
    color: var(--ink-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .status-reason {
    display: block;
    min-width: 0;
    flex: 0 1 auto;
    font-size: 11.5px;
    line-height: 1.35;
    color: var(--ink-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .device-row.working .status-detail {
    color: var(--ink);
  }

  /* Numeric & chart columns: on the overview each sits in the middle under its heading. */
  .col-cost, .col-tokens, .col-req {
    text-align: center;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .col-live-rate {
    text-align: right;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .col-tokens {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
  }
  .token-share {
    font: 500 11px/1.2 var(--text-face);
    color: var(--ink-3);
  }
  .col-tools {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-width: 0;
    overflow: hidden;
    transition: opacity 0.35s;
  }
  .tool-mark {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    border-radius: 7px;
    background: color-mix(in srgb, var(--ink) 7%, transparent);
  }
  .tool-more {
    flex: none;
    font: 600 11px/1 var(--rounded);
    color: var(--ink-3);
  }
  /* A tool without a logo here (one only a device left out of the totals used): its first letter. */
  .tool-initial {
    font-family: var(--rounded);
    font-weight: 600;
    line-height: 1;
    color: var(--ink-2);
    text-transform: uppercase;
  }
  .tool-marks {
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }
  .tool-marks .tool-mark {
    width: 19px;
    height: 19px;
    border-radius: 6px;
  }
  .ver.older {
    color: var(--orange);
  }
  .rate-val {
    font: 600 13.5px/1.2 var(--rounded);
    color: var(--ink);
  }
  .device-row.working .rate-val {
    color: var(--star);
  }
  .unit {
    font-size: 11px;
    font-weight: 500;
    color: var(--ink-2);
  }
  .col-cost, .col-tokens, .col-req, .mob-cost, .mob-tokens {
    transition: opacity 0.35s;
  }
  .col-tools.reading { opacity: 0.45; }
  .reading { opacity: 0.45; }
  .col-cost {
    font: 600 14.5px/1.2 var(--rounded);
    color: var(--ink);
  }
  .col-tokens {
    font: 600 13.5px/1.2 var(--rounded);
    color: var(--ink);
  }
  .col-req {
    font: 500 13px/1.2 var(--rounded);
    color: var(--ink-2);
  }
  .muted {
    color: var(--ink-3);
    font-weight: 500;
  }

  .col-spark {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 0;
  }

  /* Live mode rate + mini share bar */
  .col-live-rate {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
  }
  .live-rate-text {
    white-space: nowrap;
  }
  .mini-bar {
    display: block;
    width: 72px;
    height: 3px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--ink) 12%, transparent);
    overflow: hidden;
  }
  .mini-bar i {
    display: block;
    height: 100%;
    border-radius: 99px;
    background: var(--star);
  }

  .go {
    color: var(--ink-3);
    font-size: 19px;
    line-height: 1;
    text-align: right;
    transition: color 0.18s ease;
  }
  .device-row:hover .go {
    color: var(--ink);
  }

  /* Mobile 2-row card internals */
  .mob-top, .mob-sub {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    min-width: 0;
  }
  .mob-ident {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    flex: 1 1 auto;
  }
  .mob-end {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }
  .mob-cost {
    font: 600 12.5px/1.2 var(--rounded);
    color: var(--ink);
    white-space: nowrap;
  }
  .mob-range-tag {
    font-size: 11px;
    font-weight: 500;
    font-family: var(--text-face);
    color: var(--ink-3);
    transition: opacity 0.35s;
  }
  .mob-live-rate {
    font-size: 13px;
    white-space: nowrap;
  }
  .mob-live-rate b {
    font: 600 13.5px/1.2 var(--rounded);
    color: var(--ink);
  }
  .device-row.working .mob-live-rate b {
    color: var(--star);
  }
  .mob-left {
    display: block;
    min-width: 0;
    flex: 1 1 auto;
    padding-left: 14px;
    font-size: 11.5px;
    line-height: 1.35;
    color: var(--ink-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .mob-right {
    display: inline-flex;
    align-items: baseline;
    gap: 5px;
    flex: none;
    font-size: 12px;
    font-weight: 600;
    font-family: var(--rounded);
    color: var(--ink-2);
    white-space: nowrap;
  }
  .mob-right .sep {
    opacity: 0.45;
  }
  .mob-bar {
    flex: none;
    width: 56px;
  }

  /* Medium tablet container: drop 请求 and 今天每小时 */
  @container hub-fleet (max-width: 879px) {
    .device-row.home:not(.compact) .col-req,
    .device-row.home:not(.compact) .col-spark {
      display: none;
    }
  }
</style>
