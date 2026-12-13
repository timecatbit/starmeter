<script lang="ts">
  import { tick } from 'svelte';
  import { t } from '../lib/i18n.svelte';

  const labels = {
    devices: '查看全部 {n} 台',
    sessions: '查看全部 {n} 个会话',
    model: '查看全部 {n} 个模型',
    project: '查看全部 {n} 个项目',
    events: '查看全部 {n} 条动态',
    records: '查看全部 {n} 条记录',
    accounts: '查看全部 {n} 个账号',
    keys: '查看全部 {n} 个 Key',
  };

  let { kind, total, working = 0, open, onclick, class: extra = '' }: {
    kind: keyof typeof labels;
    total: number;
    working?: number;
    open: boolean;
    onclick: () => void;
    class?: string;
  } = $props();
  const label = $derived(working > 0 && kind === 'devices' ? '查看全部 {n} 台 · {w} 台在工作'
    : working > 0 && kind === 'sessions' ? '查看全部 {n} 个会话 · {w} 个运行中' : labels[kind]);

  async function press(event: MouseEvent) {
    const button = event.currentTarget as HTMLButtonElement;
    const folding = open;
    const before = button.getBoundingClientRect().top;
    onclick();
    if (!folding) return;
    await tick();
    if (!button.isConnected) return;
    const viewport = button.closest('.viewport, .stage.side:not(.flow):not(.hub-stack) .rest, .stage:not(.flow) .scroll') ?? document.scrollingElement;
    if (viewport) viewport.scrollTop += button.getBoundingClientRect().top - before;
  }
</script>

<button type="button" class="more pressable {extra}" aria-expanded={open} onclick={press}>
  {open ? t('收起') : t(label, { n: total.toLocaleString('en-US'), w: working })}
</button>

<style>
  .more {
    --press-scale: 0.985;
    display: flex;
    align-items: center;
    justify-content: center;
    align-self: center;
    grid-column: 1 / -1;
    flex: none;
    width: fit-content;
    max-width: 100%;
    min-height: 34px;
    margin-inline: auto;
    padding: 4px 18px;
    box-sizing: border-box;
    border-radius: 999px;
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    line-height: 1.25;
    text-align: center;
    color: var(--star, var(--accent));
    background: var(--glass, var(--hover));
    box-shadow: inset 0 0 0 0.5px var(--glass-edge, var(--separator));
    cursor: pointer;
    transition: background-color 0.18s ease;
  }
  @media (hover: hover) {
    .more:hover { background: var(--glass-strong, var(--press)); }
  }
  .more:active { background: var(--press); }
</style>
