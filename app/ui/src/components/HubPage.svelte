<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { HubReader } from '../lib/hubStatus.svelte';
  import { acceptHashToken, clearHubToken, deleteHubDevice, hasHubToken, setHubToken } from '../lib/hubBackend';
  import { language, chooseLanguage, NAMES, localize, shown, t } from '../lib/i18n.svelte';
  import { money,tokens } from '../lib/format';
  import { paintEdges } from '../lib/edges';
  import { panel } from '../lib/ui.svelte';
  import HubDevices from './HubDevices.svelte';
  import HubDevice from './HubDevice.svelte';
  import HubLive from './HubLive.svelte';
  import StageChart from './StageChart.svelte';
  import StageCard from './StageCard.svelte';
  import StagePlans from './StagePlans.svelte';
  import SharePage from './SharePage.svelte';
  import GroupTabs from './GroupTabs.svelte';
  import Icon from './Icon.svelte';

  const reader=new HubReader();
  let visible=$state(false), resume=$state(0), seenResume=-1;
  let live=$state(false), device=$state(''), range=$state('today'), group=$state('tool');
  let password=$state(''), sharing=$state(false), problem=$state(''), open=$state<string[]>([]);
  const snap=$derived(reader.snapshot ? localize(reader.snapshot):null);
  const data=$derived(snap?.dashboard);
  const rangeOptions=$derived(reader.rangeOptions.map(o=>({...o,label:shown(o.label)})));
  const status=$derived(reader.status);
  const machines=$derived(status?.devices ?? []);
  const selected=$derived(machines.find(d=>d.id===device));
  const scope=$derived(device?machines.filter(d=>d.id===device):machines);
  const cards=$derived(data?.cards ?? data?.providers ?? []);
  const total=$derived(cards.reduce((v,p)=>v+p.tokens,0));
  const totals=$derived.by(()=>{
    const selectedStats=data?.deviceList ?? [];
    const amounts=scope.map(d=>{
      const stat=selectedStats.find(row=>row.id===d.id);
      return range==='today' && d.online && d.today ? d.today : stat ? {tokens:stat.tokens,costUsd:stat.costUsd,requests:stat.requests}:null;
    }).filter(x=>x!==null);
    const sum=(key:'tokens'|'costUsd'|'requests')=> amounts.some(row=>row[key]!=null)
      ? amounts.reduce((v,row)=>v+(row[key]??0),0):null;
    return {tokens:sum('tokens'),cost:sum('costUsd'),requests:sum('requests')??(data?.providers.reduce((n,p)=>n+p.requests,0))};
  });
  function fromHash(){
    acceptHashToken();
    const hash=new URLSearchParams(location.hash.slice(1));
    device=hash.get('device')??''; live=hash.get('view')==='live'; sharing=false; problem='';
  }
  function navigate(nextLive:boolean,id='',replace=false){
    const hash=new URLSearchParams(location.hash.slice(1));
    if(nextLive) hash.set('view','live'); else hash.delete('view');
    if(id)hash.set('device',id);else hash.delete('device');
    history[replace?'replaceState':'pushState'](null,'',location.pathname+location.search+(hash.size?'#'+hash:''));
    fromHash();
  }
  function lang(next:string){
    chooseLanguage(next);
    const hash=new URLSearchParams(location.hash.slice(1));hash.set('l',next);
    history.replaceState(null,'',location.pathname+location.search+'#'+hash);
  }
  function resetAuth(token:string){
    if(token)setHubToken(token);else clearHubToken();
    password=''; reader.status=null; reader.snapshot=null; reader.auth=null; resume++;
  }
  async function remove(){
    if(!selected || !confirm(t('从 Hub 移除设备“{name}”？',{name:selected.name}))) return;
    try {await deleteHubDevice(selected.id); navigate(false); resume++;}
    catch {problem=t('删除设备失败，请确认使用的是上报 Key');}
  }
  onMount(()=>{
    panel.dark=true; document.documentElement.dataset.theme='dark';
    paintEdges('#111d3a','#0b1021','#10192e');
    fromHash();
    const visibility=()=>{visible=!document.hidden;if(visible)resume++;};
    const route=()=>{fromHash();resume++;};
    visibility(); document.addEventListener('visibilitychange',visibility);window.addEventListener('hashchange',route);
    window.addEventListener('popstate',route);
    return ()=>{document.removeEventListener('visibilitychange',visibility);window.removeEventListener('hashchange',route);window.removeEventListener('popstate',route);};
  });
  $effect(()=>{
    const [v,d,r,g,epoch]=[live,device,range,group,resume] as const;
    if(!visible)return;
    const fresh=seenResume!==epoch; seenResume=epoch;
    return untrack(()=>reader.start(v,d,r,g,fresh));
  });
  $effect(()=>{if(live && status?.liveInterval===0)navigate(false,device,true);});
