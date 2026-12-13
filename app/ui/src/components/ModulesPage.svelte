<script module lang="ts">
  /** The grid's height with nothing searched, kept across its reopening (back from a setting a search led to). */
  let fullHeight = 0;
</script>

<script lang="ts">
  // Settings are one navigation row. Modules keep their three columns and the order
  // they had on opening, so checking one never moves a different one under the pointer.
  import { entryKey, isModule } from '../lib/detail';
  import { reads, t } from '../lib/i18n.svelte';
  import { composing } from '../lib/ui.svelte';
  import type { NetworkLocation } from '../lib/phone.svelte';
  import type { Entry } from '../lib/types';
  import GridCell from './GridCell.svelte';
  import HintButton from './HintButton.svelte';
  import Icon from './Icon.svelte';
  import Scroller from './Scroller.svelte';

  let { entries, leading, fromHome, scrollTop = $bindable(0), query = $bindable(''), onback, ondone, onaction, onopen, onnetwork, onheight }: {
    entries: Entry[]; leading: Set<string>; fromHome: boolean; scrollTop?: number; query?: string;
    onnetwork: (target: NetworkLocation) => void;
    onback: () => void; ondone: () => void; onaction: (action: string[]) => void; onopen: (e: Entry, expand?: Entry) => void; onheight: (height: number) => void;
  } = $props();

  const INNER = 572, SPACING = 4;
  let field: HTMLInputElement;
  const normalize = (s: string) => s.normalize('NFKC').toLowerCase().replace(/\s+/g, '');
  const term = $derived(normalize(query));
  const sections = $derived.by(() => {
    const out: { title: string | null; cells: Entry[] }[] = [];
    let current: { title: string | null; cells: Entry[] } = { title: null, cells: [] };
    const close = () => {
      if (current.cells.length) {
        const first = (e: Entry) => isModule(e) && leading.has(entryKey(e));
        current.cells = [...current.cells.filter(first), ...current.cells.filter((e) => !first(e))];
        out.push(current);
      }
      current = { title: null, cells: [] };
    };
    for (const e of entries) {
      if (e.separator) close();
      else if (e.section) { close(); current.title = e.label; }
      else current.cells.push(e);
    }
    close();
    return out;
  });
  // Only search names and the built-in settings labels. Never inspect account values,
  // paths, or the configuration pages of individual providers.
  type Match = { entry: Entry; expand?: Entry; trail?: string[]; network?: NetworkLocation };
  const matchesText = (text: string) => normalize(text).includes(term);
  function networkMatch(): Match | undefined {
    const entry = { label: t('网络访问'), symbol: 'network', children: [] };
    if (matchesText(entry.label)) return { entry, network: {} };
    const single = t('单设备'), multi = t('多设备');
    const destinations: [string[], NetworkLocation][] = [
      [[single], { scope: 'single' }],
      [[single, t('同一网络 / 反代')], { scope: 'single', reach: 'local' }],
      [[single, t('任何网络')], { scope: 'single', reach: 'public' }],
      [[multi], { scope: 'multi' }],
      [[multi, 'Starmeter Hub'], { scope: 'multi' }],
      [[multi, t('WebDAV 同步')], { scope: 'multi', expand: 'configure-webdav' }],
      [[multi, t('同步文件夹')], { scope: 'multi', expand: 'choose-sync-folder' }],
      [[multi, t('本机名称')], { scope: 'multi' }],
    ];
    const target = destinations.find(([trail]) => matchesText(trail[trail.length - 1]));
    if (target) return { entry, trail: target[0], network: target[1] };
  }
  const visible = $derived.by(() => sections.flatMap(({ title, cells }) => {
    const settings = reads(title, '设置');
    const columns = settings ? (term ? 1 : cells.length) : 3;
    const matches = cells.flatMap<Match>((entry) => {
      if (!term || matchesText(entry.label) || matchesText(title ?? '')) return [{ entry }];
      if (!settings) return [];
      for (const row of entry.children) {
        if (row.section || row.separator) continue;
        if (matchesText(row.label)) return [{ entry, expand: row, trail: [row.label] }];
        const option = row.children.find(child => child.action && matchesText(child.label));
        if (option) return [{ entry, expand: row, trail: [row.label, option.label] }];
      }
      return [];
    });
    const network = settings && term && networkMatch();
    if (network) matches.push(network);
    const lines = Array.from({ length: Math.ceil(matches.length / columns) }, (_, i) => matches.slice(i * columns, (i + 1) * columns));
    return matches.length ? [{ title, settings, columns, lines }] : [];
  }));
  const only = $derived(visible.length === 1 && visible[0].lines.length === 1 && visible[0].lines[0].length === 1
    ? visible[0].lines[0][0] : undefined);
  function navigate(match: Match) {
    if (match.network) onnetwork(match.network);
    else if (match.entry.children.length) onopen(match.entry, match.expand);
  }
  function clear() {
    query = '';
    scrollTop = 0;
    field.focus();
  }
  function keydown(event: KeyboardEvent) {
    if (composing(event)) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
      event.preventDefault();
      scrollTop = 0;
      field.focus();
      field.select();
    }
  }
  function searchKey(event: KeyboardEvent) {
    if (composing(event)) return;
    if (event.key === 'Escape' && query) {
      event.preventDefault();
      event.stopPropagation();
      clear();
    } else if (event.key === 'Enter' && term && only) {
      // Enter only navigates. It must never toggle a module or run an action.
      navigate(only);
    }
  }
  // While a search narrows the grid the panel keeps its height, so it doesn't shrink and grow with each letter typed
  // (用户：都修); cleared, it fits the grid again.
  function reportHeight(height: number) {
    if (!term) fullHeight = height;
    onheight((term ? Math.max(height, fullHeight) : height) + 16);
  }
  const enabled = $derived(entries.filter((e) => isModule(e) && e.checked === true).length);
  // The header keeps the cells' columns: the back arrow centred on the checkboxes' (8pt in, 13pt wide), the title and
  // its count on the icons' (29pt in); opened alone, with no way back, the title takes the checkboxes' column.
  const lead = $derived(fromHome ? 29 : 8);
