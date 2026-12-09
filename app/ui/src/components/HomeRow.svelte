<script lang="ts">
  // A homepage row: its icon or status light, the name, the figure on the right (an accent pill, a configured light, or
  // coloured by usage), a thin usage bar under the name (for a plan with more than one limit, a bar per window, named:
  // five hours on the left and the week on the right, a line per model group), a detail line, and an arrow when it
  // opens a page.
  import { onPhone } from '../lib/backend';
  import { barColor, usageColor } from '../lib/colors';
  import { actionable, configured, gauge as hasGauge, usageShare } from '../lib/detail';
  import { font, width } from '../lib/measure';
  import { panel } from '../lib/ui.svelte';
  import { t } from '../lib/i18n.svelte';
  import type { Entry } from '../lib/types';
  import Glyph from './Glyph.svelte';
  import StatusLight from './StatusLight.svelte';

  let { entry, column, rowWidth = 344, collapsible = false, open = true, ontoggle, onactivate }: {
    entry: Entry; column: number; rowWidth?: number; collapsible?: boolean; open?: boolean; ontoggle?: () => void; onactivate: (e: Entry) => void;
  } = $props();

  const marked = $derived(entry.checked !== undefined && (entry.image !== undefined || entry.symbol !== undefined));
  const left = $derived(entry.section ? 12 : column + (marked ? 20 : 0));
  const canAct = $derived(actionable(entry));
  /** With 允许折叠 on, a row with a page opens where it is, as a tool card does: a click unfolds it (its windows' resets,
   *  the extra usage, the keys…) and folds it again, and the arrow at its right is a button of its own that opens the
   *  page (用户：工具和订阅逻辑点击后逻辑不一致，一个是展开，一个是进入二级菜单). Not folding, a click opens the page. */
  /** What the page says, read in place when the row is open: the facts (a window and its reset, the extra usage, a key
   *  and its balance, a server), not its actions or plain links. A page with none (only actions) still opens on a
   *  click: unfolding would show nothing more. */
  const details = $derived(
    entry.children.filter((c) => !c.separator && !c.section && !c.action && c.label && (c.href === undefined || c.detail !== undefined)).slice(0, 8),
  );
  const foldable = $derived(collapsible && !onPhone && !entry.section && details.length > 0 && ontoggle !== undefined);
  const folded = $derived(foldable && !open);
  const facts = $derived(foldable && open ? details : []);
  /** On a phone the rows' insides stay on the computer: they read as they do there, and don't open. */
  const full = $derived(canAct || onPhone);
  const trailing = $derived(entry.children.length ? 32 : 12);
  const labelFont = $derived(entry.section ? font(10.5, 500) : full ? font(12) : font(10.5));
  const valueWidth = (value: string) => width(value, font(11, 400)) + (entry.attention ? 16 : configured(value) !== null ? 12 : 0);
  /** A value too wide for its row gives way to its shorter forms, so neither the title nor the value is cut. */
  const value = $derived.by(() => {
    if (entry.value === undefined) return undefined;
    const room = rowWidth - left - trailing - 10 - width(entry.label, labelFont);
    for (const form of [entry.value, ...(entry.fallbacks ?? [])]) if (valueWidth(form) <= room) return form;
    return entry.fallbacks?.at(-1) ?? entry.value;
  });
  /** A plan's share used, its words quiet and the figure plain (用户：字有点多……优化下布局): 本周已用 / 已用 before it
   *  (繁體 本週已用), or "used this week" / "used" after it in English. */
  const parts = $derived.by(() => {
    if (value === undefined) return null;
    const before = /^(本周已用|本週已用|已用) (.+)$/.exec(value);
    if (before) return { lead: before[1], figure: before[2], tail: '' };
    const after = /^(\d[\d.]*%) (used this week|used)(.*)$/.exec(value);
    return after ? { lead: '', figure: after[1], tail: after[2] + after[3] } : null;
  });
  const usage = $derived(usageShare(entry));
  /** The single bar's own level when the row has one apart from its value's (a used-up window on the reserve: red bar,
   *  orange value), else the row's. */
  const barLevel = $derived(entry.shareLevel ?? entry.usageLevel);
  /** Under a single bar, a window's share (本周已用 100%) reads as the paired bars' names do: the name quiet, the share
   *  plain. */
  const named = $derived.by(() => {
    if (!entry.detail || !gauge || usage === null || (entry.gauges?.length ?? 0) > 1) return null;
    const found = /^(.+) (\d[\d.]*%)$/.exec(entry.detail);
    if (found && !found[1].includes('\n')) return { label: found[1], share: found[2], first: false };
    // English puts the share first (100% used this week).
    const after = /^(\d[\d.]*%) ([^\n]+)$/.exec(entry.detail);
    return after ? { label: after[2], share: after[1], first: true } : null;
  });
  const gauge = $derived(onPhone ? usage !== null : hasGauge(entry));
  /** A plan with more than one limit: a line of bars per model group, five hours on the left and the week on the
   *  right, each named under it; Gemini 订阅's lines end with their group's logos (Gemini's; Claude's and OpenAI's).
   *  The row's figure is the tightest. */
  // A model group's line is its five hours and its week (Gemini 订阅). A plan's own three limits (Claude Max's 5 hours,
  // week and Fable) share one line, none left alone on a second under half the row (the user: 订阅那里感觉没以前好看);
  // four make two even lines.
  const across = $derived((entry.gauges ?? []).length === 3 && !(entry.gauges ?? []).some((bar) => bar.group) ? 3 : 2);
  const lines = $derived.by(() => {
    const bars = entry.gauges ?? [];
    if (bars.length < 2) return null;
    const count = Math.max(...bars.map((bar) => Math.floor(bar.place / across))) + 1;
    return Array.from({ length: count }, (_, line) => {
      const meters = Array.from({ length: across }, (_, column) => bars.find((bar) => bar.place === line * across + column));
      const named = meters.find((bar) => bar?.group);
      // The logos go at the end of the line's last name (the week's, or five hours' when it has no week).
      const last = meters.reduce((at, bar, column) => (bar ? column : at), 0);
      return { group: named?.group, marks: named?.marks, last, meters };
    });
  });
  /** Folded, a plan's windows are one line of bars like a one-limit plan's bar, a bar each, a little more room where a
   *  model group starts (Gemini 订阅); their names and shares in the row's label and on unfolding (用户：订阅这里也很丑). */
  const summary = $derived(folded && lines ? (entry.gauges ?? []).slice().sort((a, b) => a.place - b.place) : null);
  /** The windows' names and shares, as the bars show them, folded or not. */
  const barWords = $derived(
    lines ? (entry.gauges ?? []).slice().sort((a, b) => a.place - b.place).map((bar) => `${bar.group ? bar.group + ' ' : ''}${bar.label} ${bar.used}%`).join(' · ') : '',
  );
  const summaryWords = $derived(summary ? barWords : '');
  /** A row that unfolds is named for what a click does (展开 … 明细), and that name is all a screen reader says of a
   *  button: what the row shows besides its title (its figure, its windows' bars, the line under it, the facts unfolded)
   *  is said after it, as its description. */
  const describedId = $props.id();
  const described = $derived.by(() => {
    if (!foldable) return '';
    const said: (string | undefined)[] = [value, summary || (gauge && usage !== null && lines) ? barWords : ''];
    if (folded) {
      if (!lines && !gauge && entry.detail) said.push(entry.detail.split('\n')[0]);
    } else if (named) said.push(named.first ? `${named.share} ${named.label}` : `${named.label} ${named.share}`);
    else if (entry.detail) said.push(entry.detail.split('\n').join(' · '));
    for (const fact of facts) said.push([fact.label, fact.value, fact.detail].filter(Boolean).join(' '));
    return said.filter(Boolean).join(' · ');
  });
  const configuredState = $derived(configured(value));
  const labelColor = $derived(entry.action?.[0] === 'stop' ? 'var(--red)' : full || entry.usageLevel !== undefined || entry.checked === true ? 'var(--label)' : 'var(--secondary)');
  const valueColor = $derived(usageColor(entry.usageLevel) ?? (full ? 'var(--label)' : 'var(--secondary)'));
