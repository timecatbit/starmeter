<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { HubReader } from '../lib/hubStatus.svelte';
  import { acceptHashToken, clearHubToken, deleteHubDevice, hasHubToken, setHubToken } from '../lib/hubBackend';
  import { language, chooseLanguage, NAMES, localize, shown, t } from '../lib/i18n.svelte';
  import { paintEdges } from '../lib/edges';
  import { applyStageTheme, stageLook } from '../lib/stageLook.svelte';
  import { panel } from '../lib/ui.svelte';
  import PhoneStage from './PhoneStage.svelte';
  import mark from '../../../../assets/starmeter-mark.svg?url';
  import type { Dashboard } from '../lib/types';
  import HubDevices from './HubDevices.svelte';
  import HubDevice from './HubDevice.svelte';
  import HubLive from './HubLive.svelte';
  import SharePage from './SharePage.svelte';
  import Icon from './Icon.svelte';

  const reader = new HubReader();
  let visible = $state(false), resume = $state(0), seenResume = -1;
  let live = $state(false), device = $state(''), range = $state('today'), group = $state('tool');
  let password = $state(''), sharing = $state(false), problem = $state('');
  const snap = $derived(reader.snapshot ? localize(reader.snapshot) : null);
  const data = $derived(snap?.dashboard);
  const rangeOptions = $derived(reader.rangeOptions.map((o) => ({ ...o, label: shown(o.label), checked: o.action?.[1] === range })));
  const status = $derived(reader.status);
  const machines = $derived(status?.devices ?? []);
  const selected = $derived(machines.find((d) => d.id === device));
  const scope = $derived(device ? machines.filter((d) => d.id === device) : machines);
  const showUsage = $derived(!!status && (device ? !!selected :
    machines.length > 0 || !!data?.providers.some((p) => p.available && p.tokens > 0)));
  const working = $derived(scope.filter((d) => d.online && d.state === 'working').length);
  const fleetWorking = $derived(machines.filter((d) => d.online && d.state === 'working').length);
  const onlineCount = $derived(machines.filter((d) => d.online).length);
  const waiting: Dashboard = { date: '', dates: [], providers: [], rangeKey: '', rangeLabel: '', chartUnit: '', chartSpan: '', chartStatus: '' };
  const displayedRange = $derived(data?.rangeKey ?? range);
  const scopeLabel = $derived(
    selected ? selected.name : machines.length > 1 ? t('含 {n} 台设备', { n: machines.length }) : undefined,
  );
  const hasOverviewTop = $derived(!status || !!device);

  function fromHash() {
    acceptHashToken();
    const hash = new URLSearchParams(location.hash.slice(1));
    device = hash.get('device') ?? '';
    live = hash.get('view') === 'live';
    sharing = false;
    problem = '';
  }

  function navigate(nextLive: boolean, id = '', replace = false) {
    const hash = new URLSearchParams(location.hash.slice(1));
    if (nextLive) hash.set('view', 'live'); else hash.delete('view');
    if (id) hash.set('device', id); else hash.delete('device');
    history[replace ? 'replaceState' : 'pushState'](null, '', location.pathname + location.search + (hash.size ? '#' + hash : ''));
    fromHash();
  }

  function lang(next: string) {
    chooseLanguage(next);
    const hash = new URLSearchParams(location.hash.slice(1));
    hash.set('l', next);
    history.replaceState(null, '', location.pathname + location.search + '#' + hash);
  }

  function resetAuth(token: string) {
    if (token) setHubToken(token); else clearHubToken();
    password = '';
    reader.status = null;
    reader.snapshot = null;
    reader.auth = null;
    resume++;
  }

  async function remove() {
    if (!selected || !confirm(t('从 Hub 移除设备“{name}”？', { name: selected.name }))) return;
    try {
      await deleteHubDevice(selected.id);
      navigate(false);
      resume++;
    } catch {
      problem = t('删除设备失败，请确认使用的是上报 Key');
    }
  }

  $effect(() => {
    const effective = stageLook.theme === 'auto' ? 'dark' : stageLook.theme;
    applyStageTheme(effective);
    if (effective === 'dark') paintEdges('#1F3A7A', '#050A24', '#0E1D4C');
    else if (effective === 'light') paintEdges('#DCE3FF', '#F7F6FF', '#EEF0FF');
  });

  onMount(() => {
    fromHash();
    const visibility = () => { visible = !document.hidden; if (visible) resume++; };
    const route = () => { fromHash(); resume++; };
    visibility();
    document.addEventListener('visibilitychange', visibility);
    window.addEventListener('hashchange', route);
    window.addEventListener('popstate', route);
    return () => {
      document.removeEventListener('visibilitychange', visibility);
      window.removeEventListener('hashchange', route);
      window.removeEventListener('popstate', route);
    };
  });

  $effect(() => {
    const [v, d, r, g, epoch] = [live, device, range, group, resume] as const;
    if (!visible) return;
    const fresh = seenResume !== epoch;
    seenResume = epoch;
    return untrack(() => reader.start(v, d, r, g, fresh));
  });

  $effect(() => {
    if (live && status?.liveInterval === 0) navigate(false, device, true);
  });
