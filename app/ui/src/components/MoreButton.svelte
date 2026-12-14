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

  // Opened, 收起 stays at the bottom of what is in view for as long as the list runs on, as the history's does
  // (用户：查看全部和收起的时候都要用历史的方案，否则还要滑倒最下面才能收起); `stick` off where the button sits in a footer
  // that stays down itself. A list drawn a batch at a time (`pending` not drawn yet) asks for the next batch through
  // `onreveal` when its end comes near.
  let { kind, total, working = 0, open, onclick, pending = 0, onreveal, stick = true, class: extra = '' }: {
    kind: keyof typeof labels;
    total: number;
    working?: number;
    open: boolean;
    onclick: () => void;
    pending?: number;
    onreveal?: () => void;
    stick?: boolean;
    class?: string;
  } = $props();
  const label = $derived(working > 0 && kind === 'devices' ? '查看全部 {n} 台 · {w} 台在工作'
    : working > 0 && kind === 'sessions' ? '查看全部 {n} 个会话 · {w} 个运行中' : labels[kind]);

  /** What scrolls the list: the panel's viewport, 网页版's column or the page itself. */
  const scroller = (node: Element) =>
    node.closest('.viewport, .stage.side:not(.flow):not(.hub-stack) .rest, .stage:not(.flow) .scroll');

  async function press(event: MouseEvent) {
    const button = event.currentTarget as HTMLButtonElement;
    const folding = open;
    const before = button.getBoundingClientRect().top;
    onclick();
    if (!folding) return;
    await tick();
    if (!button.isConnected) return;
    const viewport = scroller(button) ?? document.scrollingElement;
    if (viewport) viewport.scrollTop += button.getBoundingClientRect().top - before;
  }

  /** The next batch, once the list's end (the bottom of what comes just before the button: the last card, session or
   *  row, or the whole table) is within 600pt of the bottom of what is in view. Not an observer on a mark at the end:
   *  a mark there would add a gap to the list, and one inside the button's row rides along with it once it stays down. */
  function nearEnd(row: HTMLElement, reveal?: () => void) {
    const root = scroller(row);
    const target: EventTarget = root ?? window;
    let frame = 0;
    const check = () => {
      frame = 0;
      const last = row.previousElementSibling;
      if (!reveal || !last || !row.isConnected) return;
      const bottom = root ? root.getBoundingClientRect().bottom : window.innerHeight;
      if (last.getBoundingClientRect().bottom < bottom + 600) reveal();
    };
    const soon = () => { if (!frame) frame = requestAnimationFrame(check); };
    target.addEventListener('scroll', soon, { passive: true });
    soon();
    return {
      // Each batch drawn comes back here with a new `reveal`: look again, the end may still be near.
      update(next?: () => void) { reveal = next; soon(); },
      destroy() { target.removeEventListener('scroll', soon); cancelAnimationFrame(frame); },
    };
  }
</script>

<div class="more-row {extra}" class:stuck={open && stick} use:nearEnd={open && pending > 0 ? onreveal : undefined}>
  <button type="button" class="more pressable" aria-expanded={open} onclick={press}>
    {open ? t('收起') : t(label, { n: total.toLocaleString('en-US'), w: working })}
  </button>
</div>

<style>
  .more-row {
    grid-column: 1 / -1;
    align-self: stretch;
    position: relative;
    z-index: 1;
    display: flex;
    justify-content: center;
    min-width: 0;
  }
  .stuck {
    position: sticky;
    bottom: calc(8px + env(safe-area-inset-bottom, 0px));
    z-index: 2;
  }
  /* Under it no band of colour (it showed as a lighter box over the night sky and over glass): what scrolls under it
     blurs, fading in from above. */
  .stuck::before {
    content: '';
    position: absolute;
    inset: -10px 0 calc(-8px - env(safe-area-inset-bottom, 0px));
    z-index: -1;
    pointer-events: none;
    -webkit-backdrop-filter: blur(10px);
    backdrop-filter: blur(10px);
    -webkit-mask-image: linear-gradient(transparent, #000 55%);
    mask-image: linear-gradient(transparent, #000 55%);
  }
  .more {
    --press-scale: 0.985;
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: fit-content;
    max-width: 100%;
    min-height: 34px;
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
