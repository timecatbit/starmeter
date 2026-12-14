<script lang="ts">
  // A tool's card on 网页版 / Hub (or a model's, a project's): always expanded so every metric and model share is
  // visible immediately without clicking or shifting layout heights.
  import { untrack } from 'svelte';
  import { alpha, toolColour } from '../lib/colors';
  import { clientLine, colourOf, headline, modelAmount, modelName, notes, share, statsForms, tokenLine } from '../lib/format';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { ProviderUsage } from '../lib/types';
  import Glyph from './Glyph.svelte';
  import StageNumber from './StageNumber.svelte';

  let { p, part, glow = false, order = 0, enter = true }:
    { p: ProviderUsage; part: number; glow?: boolean; order?: number; enter?: boolean } = $props();

  const colour = $derived(toolColour(colourOf(p), panel.dark));
  const amount = $derived(p.available ? headline(p) : '—');
  /** What changes how to read the card (unpriced requests, counted by a gateway, a problem): a warning in orange. */
  const said = $derived(notes(p));
  const stats = $derived(statsForms(p)[0]);
  const clients = $derived(clientLine(p));
  /** Risen in only when it first shows and the page asks (the opening, a new grouping or range): a card that stays
   *  through a reading doesn't rise again. */
  const entering = untrack(() => enter) && !panel.reduceMotion;
</script>

<div class="card open" data-card={p.id} class:glow class:off={!p.available} class:enter={entering} style:--tint={colour} style:--pen={colour}
  style:--halo={alpha(colour, panel.dark ? 0.22 : 0.16)} style:--order={order}>
  <div class="head">
    <span class="mark">{#if p.image || p.symbol}<Glyph image={p.image} template={p.template} symbol={p.symbol} size={18} tint="var(--ink)" />{:else}<span
        class="initial">{[...p.name][0] ?? '·'}</span>{/if}</span>
    <span class="who">
      <span class="name">{p.name}</span>
      {#if said.length}<span class="notes" class:warn={said.some(([, warning]) => warning)}>{#each said as [text, warning], i (i)}<span class="note" class:warning>{text}</span>{/each}</span>{/if}
    </span>
    <span class="amount num"><StageNumber value={amount} /></span>
  </div>
  {#if p.available}
    <div class="line">
      <span class="tokens">{tokenLine(p)}</span>
      {#if part > 0}<span class="part num">{t('占 {n}', { n: share(part) })}</span>{/if}
    </div>
    {#if part > 0}<div class="bar"><span class="fill" style:transform="scaleX({Math.max(0.012, Math.min(1, part))})"></span></div>{/if}
    <div class="more">
      <div class="stats">{stats}</div>
      {#if clients}<div class="stats">{clients}</div>{/if}
      {#each p.models as m (m.name)}
        <div class="model">
          <span class="model-name">{modelName(m.name)}{#if m.priceNote}<span class="unpriced">{m.priceNote}</span>{/if}</span>
          <span class="model-bar"><span class="model-fill" style:width="{Math.max(2, m.share * 100)}%"></span></span>
          <span class="model-amount num">{modelAmount(m)}</span>
          <span class="model-share num">{share(m.share)}</span>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .card {
    container: stage-card / inline-size;
    position: relative;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    padding: 4px 14px 12px;
    transition: box-shadow 1.2s ease-out;
  }
  .card.enter { animation: card-in 0.5s cubic-bezier(0.22, 1, 0.36, 1) calc(min(var(--order), 8) * 0.035s) backwards; }
  @keyframes card-in { from { opacity: 0; transform: translateY(14px) scale(0.985); } }
  .card.glow { box-shadow: inset 0 0 0 1px var(--tint), 0 0 22px -4px var(--tint), var(--lift); transition: none; }
  .card.off { opacity: 0.62; }
  /* Every card's name on one line across a row, whether a note sits under it or not (ChatGPT's 已由 Magpie 计入). */
  .head {
    width: 100%;
    display: flex;
    align-items: flex-start;
    gap: 10px;
    min-height: 48px;
    text-align: left;
  }
  .head > .mark { margin-top: 7px; }
  .head > .who { padding-top: 13px; }
  .head > .amount { margin-top: 11px; }
  /* A note beside the name, quiet and cut short before it pushes anything, never a line of its own. A warning (unpriced
     requests, a problem) keeps its room, up to 60% of the line: a long name (a model's) gives way to it instead of
     pushing it out of sight. */
  .head > .who { flex-direction: row; align-items: baseline; gap: 8px; }
  .head > .who .name { flex: 0 1 auto; min-width: 0; }
  .head > .who .notes { flex: 1; min-width: 0; }
  .head > .who .notes.warn { flex: none; max-width: 60%; }
  .mark {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 11px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--halo);
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--tint) 40%, transparent);
  }
  .initial { font-family: var(--rounded); font-size: 15px; font-weight: 600; color: var(--tint); text-transform: uppercase; }
  .who { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
  .name { font-size: var(--type-title, 15px); font-weight: 600; color: var(--ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .notes { display: flex; gap: 6px; min-width: 0; font-size: 11px; white-space: nowrap; overflow: hidden; }
  .note { color: var(--ink-3); overflow: hidden; text-overflow: ellipsis; }
  .note.warning { color: var(--warn); }
  .amount { font-family: var(--rounded); font-size: var(--fig-m, 17px); font-weight: 600; color: var(--ink); white-space: nowrap; }
  .line { display: flex; align-items: baseline; gap: 8px; padding-left: 44px; font-size: 12px; }
  .tokens { color: var(--ink); font-weight: 600; }
  .part { color: var(--ink-2); }
  .bar {
    margin: 7px 0 0 44px;
    height: 4px;
    border-radius: 2px;
    background: var(--line-faint);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    border-radius: 2px;
    background: linear-gradient(90deg, color-mix(in srgb, var(--tint) 55%, transparent), var(--tint));
    transform-origin: left;
    transition: transform 0.8s cubic-bezier(0.22, 1, 0.36, 1);
  }
  .enter .fill { animation: grow 0.9s cubic-bezier(0.22, 1, 0.36, 1) calc(0.12s + min(var(--order), 8) * 0.035s) backwards; }
  @keyframes grow { from { transform: scaleX(0); } }
  .more { padding: 10px 0 0 44px; display: flex; flex-direction: column; gap: 6px; }
  .stats { font-size: 11.5px; color: var(--ink-2); line-height: 1.45; }
  /* The models as a bar list: the name, its bar from the same place on every card to the amount's fixed column, so the
     bars start and end one under another from card to card (用户：横条也没对齐，不好看). */
  .model { display: grid; grid-template-columns: minmax(0, 14em) minmax(48px, 1fr) 6.4em 3.3em; align-items: center; gap: 10px; font-size: 12px; }
  .model-amount { white-space: nowrap; }
  /* A narrow card (a phone on its side) gives the name and the amount what they need and the bar less. */
  @container stage-card (max-width: 380px) {
    .model { grid-template-columns: minmax(0, 1fr) 48px auto 3.3em; gap: 8px; }
  }
  .model-name { color: var(--ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .unpriced { margin-left: 6px; font-size: 10.5px; color: var(--warn); }
  .model-bar { height: 4px; border-radius: 2px; background: var(--line-faint); overflow: hidden; }
  .model-fill { display: block; height: 100%; border-radius: 2px; background: var(--tint); }
  .model-amount { color: var(--ink-2); text-align: right; }
  .model-share { color: var(--ink-3); text-align: right; }
</style>