</script>

{#snippet toolbar()}
  <nav aria-label="Starmeter Hub">
    <button aria-pressed={!live} onclick={() => navigate(false)}>{t('设备')}</button>
    {#if status && status.liveInterval > 0}
      <button aria-pressed={live} onclick={() => navigate(true, device)}>{t('实时')}</button>
    {/if}
  </nav>
  {#if status}
    <span class="health" class:bad={reader.trouble || reader.statsTrouble} role="status">
      <i class:on={!reader.trouble && !reader.statsTrouble && onlineCount > 0}></i>
      {#if reader.trouble || reader.statsTrouble}
        {t('连不上 Hub · 正在重试')}
      {:else}
        Hub · {onlineCount}/{machines.length} {t('在线')}
      {/if}
    </span>
  {/if}
  <label class="language" title={t('切换语言')}>
    {language.current === 'en' ? 'EN' : language.current === 'zh-Hant' ? '繁' : '中'}
    <select aria-label={t('切换语言')} value={language.current} onchange={(e) => lang(e.currentTarget.value)}>
      {#each Object.entries(NAMES) as [key, name]}<option value={key}>{name}</option>{/each}
    </select>
  </label>
  {#if !live && data}
    <button class="icon share-btn" type="button" onclick={() => (sharing = true)} aria-label={t('分享用量图')}>
      <Icon name="square.and.arrow.up" size={18} />
    </button>
  {/if}
{/snippet}

{#snippet statsHead()}
  {#if machines.length > 0}
    <div class="device-chips" role="group" aria-label={t('查看设备')}>
      <button type="button" class="chip" aria-pressed={!device} onclick={() => navigate(false)}>
        {t('全部设备')}
      </button>
      {#each machines as d (d.id)}
        <button type="button" class="chip" aria-pressed={d.id === device} onclick={() => navigate(false, d.id === device ? '' : d.id)}>
          <i class:on={d.online}></i><span>{d.name}</span>
        </button>
      {/each}
    </div>
  {/if}
{/snippet}

{#snippet overviewTop()}
  {#if !status}
    <div class="health unavailable" class:bad={reader.trouble} role="status">
      <i></i>{t(reader.trouble ? '连不上 Hub · 正在重试' : '正在获取最新数据…')}
    </div>
  {:else if device && !selected}
    <div class="missing-bar">
      <button type="button" class="back" onclick={() => navigate(false)}>
        <Icon name="chevron.left" size={13} />{t('全部设备')}
      </button>
      <p class="unavailable">{t('找不到这台设备')}</p>
    </div>
  {:else if selected}
    <div class="selected-top">
      <button type="button" class="back" onclick={() => navigate(false)}>
        <Icon name="chevron.left" size={13} />{t('全部设备')}
      </button>
      <HubDevice
        device={selected}
        live={status.liveInterval > 0}
        admin={status.hubCanDelete}
        now={status.now}
        onlive={() => navigate(true, device)}
        onremove={remove}
      />
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    </div>
  {/if}
{/snippet}

{#snippet fleet()}
  {#if status && (!device || selected)}
    <section class="fleet">
      <div class="fleet-head">
        <div class="fleet-title">
          <h2>{t('设备')}</h2>
          {#if fleetWorking > 0}
            <span class="fleet-pill active">
              <i class="on"></i>{t('{n} 台设备正在用 AI', { n: fleetWorking })}
            </span>
          {:else if machines.length > 0}
            <span class="fleet-pill">{t('全部 {n} 台', { n: machines.length })}</span>
          {/if}
        </div>
      </div>
      <HubDevices
        devices={machines}
        selectedId={device}
        {data}
        range={displayedRange}
        now={status.now}
        choose={(id) => navigate(false, id === device ? '' : id)}
      />
      {#if problem && !selected}<p class="problem" role="alert">{problem}</p>{/if}
    </section>
  {/if}
{/snippet}

{#snippet liveTop()}
  {#if status && (!device || selected)}
    <div class="live-top-wrap">
      {#if machines.length > 0}
        <div class="device-chips" role="group" aria-label={t('查看设备')}>
          <button type="button" class="chip" aria-pressed={!device} onclick={() => navigate(true)}>
            {t('全部设备')}
          </button>
          {#each machines as d (d.id)}
            <button type="button" class="chip" aria-pressed={d.id === device} onclick={() => navigate(true, d.id === device ? '' : d.id)}>
              <i class:on={d.online}></i><span>{d.name}</span>
            </button>
          {/each}
        </div>
      {/if}
      <HubLive
        {status}
        {device}
        points={reader.points}
        events={reader.events}
        part="summary"
        onstats={device ? () => navigate(false, device) : undefined}
      />
    </div>
  {/if}
{/snippet}

{#snippet headline()}
  {#if !status}
    <div class="health unavailable" class:bad={reader.trouble} role="status">
      <i></i>{t(reader.trouble ? '连不上 Hub · 正在重试' : '正在获取最新数据…')}
    </div>
  {:else if !device || selected}
    <HubLive
      {status}
      {device}
      points={reader.points}
      events={reader.events}
      part="plot"
      onback={device ? () => navigate(true) : undefined}
    />
  {/if}
{/snippet}

{#snippet activity()}
  {#if status && device && !selected}
    <p class="unavailable">{t('找不到这台设备')}</p>
  {:else if status}
    <HubLive
      {status}
      {device}
      points={reader.points}
      events={reader.events}
      part="list"
      onselect={(id) => navigate(true, id)}
    />
  {/if}
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
{/snippet}

{#snippet footer()}
  <span>
    {#if reader.fetching && (!device || selected)}
      {t('正在获取最新数据…')}
    {:else if status}
      {t('更新时间')} · {new Date(status.now * 1000).toLocaleTimeString(language.current)}
    {/if}
  </span>
  {#if status && hasHubToken()}
    <button type="button" onclick={() => resetAuth('')}>{t('退出登录')}</button>
  {/if}
{/snippet}

<main class="hub" class:night={panel.dark}>
  {#if reader.auth !== null}
    <div class="login-backdrop">
      <form class="login" onsubmit={(e) => { e.preventDefault(); if (password.trim()) resetAuth(password.trim()); }}>
        <div class="login-brand">
          <span><img src={mark} alt="" width="24" height="24" />Starmeter Hub</span>
          <select aria-label={t('切换语言')} value={language.current} onchange={(e) => lang(e.currentTarget.value)}>
            {#each Object.entries(NAMES) as [key, name]}<option value={key}>{name}</option>{/each}
          </select>
        </div>
        <h1>{t('输入访问密码')}</h1>
        <p>{t('此 Hub 开启了访问密码，请输入密码查看看板。')}</p>
        <input aria-label={t('输入访问密码')} type="password" bind:value={password} autocomplete="current-password" required />
        <button>{t('登录')}</button>
        {#if reader.auth}<p class="login-error" role="alert">{t(reader.auth)}</p>{/if}
      </form>
    </div>
  {:else if sharing && data && snap}
    <div class="share-box">
      <SharePage
        dashboard={data}
        project={snap.project ?? { name: 'Starmeter', url: 'https://github.com/timecatbit/starmeter' }}
        {rangeOptions}
        onrange={(action) => { range = action[1]; }}
        onback={() => (sharing = false)}
        onheight={() => {}}
      />
    </div>
  {:else}
    <PhoneStage
      data={data ?? waiting}
      {rangeOptions}
      entries={snap?.entries ?? []}
      material={snap?.appearance ?? 'frosted'}
      grouping={group}
      reading={!!data && displayedRange !== range}
      regrouping={!!data?.grouping && data.grouping !== group}
      sections={live
        ? {
            toolbar,
            top: status && (!device || selected) ? liveTop : undefined,
            headline,
            activity,
            footer,
            route: JSON.stringify([device, live]),
            working: working > 0,
            statistics: false,
            stack: true,
            scopeLabel,
          }
        : {
            toolbar,
            top: hasOverviewTop ? overviewTop : undefined,
            statsHead: machines.length > 0 ? statsHead : undefined,
            fleet,
            fleetSize: machines.length,
            footer,
            route: JSON.stringify([device, live]),
            working: working > 0,
            statistics: showUsage && !!data,
            scopeLabel,
          }}
      onrange={(action) => { range = action[1]; }}
      ongroup={(key) => { group = key; }}
      onview={() => {}}
      onshare={() => (sharing = true)}
    />
  {/if}
</main>

<style>
  .hub {
    position: fixed;
    inset: 0;
    color-scheme: light;
    background: radial-gradient(ellipse at 86% 25%, #d7ebf2, transparent 62%), linear-gradient(#dce3ff, #f7f6ff);
    color: #17264e;
  }
  .hub.night {
    color-scheme: dark;
    background: linear-gradient(var(--night-top), var(--night-low));
    color: #eff4ff;
  }
  nav {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    border-radius: 100px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  nav button, .language, .back, .icon, .chip { color: var(--ink-2); font: inherit; cursor: pointer; }
  nav button { border-radius: 100px; padding: 5px 12px; font-size: 12px; transition: background-color 0.2s, color 0.2s; }
  nav button[aria-pressed='true'] {
    background: var(--pill);
    box-shadow: 0 1px 6px var(--pill-glow);
    color: var(--ink);
    font-weight: 600;
  }
  :global(.sketch) nav button[aria-pressed='true'] { box-shadow: inset 0 0 0 1.4px var(--coral); }
  .health, .fleet-head, .fleet-title, .fleet-pill, .back, .icon, .chip { display: flex; align-items: center; }
  .health { gap: 6px; color: var(--ink-2); font-size: 12px; white-space: nowrap; }
  .health i, .fleet-pill i, .chip i { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .health i.on, .fleet-pill i.on, .chip i.on { background: var(--good); box-shadow: 0 0 8px color-mix(in srgb, var(--good) 55%, transparent); }
  .health.bad { color: var(--warn); }
  .health.bad i { background: var(--warn); box-shadow: none; }
  .language {
    position: relative;
    padding: 4px 10px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    border-radius: 99px;
    font-weight: 600;
    font-size: 12px;
    color: var(--ink);
  }
  .language select { position: absolute; inset: 0; width: 100%; opacity: 0; cursor: pointer; }
  .icon {
    justify-content: center;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    color: var(--ink);
    transition: background-color 0.2s, transform 0.2s;
  }
  .icon:hover { background: var(--glass-strong); }
  .icon:active { transform: scale(0.92); }
  .share-btn { margin-right: -6px; }
  .hub :global(:focus-visible), .language:focus-within { outline: 2px solid var(--star); outline-offset: 2px; }

  .device-chips {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 2px 0;
  }
  .device-chips::-webkit-scrollbar { display: none; }
  .chip {
    flex: none;
    gap: 6px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 500;
    white-space: nowrap;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    transition: background-color 0.2s, color 0.2s, box-shadow 0.2s;
  }
  .chip:hover { background: var(--glass-strong); color: var(--ink); }
  .chip[aria-pressed='true'] {
    background: var(--pill);
    box-shadow: 0 1px 6px var(--pill-glow);
    color: var(--ink);
    font-weight: 600;
  }
  :global(.sketch) .chip[aria-pressed='true'] { box-shadow: inset 0 0 0 1.4px var(--coral); }
  .chip i { width: 6px; height: 6px; }

  .selected-top, .missing-bar, .live-top-wrap { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .fleet { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .fleet-head { justify-content: space-between; flex-wrap: wrap; gap: 8px 12px; min-height: 30px; margin: 0 2px; }
  .fleet-title { gap: 10px; flex-wrap: wrap; }
  .fleet-head h2 { margin: 0; font-size: 17px; font-weight: 600; letter-spacing: -0.01em; color: var(--ink); }
  :global(.desk) .fleet-head h2 { font-size: 20px; font-weight: 700; letter-spacing: -0.015em; }
  .fleet-pill {
    gap: 6px;
    padding: 3px 10px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12px;
    font-weight: 500;
    color: var(--ink-2);
  }
  .fleet-pill.active { color: var(--ink); }
  .back {
    gap: 4px;
    padding: 5px 12px 5px 8px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    font-size: 12.5px;
    font-weight: 500;
    color: var(--ink);
    width: fit-content;
    transition: background-color 0.2s;
  }
  .back:hover { background: var(--glass-strong); }
  .unavailable {
    padding: 18px 20px;
    margin: 0;
    box-sizing: border-box;
    color: var(--ink-2);
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    border-radius: 20px;
  }
  .problem { margin: 0; font-size: 13px; color: var(--warn); }

  .share-box {
    position: absolute;
    inset: clamp(12px, 3vw, 32px) max(16px, calc((100% - 980px) / 2));
    overflow: hidden;
    background: light-dark(#f9faff, #182b52);
    border-radius: 22px;
    box-shadow: 0 12px 40px #111a3819;
  }
  .share-box :global(.sheet) {
    min-height: clamp(320px, calc(100dvh - 150px), 790px);
    grid-template-columns: minmax(0, 1fr) clamp(168px, 20vw, 232px);
    align-items: start;
  }
  .share-box :global(.sheet > .stage) { align-self: stretch; }

  .login-backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    padding: 20px;
    background:
      radial-gradient(ellipse at 20% 10%, rgba(79, 114, 214, 0.28), transparent 55%),
      radial-gradient(ellipse at 85% 90%, rgba(92, 130, 232, 0.22), transparent 55%),
      linear-gradient(180deg, #1a2d64 0%, #0d1942 46%, #050a24 100%);
  }
  .login {
    padding: 28px 26px;
    width: min(380px, 100%);
    box-sizing: border-box;
    background: rgba(255, 255, 255, 0.065);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    border-radius: 24px;
    box-shadow: inset 0 0 0 0.5px rgba(255, 255, 255, 0.14), 0 24px 60px rgba(0, 0, 0, 0.45);
    color: rgba(240, 244, 255, 0.96);
  }
  .login-brand img { display: block; flex: none; filter: invert(1); }
  .login-brand span { display: flex; gap: 8px; align-items: center; }
  .login-brand { display: flex; align-items: center; justify-content: space-between; font: 650 18px var(--rounded); }
  .login-brand select {
    padding: 3px 8px;
    border-radius: 8px;
    border: 0.5px solid rgba(255, 255, 255, 0.18);
    background: rgba(255, 255, 255, 0.08);
    color: inherit;
    font-size: 12px;
  }
  .login h1 { font-size: 20px; margin: 18px 0 6px; }
  .login p { font-size: 13.5px; color: rgba(214, 222, 255, 0.72); margin: 0 0 16px; line-height: 1.5; }
  .login input {
    width: 100%;
    box-sizing: border-box;
    border: 1px solid rgba(214, 222, 255, 0.24);
    border-radius: 12px;
    padding: 10px 12px;
    color: inherit;
    background: rgba(5, 10, 36, 0.45);
    font-size: 14px;
  }
  .login input:focus { outline: 2px solid rgb(165, 180, 252); outline-offset: 1px; border-color: transparent; }
  .login button {
    display: block;
    width: 100%;
    margin-top: 14px;
    padding: 10px 14px;
    background: linear-gradient(135deg, #5668e6, #4352c4);
    border-radius: 12px;
    color: #fff;
    font-weight: 600;
    font-size: 14px;
    cursor: pointer;
  }
  .login button:hover { filter: brightness(1.08); }
  .login-error { margin-top: 12px !important; margin-bottom: 0 !important; color: rgb(255, 178, 92) !important; }

  :global(.foot) span, :global(.foot) button { font-size: 12px; color: var(--ink-2); }
  :global(.foot) button { margin-left: 12px; text-decoration: underline; cursor: pointer; }

  @media (max-width: 580px) {
    .share-box { inset: 0; border-radius: 0; }
    .share-box :global(.sheet) { grid-template-columns: minmax(0, 1fr); min-height: 0; }
    .share-box :global(.sheet > .stage) { height: clamp(220px, 43dvh, 370px); }
    .hub :global(header.bar) { flex-wrap: wrap; gap: 5px 8px; height: auto; min-height: 55px; padding-bottom: 6px; }
    .hub :global(header.bar .brand) { min-width: 115px; }
    nav button { padding: 5px 9px; }
    .health:not(.unavailable) { order: 5; width: 100%; padding-left: 2px; font-size: 11px; }
  }
</style>
