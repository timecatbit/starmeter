<script lang="ts">
  import { money, tokens } from '../lib/format';
  import { language, t } from '../lib/i18n.svelte';
  import { platformLabel, relativeTime, workingSentence, type Device } from '../lib/hubStatus.svelte';
  import type { Dashboard } from '../lib/types';

  let { devices, data, range, now, stale = false, choose }: {
    devices: Device[];
    data?: Dashboard | null;
    range: string;
    now: number;
    stale?: boolean;
    choose: (id: string) => void;
  } = $props();

  const byId = $derived(new Map(data?.deviceList?.map((row) => [row.id, row])));

  function seen(device: Device) {
    if (stale) return '';
    return relativeTime(device.lastSeen, now, t, language.current);
  }
</script>

<div class="machines" class:stale>
  {#each devices as d (d.id)}
    {@const stats = byId.get(d.id)}
    {@const usage = range === 'today' && d.online && d.today ? d.today : stats}
    {@const hours = stats?.todayHours ?? []}
    {@const working = d.online && d.state === 'working'}
    {@const plat = platformLabel(d, t)}
    <button
      type="button"
      class="machine"
      class:offline={!d.online}
      class:working={working && !stale}
      onclick={() => choose(d.id)}
    >
      <span class="identity">
        <span class="name">
          <i class:on={d.online && !stale} class:working={working && !stale} aria-hidden="true"></i>
          <strong>{d.name}</strong>
        </span>
        {#if plat}<span class="meta">{plat}</span>{/if}
      </span>

      <span class="state">
        <span class="activity">
          {d.online
            ? working
              ? workingSentence(d, t)
              : t('空闲')
            : t('离线')}
        </span>
        {#if seen(d)}<span class="seen">{seen(d)}</span>{/if}
      </span>

      <span class="cost num">{money(usage?.costUsd)}</span>
      <span class="amount num"><b>{usage?.tokens == null ? '—' : tokens(usage.tokens)}</b> Token</span>

      <span class="spark">
        {#if hours.length}
          {@const peak = Math.max(1, ...hours)}
          <svg viewBox="0 0 120 24" preserveAspectRatio="none" role="img" aria-label={t('今天每小时的 Token 用量')}>
            <title>{t('今天每小时的 Token 用量')}</title>
            {#each hours as amount, hour}
              {@const height = amount > 0 ? Math.max(2.5, (20 * amount) / peak) : 1.2}
              <rect x={hour * 5} y={23 - height} width="3.6" {height} rx="1.2" class:zero={amount === 0} />
            {/each}
          </svg>
        {/if}
      </span>

      <span class="go" aria-hidden="true">›</span>
    </button>
  {:else}
    <div class="empty">
      <b>{t('还没有设备连上这个 Hub')}</b>
      <p>{t('在桌面端的“网络访问 → 多设备”填入地址与上报 Key，或在 Linux 服务器运行 starmeter agent init 接入。')}</p>
    </div>
  {/each}
</div>

<style>
  .machines {
    container: hub-fleet / inline-size;
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  .machines.stale { opacity: 0.68; }

  .machine {
    display: grid;
    grid-template-columns: minmax(145px, 1.2fr) minmax(145px, 1.3fr) minmax(70px, auto) minmax(92px, auto) 92px 12px;
    grid-template-areas: 'identity state cost usage spark go';
    align-items: center;
    column-gap: clamp(10px, 1.8cqi, 20px);
    min-width: 0;
    width: 100%;
    box-sizing: border-box;
    padding: 13px 15px;
    border-radius: 18px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    color: var(--ink);
    text-align: left;
    cursor: pointer;
    transition: background-color 0.2s, box-shadow 0.2s, transform 0.2s;
  }
  .machine:hover {
    background: var(--glass-strong);
    box-shadow: inset 0 0 0 0.5px var(--line), var(--lift);
  }
  .machine:active { transform: scale(0.995); }
  .machine.offline { opacity: 0.78; }

  .identity { grid-area: identity; display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .name { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .name strong { font-size: 14.5px; font-weight: 600; letter-spacing: -0.01em; overflow-wrap: anywhere; }
  .name i { width: 7px; height: 7px; flex: none; border-radius: 50%; background: var(--ink-3); }
  .name i.on { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }
  .name i.working { animation: pulse 2s ease-in-out infinite; }
  @keyframes pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 65%, transparent); }
    50% { box-shadow: 0 0 0 5px transparent; }
  }
  .meta, .seen { font-size: 11.5px; color: var(--ink-3); white-space: nowrap; }
  .identity .meta { padding-left: 15px; }

  .state { grid-area: state; display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .activity { font-size: 13px; color: var(--ink-2); overflow-wrap: anywhere; }
  .machine.working .activity { color: var(--ink); font-weight: 500; }

  .cost { grid-area: cost; text-align: right; font: 600 16px/1.2 var(--rounded); color: var(--ink); white-space: nowrap; }
  .amount { grid-area: usage; text-align: right; font-size: 11.5px; color: var(--ink-2); white-space: nowrap; }
  .amount b { font: 600 14.5px var(--rounded); color: var(--ink); }

  .spark { grid-area: spark; justify-self: end; width: 100%; max-width: 112px; }
  svg { display: block; width: 100%; height: 22px; color: color-mix(in srgb, var(--star) 60%, var(--ink-2)); }
  rect { fill: currentColor; opacity: 0.78; }
  .zero { opacity: 0.24; }

  .go { grid-area: go; color: var(--ink-3); font-size: 20px; text-align: right; line-height: 1; transition: color 0.2s, transform 0.2s; }
  .machine:hover .go { color: var(--ink); }

  .empty {
    padding: 20px 22px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    font-size: 13.5px;
    color: var(--ink);
  }
  .empty p { color: var(--ink-2); line-height: 1.55; margin: 6px 0 0; }

  @container hub-fleet (max-width: 600px) {
    .machine {
      grid-template-columns: minmax(0, 1fr) auto auto minmax(48px, 72px) 10px;
      grid-template-areas:
        'identity identity cost usage go'
        'state state state spark go';
      gap: 7px 10px;
      padding: 12px 13px;
    }
    .state { flex-direction: row; align-items: baseline; flex-wrap: wrap; gap: 4px 8px; }
    .cost { font-size: 14.5px; }
    .amount b { font-size: 13.5px; }
    svg { height: 17px; }
  }
</style>