</script>

{#if entry.section}
  <div class="section" style:padding-left="{left}px">{entry.label}</div>
{:else}
  <div class="wrap" class:foldable>
  <button class="row pressable" class:detailed={entry.detail !== undefined && !folded} class:tall={full} disabled={!canAct} data-key={entry.onOpenAction?.[1]}
    style:padding-left="{left}px" style:padding-right="{trailing}px" style:--title-size={full ? '12px' : '10.5px'}
    aria-expanded={foldable ? open : undefined}
    aria-label={foldable ? t(open ? '收起 {name} 明细' : '展开 {name} 明细', { name: entry.label }) : undefined}
    aria-describedby={described ? describedId : undefined}
    onclick={() => (foldable ? ontoggle?.() : onactivate(entry))}>
    {#if entry.checked !== undefined}
      <span class="box" class:radio={entry.radio} class:on={entry.checked}>
        {#if entry.checked && !entry.radio}<svg viewBox="0 0 12 12" width="12" height="12"><path d="M2.5 6 5 8.8 9.5 3" fill="none" style="stroke: var(--on-accent)" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>{/if}
        {#if entry.checked && entry.radio}<span class="pip"></span>{/if}
      </span>
      {#if entry.image || entry.symbol}<span class="icon" style:left="33px"><Glyph image={entry.image} template={entry.template} symbol={entry.symbol} size={14} tint={panel.dark ? 'rgb(230,230,230)' : 'rgb(46,46,46)'} /></span>{/if}
    {:else if entry.image || entry.symbol}
      <span class="icon" style:left="12px"><Glyph image={entry.image} template={entry.template} symbol={entry.symbol} size={14} tint={panel.dark ? 'rgb(230,230,230)' : 'rgb(46,46,46)'} /></span>
    {/if}
    <span class="block">
      <span class="title-line">
        {#if entry.statusLight}<span class="light" style:left="{19 - left - 3.5}px"><StatusLight state={entry.statusLight} /></span>{/if}
        <span class="title" style:color={labelColor}>{entry.label}</span>
        {#if value !== undefined}
          {#if entry.attention}
            <span class="value pill num">{value}</span>
          {:else if configuredState !== null}
            <span class="value configured num"><StatusLight state={configuredState ? 'ok' : 'unknown'} />{value}</span>
          {:else if parts}
            <span class="value num metric" style:color={valueColor}>{#if parts.lead}<span class="said">{parts.lead + ' '}</span>{/if}{parts.figure}{#if parts.tail}<span class="said">{' ' + parts.tail}</span>{/if}</span>
          {:else}
            <span class="value num" class:metric={gauge && usage !== null} style:color={valueColor}>{value}</span>
          {/if}
        {/if}
      </span>
      {#if summary}
        <span class="summary" role="img" aria-label={summaryWords} title={summaryWords}>
          {#each summary as bar, b (b)}
            <span class="gauge" class:apart={b > 0 && !!bar.group && bar.group !== summary[b - 1].group}><span class="gauge-fill"
              style:width="max(3px, {bar.used}%)" style:background={barColor(bar.level, panel.dark)} style:--pen={barColor(bar.level, panel.dark)}></span></span>
          {/each}
        </span>
      {:else if gauge && usage !== null && lines}
        <span class="pair" style:--across={across}>
          {#each lines as line, i (i)}
            {#each line.meters as bar, column (column)}
              <span class="half" style:grid-row={i + 1} style:grid-column={column + 1}>
                {#if bar}
                  <span class="gauge"><span class="gauge-fill" style:width="max(3px, {bar.used}%)" style:background={barColor(bar.level, panel.dark)}
                    style:--pen={barColor(bar.level, panel.dark)}></span></span>
                  <!-- A narrow panel shortens the window's name, never the share. -->
                  <span class="gauge-name"><span class="gauge-label">{bar.label}</span> <span class="num" style:color={usageColor(bar.level)}>{bar.used}%</span>
                    {#if line.marks?.length && column === line.last}
                      <span class="marks" role="img" title={line.group} aria-label={line.group}>
                        {#each line.marks as mark, m (m)}<Glyph image={mark.image} template={mark.template} size={10} tint={panel.dark ? 'rgb(230,230,230)' : 'rgb(46,46,46)'} />{/each}
                      </span>
                    {/if}
                  </span>
                {/if}
              </span>
            {/each}
          {/each}
        </span>
      {:else if gauge && usage !== null}
        <span class="gauge"><span class="gauge-fill" style:width="max(3px, {usage * 100}%)" style:background={barColor(barLevel, panel.dark)}
          style:--pen={barColor(barLevel, panel.dark)}></span></span>
      {/if}
      {#if folded && !lines && !gauge && entry.detail}
        <span class="detail one">{entry.detail.split('\n')[0]}</span>
      {:else if folded}
        <!-- Folded: the title, and the bars or one line under it. -->
      {:else if named}
        {#if named.first}
          <span class="gauge-name"><span class="num" style:color={usageColor(barLevel)}>{named.share}</span> <span class="gauge-label">{named.label}</span></span>
        {:else}
          <span class="gauge-name"><span class="gauge-label">{named.label}</span> <span class="num" style:color={usageColor(barLevel)}>{named.share}</span></span>
        {/if}
      {:else if entry.detail}<span class="detail">{entry.detail}</span>{/if}
      {#if facts.length}
        <span class="facts">
          {#each facts as fact, f (f)}
            <span class="fact">
              <span class="fact-line"><span class="fact-label">{fact.label}</span>{#if fact.value}<span class="fact-value num" style:color={usageColor(fact.usageLevel) ?? 'var(--label)'}>{fact.value}</span>{/if}</span>
              {#if fact.detail}<span class="fact-detail">{fact.detail}</span>{/if}
            </span>
          {/each}
        </span>
      {/if}
    </span>
    {#if entry.children.length && !foldable}
      <svg class="arrow" width="8" height="10" viewBox="0 0 8 10" aria-hidden="true"><path d="M2 1 6 5 2 9" fill="none" stroke="var(--label)" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" /></svg>
    {/if}
  </button>
  {#if described}<span id={describedId} hidden>{described}</span>{/if}
  {#if foldable}
    <!-- The page's own door, apart from the row's unfolding: drawn as a button where the arrow was. -->
    <button class="enter pressable" class:low={entry.detail !== undefined || gauge || summary !== null || facts.length > 0} aria-label={t('{name} 详情', { name: entry.label })} onclick={() => onactivate(entry)}>
      <svg width="8" height="10" viewBox="0 0 8 10" aria-hidden="true"><path d="M2 1 6 5 2 9" fill="none" stroke="var(--label)" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" /></svg>
    </button>
  {/if}
  </div>
{/if}

<style>
  .section {
    height: 25px;
    display: flex;
    align-items: center;
    font-size: 10.5px;
    font-weight: 500;
    color: var(--secondary);
  }
  .row {
    position: relative;
    display: flex;
    align-items: center;
    width: 100%;
    min-height: 21px;
    padding-top: 4px;
    padding-bottom: 4px;
    box-sizing: border-box;
    border-radius: 7px;
  }
  .row.tall { min-height: 27px; }
  .row.detailed { padding-top: 6px; padding-bottom: 6px; }
  .row:not(:disabled):hover { background: var(--hover); }
  .row:not(:disabled):active { background: var(--press); }
  .icon {
    position: absolute;
    top: 50%;
    margin-top: -7px;
  }
  .box {
    position: absolute;
    left: 13px;
    top: 50%;
    margin-top: -6px;
    width: 12px;
    height: 12px;
    box-sizing: border-box;
    border-radius: 3px;
    border: 1px solid color-mix(in srgb, var(--secondary) 50%, transparent);
  }
  .box.radio { border-radius: 6px; }
  .box.on { background: var(--accent); border-color: var(--accent); }
  .box svg { position: absolute; left: -1px; top: -1px; }
  .pip {
    position: absolute;
    left: 3px;
    top: 3px;
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: white;
  }
  .block {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }
  .title-line {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .light {
    position: absolute;
    top: 50%;
    margin-top: -3.5px;
  }
  .title {
    flex: 1;
    min-width: 24px;
    font-size: var(--title-size);
    line-height: 1.2;
    overflow-wrap: anywhere;
  }
  .value {
    flex: none;
    font-size: 11px;
    white-space: nowrap;
    line-height: 1.2;
  }
  /* A plan's figure: a touch larger and firmer than the row's other values, its words (本周已用) quiet beside it. */
  .value.metric {
    font-size: 12px;
    font-weight: 600;
    letter-spacing: -0.1px;
  }
  .said {
    font-size: 10px;
    font-weight: 400;
    letter-spacing: 0;
    color: var(--secondary);
  }
  .value.pill {
    padding: 2px 8px;
    border-radius: 7px;
    background: color-mix(in srgb, var(--accent) 10%, transparent);
    color: var(--accent);
  }
  :global(:root[data-theme='dark']) .value.pill { background: color-mix(in srgb, var(--accent) 22%, transparent); color: rgb(140, 181, 240); }
  .value.configured {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--secondary);
  }
  .gauge {
    position: relative;
    height: 3px;
    margin-top: 6px;
    margin-bottom: 1px;
    border-radius: 1.5px;
    background: var(--track);
    overflow: hidden;
  }
  .pair {
    display: grid;
    grid-template-columns: repeat(var(--across, 2), minmax(0, 1fr));
    column-gap: 12px;
    row-gap: 7px;
    margin-top: 6px;
  }
  .half {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .pair .gauge { margin-top: 0; }
  .gauge-name {
    display: flex;
    gap: 3px;
    margin-top: 4px;
    font-size: 10px;
    line-height: 1.2;
    color: var(--secondary);
    white-space: nowrap;
  }
  .gauge-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .gauge-name .num { flex: none; font-weight: 500; color: var(--label); }
  /* At the right end of the line's names, under the end of its week's bar: whose models the line counts. */
  .marks {
    display: flex;
    align-items: center;
    gap: 3px;
    margin-left: auto;
    flex: none;
  }
  .gauge-fill {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    border-radius: 1.5px;
  }
  .detail {
    margin-top: 3px;
    font-size: 10px;
    color: var(--secondary);
    line-height: 1.2;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  .wrap { position: relative; }
  .summary { display: flex; gap: 5px; margin-top: 6px; margin-bottom: 1px; }
  .summary .gauge { flex: 1; min-width: 0; margin: 0; }
  .summary .gauge.apart { margin-left: 5px; }
  .detail.one { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .facts {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin-top: 8px;
    padding-top: 7px;
    border-top: 0.5px solid var(--separator);
  }
  .fact { display: flex; flex-direction: column; min-width: 0; }
  .fact-line { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
  .fact-label {
    flex: 1;
    min-width: 0;
    font-size: 10.5px;
    line-height: 1.25;
    color: var(--label);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fact-value { flex: none; font-size: 10.5px; line-height: 1.25; white-space: nowrap; }
  .fact-detail {
    margin-top: 1px;
    font-size: 9.5px;
    line-height: 1.25;
    color: var(--secondary);
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  /* The page's own door on a foldable row, where the arrow is on the others. */
  .enter {
    --press-scale: 0.9;
    position: absolute;
    right: 6px;
    top: 50%;
    margin-top: -12px;
    width: 24px;
    height: 24px;
    border-radius: 7px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  /* With lines under the title, beside the title (centred where the other rows' arrow is). */
  .enter.low { top: calc(6px + 0.6 * 12px - 12px); margin-top: 0; }
  .enter:hover { background: color-mix(in srgb, var(--label) 9%, transparent); }
  .enter:active { background: color-mix(in srgb, var(--label) 14%, transparent); }
  .arrow {
    position: absolute;
    right: 14px;
    top: 50%;
    margin-top: -5px;
  }
  .row.detailed .arrow, .row:has(.gauge) .arrow { top: calc(6px + 0.6 * var(--title-size)); }
  /* Beside the name and the first line of bars, as on a row with one bar, not down by the names under them. */
  .row:has(.pair) .icon { top: 15px; }
  /* Open in place, its icon stays by its title (or its bars), not down by the facts under them. */
  .row:has(.facts) .icon { top: calc(4px + 0.6 * var(--title-size)); }
  .row.detailed:has(.facts) .icon, .row:has(.facts):has(.gauge) .icon { top: 15px; }
</style>