</script>

<main class="hub">
 <div class="frame">
  <header><div class="brand"><span class="star" aria-hidden="true">✦</span> Starmeter <span>Hub</span></div>
   <div class="actions">
    {#if status && reader.auth===null}
      {#if !live && rangeOptions.length}<select aria-label={t('统计范围')} bind:value={range}>{#each rangeOptions as o}<option value={o.action?.[1]}>{o.label}</option>{/each}</select>{/if}
      {#if !live && data}<button aria-label={t('分享用量图')} title={t('分享用量图')} onclick={()=>sharing=!sharing}><Icon name="square.and.arrow.up" size={17}/></button>{/if}
    {/if}
    <select aria-label={t('切换语言')} value={language.current} onchange={e=>lang(e.currentTarget.value)}>{#each Object.entries(NAMES) as [k,name]}<option value={k}>{name}</option>{/each}</select>
    {#if status && hasHubToken()}<button onclick={()=>resetAuth('')}>{t('退出登录')}</button>{/if}
   </div>
  </header>
  {#if reader.auth!==null}
   <form class="glass login" onsubmit={e=>{e.preventDefault();if(password.trim())resetAuth(password.trim());}}>
    <h1>{t('输入访问密码')}</h1><p>{t('此 Hub 开启了访问密码，请输入密码查看看板。')}</p>
    <input aria-label={t('输入访问密码')} type="password" bind:value={password} autocomplete="current-password" required/><button>{t('登录')}</button>
    {#if reader.auth}<p role="alert">{t(reader.auth)}</p>{/if}
   </form>
  {:else}
   <div class="toolbar">
    <nav><button aria-pressed={!live} onclick={()=>navigate(false)}>{t('设备')}</button>
    {#if status && status.liveInterval>0}<button aria-pressed={live} onclick={()=>navigate(true,device)}>{t('实时')}</button>{/if}</nav>
    <span class="health" class:bad={reader.trouble||reader.statsTrouble} role="status">
     {#if reader.trouble||reader.statsTrouble}{t('连不上 Hub · 正在重试')}{:else if status}
      {machines.filter(d=>d.online).length}/{machines.length} {t('在线')} · {reader.fetching?t('正在获取最新数据…'):new Date(status.now*1000).toLocaleTimeString(language.current, {hour:'2-digit', minute:'2-digit', second:'2-digit'})}
     {:else}{t('正在获取最新数据…')}{/if}
    </span>
   </div>
   {#if problem}<p role="alert">{problem}</p>{/if}
   <div class="body" class:stale={reader.trouble}>
   {#if sharing && data && snap}
    <div class="share-box"><SharePage dashboard={data} project={snap.project??{name:'Starmeter',url:'https://github.com/timecatbit/starmeter'}} onback={()=>sharing=false} onheight={()=>{}}/></div>
   {:else if live && status}
    {#if device}<button class="back" onclick={()=>navigate(true)}>← {t('全部设备')} · {selected?.name??device}</button>{/if}
    <HubLive {status} {device} points={reader.points} events={reader.events}/>
   {:else if status}
    {#if device}<button class="back" onclick={()=>navigate(false)}>← {t('全部设备')}</button>
      {#if selected}<HubDevice device={selected} live={status.liveInterval>0} admin={status.hubCanDelete} now={status.now} onlive={()=>navigate(true,device)} onremove={remove}/>{:else}<p>{t('找不到这台设备')}</p>{/if}
    {/if}
    <section class="overview glass"><div><small>{rangeOptions.find(o=>o.action?.[1]===range)?.label??t('当天')} · Token</small><strong>{totals.tokens===null?'—':tokens(totals.tokens)}</strong></div>
     <div><small>{t('API 等值估算')}</small><b>{money(totals.cost)}</b></div><div><small>{t('请求')}</small><b>{totals.requests?.toLocaleString()??'—'}</b></div>
     <p>{t('{n} 台设备正在用 AI',{n:scope.filter(d=>d.online && d.state==='working').length})}</p>
    </section>
    {#if !device}<HubDevices devices={machines} {data} {range} now={status.now} choose={id=>navigate(false,id)}/>{/if}
    {#if data}
     <section class="glass stats"><h2>{t('用量趋势')}</h2><StageChart {data} height={155} draw={false}/></section>
     <div class="columns"><section class="glass stats">
      <GroupTabs options={data.groupings??[]} chosen={group} onchoose={v=>group=v}/>
      {#each cards as p (p.id)}<StageCard {p} part={total?p.tokens/total:0} open={open.includes(p.id)} enter={false} ontoggle={()=>open=open.includes(p.id)?open.filter(k=>k!==p.id):[...open,p.id]}/>{:else}<p>{t('此时段暂无模型调用')}</p>{/each}
     </section>
     {#if snap?.entries.length}<section class="glass stats"><h2>{t('订阅与服务')}</h2><StagePlans entries={snap.entries} enter={false}/></section>{/if}</div>
    {/if}
   {/if}
   </div>
  {/if}
 </div>
</main>
<style>
.hub{position:fixed;inset:0;overflow:auto;overscroll-behavior:contain;color-scheme:dark;color:var(--ink);font:15px/1.45 system-ui,sans-serif;font-variant-numeric:tabular-nums;--ink:#eef4ff;--ink-2:#b4c2de;--ink-3:#96a8c7;--line:#43506d;--line-faint:#303d58;--glass:rgb(30 44 70/.72);--glass-strong:#273751;--glass-edge:#344461;--star:#a5c0ff;--good:#73dcaf;--warn:#ffb278;--pill:#334766;--bubble:#192a44;--halo:#3b506e;--rounded:system-ui,sans-serif;--text-face:inherit;background:radial-gradient(ellipse at 82% 0,#253a61aa,transparent 52%),linear-gradient(150deg,#15213b,#0b1021 80%);user-select:text}
.frame{max-width:1160px;margin:auto;padding:max(22px,env(safe-area-inset-top)) max(18px,env(safe-area-inset-right)) max(42px,env(safe-area-inset-bottom)) max(18px,env(safe-area-inset-left))}
header,.toolbar,.actions,nav{display:flex;align-items:center;flex-wrap:wrap;gap:9px}header,.toolbar{justify-content:space-between}.brand{font-size:22px;font-weight:700;letter-spacing:-.04em}.brand span,.star{color:var(--star)}.actions button,.actions select,.login button,.login input,nav button{border:1px solid var(--glass-edge);border-radius:9px;background:#202e48;padding:7px 11px;color:var(--ink);font:inherit;font-size:13px;cursor:pointer}.actions button{display:flex;align-items:center}
.toolbar{margin:22px 0 16px}.health,.back,.stats p{font-size:13px;color:var(--ink-2)}.health.bad,.login [role=alert]{color:#ffad99}.stale{opacity:.65}.back{justify-self:start;cursor:pointer}
nav{gap:2px;border-radius:12px;background:#0e182b;padding:3px}nav button{background:transparent;border-color:transparent}nav button[aria-pressed=true]{background:var(--pill);color:white}.body{display:grid;gap:14px}.hub :global(.glass){background:var(--glass);border:1px solid var(--glass-edge);border-radius:17px;backdrop-filter:blur(14px)}
.overview{display:grid;grid-template-columns:2fr 1fr 1fr;gap:12px;align-items:center;padding:clamp(16px,3vw,28px)}.overview div{min-width:0;display:grid}.overview small,.overview p{color:var(--ink-2)}.overview strong{font-size:clamp(32px,5vw,62px);letter-spacing:-.05em}.overview b{font-size:clamp(18px,3vw,34px);letter-spacing:-.03em}.overview p{margin:0;font-size:13px;grid-column:1/-1}.stats{padding:18px;min-width:0}.stats h2{font-size:16px;margin:0 0 12px}.columns{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,340px),1fr));gap:14px;align-items:start}.login{max-width:390px;margin:15vh auto;padding:24px}.login h1{font-size:23px}.login input{width:100%;box-sizing:border-box;margin-bottom:12px}.share-box{position:relative;min-height:440px}
@media(max-width:540px){header{align-items:flex-start}.brand{width:100%}.overview{grid-template-columns:1fr 1fr}.overview>div:first-child{grid-column:1/-1}.toolbar{align-items:flex-start}.health{font-size:12px}.stats{padding:14px}}
</style>
