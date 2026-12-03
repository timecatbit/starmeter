<script lang="ts">
  import { money,tokens } from '../lib/format';
  import { t } from '../lib/i18n.svelte';
  import { toolName, type Device } from '../lib/hubStatus.svelte';
  import type { Dashboard } from '../lib/types';
  import Icon from './Icon.svelte';
  let {devices, data, range, now, choose}: {devices: Device[]; data?: Dashboard|null; range:string; now:number; choose:(id:string)=>void}=$props();
  const byId=$derived(new Map(data?.deviceList?.map(row => [row.id,row])));
  const stamp=(time:number)=>new Date(time*1000).toLocaleString(undefined,{...(now-time>86400?{month:'short' as const,day:'numeric' as const}:{}),hour:'2-digit',minute:'2-digit'});
</script>
<div class="machines">
  {#each devices as d (d.id)}
    {@const stats=byId.get(d.id)}
    {@const today=range==='today' && d.online ? d.today : undefined}
    {@const hours=stats?.todayHours ?? []}
    <button type="button" class="machine glass" class:offline={!d.online} onclick={()=>choose(d.id)}>
      <span class="top"><Icon name="desktopcomputer" size={20}/><span class="light" class:on={d.online}></span>
      {d.online ? (now-d.lastSeen<60?t('刚刚'):t('{n} 分钟前',{n:Math.floor((now-d.lastSeen)/60)})) : t('离线')+' · '+stamp(d.lastSeen)}</span>
      <strong>{d.name}</strong><small>{[d.os,d.arch].filter(Boolean).join(' · ')}</small>
      <span class="activity">{!d.online?t('离线'):d.state==='working'?t('正在用 {tools} · {n} 个会话',{tools:d.activeTools.map(toolName).join(' · ')||'AI',n:d.runningSessions}):t('空闲')}</span>
      <span class="amount">{today || stats ? tokens(today?.tokens ?? stats?.tokens ?? 0) : '—'} <small>Token</small><span>{money(today ? today.costUsd : stats?.costUsd)}</span></span>
      {#if hours.length>1}<svg viewBox="0 0 200 24" preserveAspectRatio="none" aria-label={t('今天')}><polyline points={hours.map((n,i)=>[200*i/(hours.length-1),22-20*n/Math.max(1,...hours)].join(',')).join(' ')} /></svg>{/if}
    </button>
  {:else}
    <p>{t('还没有设备连上这个 Hub')}<br/>{t('在桌面端的“设置 → Hub → 自建 Hub”填入地址与上报 Key，或在 Linux 服务器运行 starmeter agent init 接入。')}</p>
  {/each}
</div>
<style>
.machines{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,220px),1fr));gap:12px}
.machine{display:flex;min-width:0;gap:5px;align-items:stretch;flex-direction:column;text-align:left;padding:17px 18px;cursor:pointer}.machine:hover{border-color:var(--star)}.machine strong{font-size:18px;overflow-wrap:anywhere}.machine small,.top{color:var(--ink-2);font-size:12px}.top,.amount{display:flex;align-items:center;gap:7px}.top{margin-bottom:8px}.light{margin-left:auto;width:7px;height:7px;border-radius:50%;background:var(--ink-3)}.light.on{background:var(--good)}.activity{margin:6px 0;overflow-wrap:anywhere;font-size:13px}.amount{font-size:19px;font-weight:600}.amount span{margin-left:auto;font-size:14px;color:var(--ink-2)}.offline{opacity:.68}svg{width:100%;height:24px;margin-top:4px}polyline{fill:none;stroke:var(--star);stroke-width:1.6;vector-effect:non-scaling-stroke}
</style>