</script>

<svelte:window onkeydown={keydown} />
<div class="modules">
  <Scroller bind:scrollTop onswipeback={fromHome ? onback : undefined} onheight={reportHeight}>
    <div class="content">
      {#if fromHome}<span class="back"><HintButton icon="chevron.left" size={17} hint={t('返回')} label={t('返回')} onclick={onback} /></span>{/if}
      <h2 class="heading" style:left="{lead}px">{t('主页模块')}</h2>
      <span class="count" style:left="{lead}px">{t('已启用 {n} 项', { n: enabled })}</span>
      <div class="search" class:standalone={!fromHome}>
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <circle cx="6.5" cy="6.5" r="4.6" /><path d="M10 10l4 4" stroke-linecap="round" />
        </svg>
        <input type="search" bind:this={field} bind:value={query} aria-label={t('搜索模块和设置')}
          placeholder={t('搜索模块和设置')} spellcheck="false" autocomplete="off" oninput={() => scrollTop = 0} onkeydown={searchKey} />
        {#if query}<button aria-label={t('清空搜索')} onclick={clear}><Icon name="xmark.circle" size={16} /></button>{/if}
      </div>
      {#if !fromHome}<button class="done pressable" onclick={ondone}>{t('完成')}</button>{/if}
      <div class="grid">
        {#each visible as section, s (s)}
          {@const cellWidth = Math.floor((INNER - SPACING * (section.columns - 1)) / section.columns)}
          {#if section.title}<div class="section">{section.title}</div>{/if}
          {#each section.lines as line, r (r)}
            {@const height = line.some(({ entry }) => entry.detail !== undefined) ? 44 : 32}
            <div class="line" style:height="{height}px">
              {#each line as match (entryKey(match.entry))}
                {@const entry = match.entry}
                {#if section.settings && term}
                  <button class="cell result" aria-label={[entry.label, ...(match.trail ?? [])].join(' › ')} onclick={() => navigate(match)}>
                    <Icon name={entry.symbol ?? 'gearshape'} size={16} />
                    <span>{entry.label}</span>
                    {#each match.trail ?? [] as part, i (i)}
                      <span class="step" aria-hidden="true">›</span><span>{part}</span>
                    {/each}
                    <span class="end" aria-hidden="true">›</span>
                  </button>
                {:else}
                  <GridCell {entry} settings={section.settings} {cellWidth} {height}
                    ontoggle={() => entry.action && onaction(entry.action)} onopen={() => navigate(match)} />
                {/if}
              {/each}
            </div>
          {/each}
          <div class="gap"></div>
        {:else}
          <div class="empty" role="status">{t('没有匹配的模块或设置')}</div>
        {/each}
      </div>
    </div>
  </Scroller>
</div>

<style>
  .modules {
    position: absolute;
    inset: 8px;
    display: flex;
  }
  .content {
    position: relative;
    width: 572px;
    padding-top: 49px;
  }
  .back { position: absolute; left: -0.5px; top: 7.5px; }
  .heading {
    position: absolute;
    top: 7px;
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 20px;
  }
  .count {
    position: absolute;
    top: 29px;
    font-size: 10px;
    color: var(--secondary);
    line-height: 15px;
  }
  .done {
    position: absolute;
    right: 12px;
    top: 10px;
    height: 20px;
    padding: 0 12px;
    border-radius: 6px;
    background: var(--control);
    box-shadow: 0 0 0 0.5px var(--control-rim), 0 0.5px 1.5px rgba(0, 0, 0, 0.08);
    font-size: 11px;
  }
  .section {
    height: 34px;
    box-sizing: border-box;
    padding: 12px 8px 0;
    font-size: 12.5px;
    font-weight: 600;
    line-height: 17px;
  }
  .line {
    display: flex;
    gap: 4px;
  }
  .gap { height: 6px; }
  .result {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 0 12px 0 29px;
    margin-block: 1px;
    background: color-mix(in srgb, var(--label) 5%, transparent);
    border-radius: 7px;
    font-size: 12.5px;
    color: var(--secondary);
  }
  .result:hover { background: color-mix(in srgb, var(--label) 9%, transparent); }
  .result span { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .result span:nth-last-child(2) { color: var(--label); font-weight: 500; }
  .step, .end { flex: none; font-size: 16px; }
  .end { margin-left: auto; }
  .search {
    position: absolute;
    top: 10px;
    right: 8px;
    display: flex;
    align-items: center;
    gap: 6px;
    width: 204px;
    height: 27px;
    padding: 0 7px 0 9px;
    border-radius: 8px;
    background: color-mix(in srgb, var(--label) 6%, transparent);
    color: var(--secondary);
  }
  .search.standalone { right: 100px; }
  .search:focus-within { box-shadow: 0 0 0 1.5px var(--accent); }
  .search input {
    flex: 1;
    min-width: 0;
    padding: 0;
    height: 100%;
    appearance: none;
    outline: none;
    border: 0;
    background: none;
    color: var(--label);
    font: inherit;
    font-size: 12px;
    user-select: text;
    -webkit-user-select: text;
  }
  input::-webkit-search-cancel-button { display: none; }
  input::placeholder { color: var(--secondary); }
  .search button { display: grid; place-items: center; width: 20px; height: 24px; }
  .empty { padding: 36px 8px; text-align: center; color: var(--secondary); font-size: 12px; }
</style>
