<script lang="ts">
  // Read-only detail drawer/sheet for a subscription, API key service, or other service clicked on 网页版 / Hub.
  // Keeps the user on the main page (no route change, no scroll loss) while exposing every sanitized detail:
  // all quota windows with reset time & linear pace, reserves, free resets, payback, named API keys, and reporting device(s).
  import { barColor, usageColor } from '../lib/colors';
  import { usageShare } from '../lib/detail';
  import { language, t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { Entry } from '../lib/types';
  import Glyph from './Glyph.svelte';

  let { entry, focusAccount = null, onclose }: { entry: Entry | null; focusAccount?: string | null; onclose: () => void } = $props();

  let closeBtn: HTMLButtonElement | undefined = $state();
  let sheetBody: HTMLDivElement | undefined = $state();
  let returnFocus: HTMLElement | null = null;

  const isOpen = $derived(!!entry);
  const entryKey = $derived(entry ? `${entry.module ?? ''}\0${entry.source?.label ?? entry.label}` : '');
  const focusKey = $derived(isOpen ? `${entryKey}\0${focusAccount ?? ''}` : '');

  // Lifecycle effect tracks only primitive `isOpen`, so 5s background status polls refreshing `entry`
  // keep the Escape listener and original `returnFocus` intact without stealing focus on each poll.
  $effect(() => {
    if (!isOpen) return;
    returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const frame = requestAnimationFrame(() => {
      closeBtn?.focus({ preventScroll: true });
    });
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onclose();
      }
    };
    document.addEventListener('keydown', onKey);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener('keydown', onKey);
      const prev = returnFocus;
      returnFocus = null;
      if (prev && prev.isConnected) prev.focus({ preventScroll: true });
    };
  });

  // Scroll-to-account effect tracks only primitive `focusKey` (`entryKey + focusAccount`), so target positioning
  // runs once when opening the drawer or switching to a new target account and preserves manual scroll across polls.
  $effect(() => {
    if (!focusKey) return;
    const targetAcc = focusAccount;
    if (!targetAcc) return;
    const frame = requestAnimationFrame(() => {
      if (!sheetBody) return;
      const cards = [...sheetBody.querySelectorAll<HTMLElement>('.account-card[data-account-key]')];
      const hit = cards.find((el) => el.dataset.accountKey === targetAcc);
      if (hit) {
        const bodyRect = sheetBody.getBoundingClientRect();
        const hitRect = hit.getBoundingClientRect();
        sheetBody.scrollTop = Math.max(0, sheetBody.scrollTop + (hitRect.top - bodyRect.top) - 12);
      }
    });
    return () => cancelAnimationFrame(frame);
  });

  function isReadOnlyRow(row: Entry): boolean {
    if (row.separator || !row.label) return false;
    if (row.href) return false;
    if (row.action) {
      // On single-machine 网页版, `entries` still carries panel action rows; keep only read-only status/freshness.
      const src = row.source?.label ?? row.label;
      if (src === '测试 Key' && row.value && row.value !== '未测试' && row.value !== 'Not tested') return true;
      if (/^(更新于|上次更新|刚刚更新|Updated)/.test(src)) return true;
      return false;
    }
    return true;
  }

  function cleanRows(rows: Entry[] | undefined): Entry[] {
    if (!rows?.length) return [];
    return rows.filter(isReadOnlyRow).map((row) => {
      const src = row.source?.label ?? row.label;
      const label = row.action && src === '测试 Key' ? t('Key 状态') : row.label;
      return { ...row, label, children: cleanRows(row.children) };
    });
  }

  function gaugeLines(bars: NonNullable<Entry['gauges']> | undefined) {
    if (!bars?.length) return [];
    const count = Math.max(...bars.map((bar) => Math.floor(bar.place / 2))) + 1;
    return Array.from({ length: count }, (_, line) => {
      const meters = [0, 1].map((column) => bars.find((bar) => bar.place === line * 2 + column));
      const named = meters.find((bar) => bar?.group);
      return { group: named?.group, marks: named?.marks ?? [], meters };
    });
  }

  function formatExactTime(ts: number | undefined): string | null {
    if (!ts || ts <= 0) return null;
    return new Date(ts * 1000).toLocaleString(language.current, {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
  }

  const rows = $derived(entry ? cleanRows(entry.children) : []);
  const accounts = $derived(entry?.accounts && entry.accounts.length >= 2 ? entry.accounts : null);
  const tint = $derived(panel.dark ? 'rgb(230,230,240)' : 'rgb(30,40,80)');
  const shareVal = $derived(entry ? usageShare(entry) : null);
  const updatedExact = $derived(entry?.asOf ? formatExactTime(entry.asOf) : null);
</script>

{#if entry}
  <div
    class="sheet-backdrop"
    role="presentation"
    onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}
  >
    <div class="sheet" role="dialog" aria-modal="true" aria-labelledby="stage-detail-title">
      <header class="sheet-head">
        <div class="sheet-brand">
          <span class="sheet-icon">
            <Glyph image={entry.image} template={entry.template} symbol={entry.symbol} size={20} {tint} />
          </span>
          <div class="sheet-titles">
            <h2 id="stage-detail-title">{entry.label}</h2>
            {#if entry.value}
              <p class="sheet-value num" style:color={usageColor(entry.usageLevel) === 'var(--label)' ? 'var(--ink)' : usageColor(entry.usageLevel) ?? 'var(--ink)'}>
                {entry.value}
              </p>
            {/if}
          </div>
        </div>
        <button
          type="button"
          class="sheet-close"
          bind:this={closeBtn}
          aria-label={t('关闭')}
          onclick={onclose}
        >×</button>
      </header>

      <div class="sheet-body" bind:this={sheetBody}>
        {#if entry.reportedBy?.length || updatedExact || entry.detail || accounts}
          <div class="sheet-meta">
            {#if accounts}
              <span class="meta-chip">{t('{n} 个账号', { n: accounts.length })}</span>
            {/if}
            {#if entry.detail}
              <span class="meta-chip">{entry.detail}</span>
            {/if}
            {#if entry.reportedBy?.length}
              <span class="meta-chip">{t('上报设备')} · {entry.reportedBy.join(language.current === 'en' ? ', ' : '、')}</span>
            {/if}
            {#if updatedExact}
              <span class="meta-chip num">{t('更新于')} {updatedExact}</span>
            {/if}
          </div>
        {/if}

        {#if accounts}
          <section class="sheet-section">
            <h3>{t('账号明细')}</h3>
            <div class="account-cards">
              {#each accounts as acc, ai (acc.fingerprint || acc.label + ai)}
                {@const accRows = cleanRows(acc.children)}
                {@const accUpdated = formatExactTime(acc.asOf)}
                {@const accKey = acc.fingerprint || acc.label}
                <div class="account-card" class:stale={acc.switched} class:focused={!!focusAccount && focusAccount === accKey} data-account-key={accKey}>
                  <div class="account-head">
                    <span class="account-name">
                      {acc.label}
                      {#if acc.switched}<span class="account-tag">{t('已切换')}</span>{/if}
                    </span>
                    {#if acc.value}
                      <span class="account-val num" style:color={usageColor(acc.usageLevel) === 'var(--label)' ? 'var(--ink)' : usageColor(acc.usageLevel) ?? 'var(--ink)'}>
                        {acc.value}
                      </span>
                    {/if}
                  </div>
                  {#if acc.reportedBy?.length || accUpdated}
                    <div class="account-meta">
                      {#if acc.reportedBy?.length}<span>{t('上报设备')} · {acc.reportedBy.join(language.current === 'en' ? ', ' : '、')}</span>{/if}
                      {#if accUpdated}<span class="num">{t('更新于')} {accUpdated}</span>{/if}
                    </div>
                  {/if}
                  {#if acc.gauges?.length}
                    <div class="account-gauges">
                      {#each gaugeLines(acc.gauges) as line, l (l)}
                        {#if line.group}
                          <div class="gauge-group">
                            <span>{line.group}</span>
                            {#each line.marks as mark, m (m)}
                              <Glyph image={mark.image} template={mark.template} size={11} {tint} />
                            {/each}
                          </div>
                        {/if}
                        <div class="gauge-grid">
                          {#each line.meters as g, k (k)}
                            {#if g}
                              <div class="gauge-item">
                                <div class="gauge-row">
                                  <span class="gauge-label">{g.label}</span>
                                  <span class="gauge-pct num" style:color={usageColor(g.level) === 'var(--label)' ? 'var(--ink)' : usageColor(g.level) ?? 'var(--ink)'}>{g.used}%</span>
                                </div>
                                <span class="gauge-bar">
                                  <span class="gauge-fill" style:width="{Math.max(2, g.used)}%" style:background={barColor(g.level, panel.dark)}></span>
                                </span>
                              </div>
                            {/if}
                          {/each}
                        </div>
                      {/each}
                    </div>
                  {:else if acc.percent !== undefined}
                    <div class="gauge-item">
                      <span class="gauge-bar">
                        <span class="gauge-fill" style:width="{Math.max(2, Math.round(acc.percent))}%" style:background={barColor(acc.shareLevel ?? acc.usageLevel, panel.dark)}></span>
                      </span>
                    </div>
                  {/if}
                  {#if accRows.length}
                    <div class="sub-rows">
                      {#each accRows as sub, j (j)}
                        <div class="sub-row">
                          <div class="detail-left">
                            <span class="sub-label">{sub.label}</span>
                            {#if sub.detail}
                              <span class="detail-sub">{sub.detail}</span>
                            {/if}
                          </div>
                          {#if sub.value}
                            <span class="sub-val num" style:color={usageColor(sub.usageLevel) === 'var(--label)' ? 'var(--ink-2)' : usageColor(sub.usageLevel) ?? 'var(--ink-2)'}>
                              {sub.value}
                            </span>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          </section>
        {:else}
          {#if entry.gauges?.length}
            <section class="sheet-section">
              <h3>{t('额度窗口')}</h3>
              <div class="sheet-gauges">
                {#each gaugeLines(entry.gauges) as line, l (l)}
                  {#if line.group}
                    <div class="gauge-group">
                      <span>{line.group}</span>
                      {#each line.marks as mark, m (m)}
                        <Glyph image={mark.image} template={mark.template} size={11} {tint} />
                      {/each}
                    </div>
                  {/if}
                  <div class="gauge-grid">
                    {#each line.meters as g, k (k)}
                      {#if g}
                        <div class="gauge-item">
                          <div class="gauge-row">
                            <span class="gauge-label">{g.label}</span>
                            <span class="gauge-pct num" style:color={usageColor(g.level) === 'var(--label)' ? 'var(--ink)' : usageColor(g.level) ?? 'var(--ink)'}>{g.used}%</span>
                          </div>
                          <span class="gauge-bar">
                            <span class="gauge-fill" style:width="{Math.max(2, g.used)}%" style:background={barColor(g.level, panel.dark)}></span>
                          </span>
                        </div>
                      {/if}
                    {/each}
                  </div>
                {/each}
              </div>
            </section>
          {:else if shareVal !== null}
            <section class="sheet-section">
              <h3>{t('当前进度')}</h3>
              <div class="gauge-item">
                <span class="gauge-bar">
                  <span class="gauge-fill" style:width="{Math.max(2, Math.round(shareVal * 100))}%" style:background={barColor(entry.shareLevel ?? entry.usageLevel, panel.dark)}></span>
                </span>
              </div>
            </section>
          {/if}

          {#if rows.length}
            <section class="sheet-section">
              <h3>{entry.category === 'api' ? t('Key 明细') : t('详细信息')}</h3>
              <div class="detail-list">
                {#each rows as row, i (i)}
                  <div class="detail-group" class:nested={row.children.length > 0}>
                    <div class="detail-row">
                      <div class="detail-left">
                        <span class="detail-label">{row.label}</span>
                        {#if row.detail}
                          <span class="detail-sub">{row.detail}</span>
                        {/if}
                        {#if row.reportedBy?.length}
                          <span class="detail-origin">{t('上报设备')} · {row.reportedBy.join(language.current === 'en' ? ', ' : '、')}</span>
                        {/if}
                      </div>
                      {#if row.value}
                        <span class="detail-val num" style:color={usageColor(row.usageLevel) === 'var(--label)' ? 'var(--ink)' : usageColor(row.usageLevel) ?? 'var(--ink)'}>
                          {row.value}
                        </span>
                      {/if}
                    </div>
                    {#if row.children.length}
                      <div class="sub-rows">
                        {#each row.children as sub, j (j)}
                          <div class="sub-row">
                            <div class="detail-left">
                              <span class="sub-label">{sub.label}</span>
                              {#if sub.detail}
                                <span class="detail-sub">{sub.detail}</span>
                              {/if}
                            </div>
                            {#if sub.value}
                              <span class="sub-val num" style:color={usageColor(sub.usageLevel) === 'var(--label)' ? 'var(--ink-2)' : usageColor(sub.usageLevel) ?? 'var(--ink-2)'}>
                                {sub.value}
                              </span>
                            {/if}
                          </div>
                        {/each}
                      </div>
                    {/if}
                  </div>
                {/each}
              </div>
            </section>
          {:else}
            <p class="sheet-empty">{t('暂无更多明细（升级客户端同步后将显示完整窗口与 Key 信息）')}</p>
          {/if}
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .sheet-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: flex;
    justify-content: flex-end;
    align-items: stretch;
  }
  /* The page dims under the sheet but not right under the browser's bars, which keep their colour: Safari changes them
     a beat after the page, so dimmed with it they lagged on opening and on closing (BAR-DIM-3, 用户：用方案P吧). The dim
     fades out toward the top instead, and the status bar meets an undimmed strip. A layer of its own, so the sheet is
     not faded with it. */
  .sheet-backdrop::before {
    content: '';
    position: absolute;
    inset: 0;
    background: rgba(5, 10, 28, 0.48);
    backdrop-filter: blur(6px);
    -webkit-backdrop-filter: blur(6px);
    -webkit-mask-image: var(--top-fade);
    mask-image: var(--top-fade);
    animation: fade-in 0.18s ease-out;
  }
  @keyframes fade-in { from { opacity: 0; } }
  .sheet {
    width: min(440px, 92vw);
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--sky-mid, #0e1d4c);
    color: var(--ink);
    box-shadow: -12px 0 40px rgba(0, 0, 0, 0.36), inset 1px 0 0 var(--glass-edge);
    position: relative;
    animation: slide-in-right 0.22s cubic-bezier(0.22, 1, 0.36, 1);
  }
  @keyframes slide-in-right { from { transform: translateX(28px); opacity: 0; } }
  .sheet-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 18px 20px 14px;
    border-bottom: 0.5px solid var(--glass-edge);
  }
  .sheet-brand { display: flex; align-items: center; gap: 12px; min-width: 0; }
  .sheet-icon {
    flex: none;
    width: 38px;
    height: 38px;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .sheet-titles { min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .sheet-titles h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    color: var(--ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sheet-value {
    margin: 0;
    font-family: var(--rounded);
    font-size: 14px;
    font-weight: 600;
  }
  .sheet-close {
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: 999px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 20px;
    line-height: 1;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    cursor: pointer;
    transition: background-color 0.15s, color 0.15s;
  }
  .sheet-close:hover { color: var(--ink); background: color-mix(in srgb, var(--ink) 12%, var(--glass)); }
  .sheet-body {
    flex: 1;
    overflow-y: auto;
    padding: 16px 20px 28px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .sheet-meta { display: flex; flex-wrap: wrap; gap: 6px; }
  .meta-chip {
    padding: 4px 10px;
    border-radius: 999px;
    font-size: 11.5px;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .sheet-section { display: flex; flex-direction: column; gap: 10px; }
  .sheet-section h3 {
    margin: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--ink-3);
    letter-spacing: 0.02em;
  }
  .sheet-gauges {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 14px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .gauge-group { display: flex; align-items: center; gap: 5px; font-size: 11.5px; font-weight: 500; color: var(--ink-2); }
  .gauge-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px 14px; }
  .gauge-item { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .gauge-row { display: flex; justify-content: space-between; align-items: baseline; gap: 6px; font-size: 12px; }
  .gauge-label { color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .gauge-pct { flex: none; font-weight: 600; }
  .gauge-bar { height: 5px; border-radius: 3px; background: var(--line-faint); overflow: hidden; display: block; }
  .gauge-fill { display: block; height: 100%; border-radius: 3px; }
  .detail-list { display: flex; flex-direction: column; gap: 8px; }
  .detail-group {
    padding: 11px 14px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .detail-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .detail-left { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 3px; }
  .detail-label { font-size: 13px; font-weight: 550; color: var(--ink); overflow-wrap: anywhere; }
  .detail-sub { font-size: 11.5px; color: var(--ink-2); line-height: 1.4; white-space: pre-line; overflow-wrap: anywhere; }
  .detail-origin { font-size: 11px; color: var(--ink-3); }
  .detail-val { flex: none; font-size: 13px; font-weight: 600; text-align: right; white-space: nowrap; }
  .account-cards { display: flex; flex-direction: column; gap: 10px; }
  .account-card {
    padding: 12px 14px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .account-card.stale { opacity: 0.78; }
  .account-card.focused {
    box-shadow: inset 0 0 0 1.25px color-mix(in srgb, rgb(255, 102, 102) 65%, var(--glass-edge));
    background: color-mix(in srgb, rgb(255, 102, 102) 7%, var(--glass));
  }
  .account-head { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; }
  .account-name { display: inline-flex; align-items: center; gap: 6px; font-size: 13.5px; font-weight: 600; color: var(--ink); min-width: 0; }
  .account-tag {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 500;
    color: var(--ink-2);
    background: var(--line-faint);
  }
  .account-val { flex: none; font-size: 13px; font-weight: 600; white-space: nowrap; }
  .account-meta { display: flex; flex-wrap: wrap; gap: 4px 10px; font-size: 11px; color: var(--ink-3); }
  .account-gauges { display: flex; flex-direction: column; gap: 8px; }
  .sub-rows {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 8px;
    border-top: 0.5px solid var(--line-faint);
  }
  .sub-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 10px; font-size: 12px; }
  .sub-label { color: var(--ink-2); overflow-wrap: anywhere; }
  .sub-val { flex: none; font-weight: 500; text-align: right; white-space: nowrap; }
  .sheet-empty {
    margin: 0;
    padding: 16px;
    border-radius: 16px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12.5px;
    color: var(--ink-2);
    text-align: center;
    line-height: 1.5;
  }
  @media (max-width: 719px) {
    .sheet-backdrop { align-items: flex-end; justify-content: center; }
    .sheet {
      width: 100%;
      height: auto;
      max-height: 82dvh;
      border-radius: 22px 22px 0 0;
      box-shadow: 0 -10px 36px rgba(0, 0, 0, 0.34), inset 0 1px 0 var(--glass-edge);
      animation: slide-in-up 0.22s cubic-bezier(0.22, 1, 0.36, 1);
    }
    @keyframes slide-in-up { from { transform: translateY(24px); opacity: 0; } }
    .sheet-body { padding-bottom: calc(16px + env(safe-area-inset-bottom)); }
  }
</style>
