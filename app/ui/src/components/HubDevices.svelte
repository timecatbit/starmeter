<script lang="ts">
  import { money, tokens } from '../lib/format';
  import { language, t } from '../lib/i18n.svelte';
  import { toolName, type Device } from '../lib/hubStatus.svelte';
  import type { Dashboard } from '../lib/types';

  let {devices, data, range, now, choose}: {
    devices: Device[]; data?: Dashboard|null; range: string; now: number; choose: (id:string) => void;
  } = $props();
  const byId = $derived(new Map(data?.deviceList?.map(row => [row.id,row])));
  function seen(device: Device) {
    const elapsed = now - device.lastSeen;
    if (device.online) return elapsed < 60 ? t('刚刚') : t('{n} 分钟前',{n:Math.floor(elapsed/60)});
    return new Date(device.lastSeen*1000).toLocaleString(language.current,
      {...(elapsed > 86400 ? {month:'short',day:'numeric'} as const : {}), hour:'2-digit',minute:'2-digit'});
  }
</script>
<div class="machines">
  {#each devices as d (d.id)}
    {@const stats = byId.get(d.id)}
    {@const usage = range === 'today' && d.online && d.today ? d.today : stats}
    {@const hours = stats?.todayHours ?? []}
    <button type="button" class="machine" class:offline={!d.online} onclick={() => choose(d.id)}>
      <span class="identity"><span class="name"><i class:on={d.online}></i><strong>{d.name}</strong></span>
        <span class="meta">{[d.os === 'macos' ? 'macOS' : d.os, d.arch].filter(Boolean).join(' / ')}</span></span>
      <span class="state"><span class="activity">{d.online ? d.state === 'working' ? t('正在用 {tools} · {n} 个会话',{tools:d.activeTools.map(toolName).join(' · ') || 'AI',n:d.runningSessions}) : t('空闲') : t('离线')}</span>
        <span class="meta">{seen(d)}</span></span>
      <span class="amount"><b>{usage?.tokens == null ? '—' : tokens(usage.tokens)}</b> Token</span>
      <span class="cost">{money(usage?.costUsd)}</span>
      <span class="spark">
        {#if hours.length}
          {@const peak = Math.max(1, ...hours)}
          <svg viewBox="0 0 120 24" preserveAspectRatio="none" role="img" aria-label={t('今天每小时的 Token 用量')}>
            <title>{t('今天每小时的 Token 用量')}</title>
            {#each hours as amount, hour}
              {@const height = amount > 0 ? Math.max(2, 20 * amount / peak) : 1}
              <rect x={hour * 5} y={23 - height} width="3.6" {height} rx="1" class:zero={amount === 0}/>
            {/each}
          </svg>
        {/if}
      </span>
      <span class="go" aria-hidden="true">›</span>
    </button>
  {:else}
    <div class="empty"><b>{t('还没有设备连上这个 Hub')}</b><p>{t('在桌面端的“设置 → Hub → 自建 Hub”填入地址与上报 Key，或在 Linux 服务器运行 starmeter agent init 接入。')}</p></div>
  {/each}
</div>
<style>
  .machines {display:grid;grid-template-columns:minmax(0,1fr);padding:3px 12px;background:var(--glass);border-radius:20px;box-shadow:inset 0 0 0 .5px var(--glass-edge),var(--lift)}
  .machine {display:grid;grid-template-columns:minmax(0,1.2fr) minmax(0,1.16fr) minmax(82px,.54fr) minmax(64px,.4fr) minmax(72px,.6fr) 12px;
    grid-template-areas:"name state usage cost spark go";align-items:center;column-gap:clamp(10px,2vw,26px);
    min-width:0;padding:12px 8px;color:var(--ink);text-align:left;cursor:pointer}
  .machine + .machine {border-top:1px solid var(--line-faint)}
  .machine:hover {background:var(--glass-strong);border-radius:10px}
  .identity {grid-area:name}.state {grid-area:state}.identity,.state {display:grid;gap:3px;min-width:0}
  .name {display:flex;align-items:center;gap:8px}.name strong {font-size:14px;overflow-wrap:anywhere}
  .name i {width:7px;height:7px;flex:none;border-radius:50%;background:var(--ink-3)}.name i.on {background:var(--good);box-shadow:0 0 6px color-mix(in srgb,var(--good) 55%,transparent)}
  .meta {font-size:11px;color:var(--ink-2)}.identity .meta {padding-left:15px}
  .activity {font-size:13px;overflow-wrap:anywhere}.offline .activity {color:var(--ink-2)}
  .amount {grid-area:usage;font-size:11px;color:var(--ink-2);text-align:right;white-space:nowrap}
  .amount b,.cost {font:600 16px var(--rounded);color:var(--ink)}.cost {grid-area:cost;text-align:right;font-size:14px}
  .spark {grid-area:spark;justify-self:end;width:min(100%,112px)}.go {grid-area:go;color:var(--ink-3);font-size:21px;text-align:right;line-height:1}
  svg {display:block;width:100%;height:22px;color:color-mix(in srgb,var(--star) 48%,var(--ink-2))}
  rect {fill:currentColor;opacity:.76}.zero {opacity:.32}
  .empty {padding:16px;font-size:13px}.empty p {color:var(--ink-2);line-height:1.5;margin:5px 0 0}
  @media (max-width:680px) {
    .machines {padding:2px 9px}.machine {grid-template-columns:minmax(0,1fr) auto auto minmax(34px,65px) 8px;grid-template-areas:"name name usage cost go" "state state state spark go";gap:6px 8px;padding:11px 5px}
    .state {display:flex;align-items:baseline;gap:5px;flex-wrap:wrap}.state .meta {font-size:10px}.activity {font-size:12px}
    .amount b,.cost {font-size:14px}svg {height:16px}
  }
</style>
