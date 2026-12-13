<script lang="ts">
  import { onDestroy } from 'svelte';
  import { language, t } from '../lib/i18n.svelte';
  import { formatOfflineTime, platformLabel, relativeTime, workingSentence, type Device } from '../lib/hubStatus.svelte';
  import Icon from './Icon.svelte';

  let {
    device,
    displayName,
    devices,
    from,
    admin,
    now,
    stale = false,
    onback,
    onswitch,
    onremove,
    onadmin,
    focusVersion = 0,
  }: {
    device: Device;
    displayName: string;
    devices: Device[];
    from: 'home' | 'live';
    admin: boolean;
    now: number;
    stale?: boolean;
    onback: () => void;
    onswitch: (id: string) => void;
    onremove: () => void;
    /** An upload key an admin typed, kept only once the Hub lets it manage devices (UX-10): 'wrong' when it doesn't,
     *  'unreachable' when the Hub didn't answer. */
    onadmin: (key: string, remember: boolean) => Promise<'ok' | 'wrong' | 'unreachable' | 'dropped'>;
    focusVersion?: number;
  } = $props();

  let heading: HTMLHeadingElement | undefined = $state();
  let switcherOpen = $state(false);
  let menuOpen = $state(false);
  let switcherWrap: HTMLDivElement | undefined = $state();
  let switcherBtn: HTMLButtonElement | undefined = $state();
  let menuWrap: HTMLDivElement | undefined = $state();
  let moreBtn: HTMLButtonElement | undefined = $state();
  let touchOpen = false;
  // The Hub is open to everyone by default; managing its devices takes the upload key, which had to be put in the
  // address by hand as #token= (UX-10).
  let adminKey = $state('');
  let adminBusy = $state(false);
  let adminProblem = $state('');
  let adminRemember = $state(false); // unticked unless asked (用户：加上，默认不勾)
  async function tryAdmin() {
    if (!adminKey.trim() || adminBusy) return;
    adminBusy = true;
    adminProblem = '';
    const verdict = await onadmin(adminKey.trim(), adminRemember);
    adminBusy = false;
    if (verdict === 'ok' || verdict === 'dropped') forgetAdminForm();
    else adminProblem = verdict === 'wrong' ? t('这个 Key 不能管理设备') : t('连不上 Hub，没能核对这个 Key，稍后再试');
  }
  /** The menu put away keeps nothing typed in it: the key, the tick, the problem (R16-04). */
  function forgetAdminForm() {
    adminKey = '';
    adminRemember = false;
    adminProblem = '';
  }
  $effect(() => { if (!menuOpen && !adminBusy) forgetAdminForm(); });

  const working = $derived(device.online && device.state === 'working');
  /** What the device is, drawn on its card: a rack for a Linux machine (most often a server), a computer otherwise. */
  const glyph = $derived(device.os === 'linux' ? 'server.rack' : 'desktopcomputer');
  const pillKind = $derived<'working' | 'online' | 'offline'>(working ? 'working' : device.online ? 'online' : 'offline');
  const pillText = $derived(pillKind === 'working' ? t('工作中') : pillKind === 'online' ? t('在线') : t('离线'));
  /** Beside the state's pill: what it is doing, or when it was last seen. */
  const detailLine = $derived.by(() => {
    if (!device.online) {
      const seen = formatOfflineTime(device.lastSeen, language.current);
      return seen ? t('上次在线 {time}', { time: seen }) : '';
    }
    return working ? workingSentence(device, t) : t('空闲');
  });
  // With the Hub out of reach, what was last read is said as such rather than as now (UX-25), with no pill lit.
  const statusLine = $derived(stale ? t('连不上 Hub · 最后读到：{status}', { status: [pillText, detailLine].filter(Boolean).join(' · ') }) : detailLine);
  const syncValue = $derived.by(() => {
    if (device.lastUsage <= 0) return t('还没上传过用量');
    // The page's clock stops at the last good read; out of reach, "刚刚" would stay: the time itself instead.
    return stale ? formatOfflineTime(device.lastUsage, language.current) : relativeTime(device.lastUsage, now, t, language.current);
  });
  /** The device's particulars, each under its name: the card reads as this one machine's, not as the overview's figures. */
  const facts = $derived(
    [
      { label: t('系统'), value: platformLabel(device, t) },
      { label: t('版本'), value: device.version ?? '' },
      { label: t('上次同步'), value: syncValue },
    ].filter((fact) => fact.value),
  );
  const offlineLong = $derived(!device.online && device.lastSeen > 0 && now - device.lastSeen > 30 * 86400);

  $effect(() => {
    void focusVersion;
    if (focusVersion > 0 && heading) {
      heading.focus({ preventScroll: true });
    }
  });

  function closeMenus() {
    switcherOpen = false;
    menuOpen = false;
  }

  // Keep the surrounding device page still. preventScroll stops the list itself
  // from following focus too, so reveal the active row within this menu only.
  function focusDevice(item: HTMLButtonElement | null) {
    const list = item?.parentElement;
    if (!item || !list) return;
    item.focus({ preventScroll: true });
    const row = item.getBoundingClientRect(), box = list.getBoundingClientRect();
    if (row.top < box.top + 5) list.scrollTop += row.top - box.top - 5;
    else if (row.bottom > box.bottom - 5) list.scrollTop += row.bottom - box.bottom + 5;
  }

  $effect(() => {
    if (!switcherOpen && !menuOpen) return;
    // R13-19: focus active option / first menuitem when menu opens for keyboard navigation.
    // The DOM has been updated. Waiting for another frame would miss the first keystroke.
    if (switcherOpen && switcherWrap) {
      focusDevice(switcherWrap.querySelector<HTMLButtonElement>('.menu-item.active')
        ?? switcherWrap.querySelector<HTMLButtonElement>('.menu-item'));
    } else if (menuOpen && menuWrap) {
      // A touch opens the instructions; only tapping the field should raise the keyboard.
      menuWrap.querySelector<HTMLElement>(touchOpen ? '[role=dialog], .menu-item' : 'input, .menu-item')?.focus({ preventScroll: true });
    }
    const outside = (event: Event) => {
      const target = event.target as Node;
      if (switcherOpen && switcherWrap && !switcherWrap.contains(target)) switcherOpen = false;
      if (menuOpen && menuWrap && !menuWrap.contains(target)) menuOpen = false;
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        const wasSwitcher = switcherOpen;
        const wasMenu = menuOpen;
        closeMenus();
        if (wasSwitcher) switcherBtn?.focus({ preventScroll: true });
        else if (wasMenu) moreBtn?.focus({ preventScroll: true });
        return;
      }
      if (switcherOpen && event.key === 'Tab' && switcherWrap?.contains(document.activeElement)) {
        // Treat the entire list as one stop, including in Safari with limited keyboard navigation.
        event.preventDefault();
        switcherOpen = false;
        (event.shiftKey ? switcherBtn : moreBtn)?.focus({ preventScroll: true });
        return;
      }
      if (switcherOpen && switcherWrap && ['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
        const items = [...switcherWrap.querySelectorAll<HTMLButtonElement>('[role="option"]')];
        if (!items.length) return;
        event.preventDefault();
        const cur = items.indexOf(document.activeElement as HTMLButtonElement);
        let next = cur;
        if (event.key === 'ArrowDown') next = cur < 0 ? 0 : (cur + 1) % items.length;
        else if (event.key === 'ArrowUp') next = cur <= 0 ? items.length - 1 : cur - 1;
        else if (event.key === 'Home') next = 0;
        else if (event.key === 'End') next = items.length - 1;
        focusDevice(items[next]);
      }
    };
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside);
      document.removeEventListener('keydown', onKeyDown);
    };
  });

  onDestroy(closeMenus);
</script>

<section class="device-header" class:stale>
  <div class="header-bar">
    <button type="button" class="back-btn" onclick={onback}>
      <Icon name="chevron.left" size={13} />
      <span>{from === 'live' ? t('实时') : t('总览')}</span>
    </button>

    <div class="header-actions">
      {#if devices.length > 1}
        <div class="dropdown-wrap" bind:this={switcherWrap}>
          <button
            type="button"
            class="switcher-btn"
            bind:this={switcherBtn}
            aria-haspopup="listbox"
            aria-expanded={switcherOpen}
            aria-label={t('切换设备')}
            onclick={() => { menuOpen = false; switcherOpen = !switcherOpen; }}
          >
            <i class:on={device.online && !stale} class:working={working && !stale}></i>
            <span class="switcher-label">{displayName}</span>
            <span class="caret" aria-hidden="true">▾</span>
          </button>
          {#if switcherOpen}
            <div class="menu" role="listbox" aria-label={t('切换设备')}>
              {#each devices as item (item.id)}
                {@const active = item.id === device.id}
                <button
                  type="button"
                  role="option"
                  tabindex="-1"
                  class="menu-item"
                  class:active
                  aria-selected={active}
                  onclick={() => { switcherOpen = false; if (active) switcherBtn?.focus({ preventScroll: true }); else onswitch(item.id); }}
                >
                  <span class="item-check" aria-hidden="true">{active ? '✓' : ''}</span>
                  <i class:on={item.online}></i>
                  <span class="item-name">{item.name}</span>
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}

      <!-- 移除设备 for an admin; for anyone else the way in: the Hub's upload key (UX-10). -->
      <div class="dropdown-wrap" bind:this={menuWrap}>
        <button
          type="button"
          class="more-btn"
          bind:this={moreBtn}
          aria-haspopup={admin ? 'menu' : 'dialog'}
          aria-expanded={menuOpen}
          aria-label={admin ? t('更多操作') : t('管理设备')}
          title={admin ? t('更多操作') : t('管理设备')}
          onpointerdown={(event) => { touchOpen = event.pointerType === 'touch'; }}
          onclick={(event) => { if (!event.detail) touchOpen = false; switcherOpen = false; menuOpen = !menuOpen; }}
        >
          {#if admin}<span aria-hidden="true">⋯</span>{:else}<Icon name="lock" size={14} />{/if}
        </button>
        {#if menuOpen}
          <div class="menu menu-compact" role={admin ? 'menu' : 'dialog'} aria-label={admin ? t('更多操作') : t('管理设备')} tabindex="-1">
            {#if admin}
              <button
                type="button"
                role="menuitem"
                class="menu-item danger"
                onclick={() => { menuOpen = false; moreBtn?.focus({ preventScroll: true }); onremove(); }}
              >
                {t('移除设备')}
              </button>
            {:else}
              <form class="admin-form" onsubmit={(event) => { event.preventDefault(); void tryAdmin(); }}>
                <label for="hub-admin-key">{t('管理设备要用上报 Key')}</label>
                <input id="hub-admin-key" type="password" autocomplete="off" spellcheck="false" bind:value={adminKey} placeholder={t('上报 Key')} />
                <label class="admin-remember"><input type="checkbox" bind:checked={adminRemember} />{t('在这台设备上记住')}</label>
                <span class="admin-hint">{adminRemember
                  ? t('会记在这台设备上，退出管理模式才忘掉；公用电脑上别勾。')
                  : t('上报 Key 在桌面 App：网络访问 → 多设备 → 复制上报 Key')}</span>
                {#if adminProblem}<span class="admin-problem" role="alert">{adminProblem}</span>{/if}
                <button type="submit" class="menu-item" disabled={!adminKey.trim() || adminBusy}>{t('管理设备')}</button>
              </form>
            {/if}
          </div>
        {/if}
      </div>
    </div>
  </div>

  <!-- The device's own card, unlike anything on the overview (用户：主页和进入单个设备有点高度一致，会让人confuse): what it
       is, what it is doing, its particulars. -->
  <div class="device-card {stale ? 'quiet' : pillKind}">
    <div class="who">
      <span class="glyph" aria-hidden="true"><Icon name={glyph} size={26} /></span>
      <div class="identity">
        <h1 bind:this={heading} tabindex="-1">{displayName}</h1>
        <p class="status">
          {#if !stale}<span class="state-pill {pillKind}">{pillText}</span>{/if}
          {#if statusLine}<span class="status-line" class:working={working && !stale}>{statusLine}</span>{/if}
        </p>
        {#if admin && offlineLong}<p class="warn-note">{t('已离线超过 30 天')}</p>{/if}
      </div>
    </div>
    {#if facts.length}
      <dl class="facts meta-line">
        {#each facts as fact (fact.label)}
          <div class="fact"><dt>{fact.label}</dt><dd>{fact.value}</dd></div>
        {/each}
      </dl>
    {/if}
  </div>
</section>

<style>
  .device-header {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }
  .device-header.stale { opacity: 0.68; }

  .header-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    min-height: 30px;
    margin: 0 0 10px;
  }
  .back-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 5px 12px 5px 8px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    color: var(--ink);
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 0.2s;
  }
  .back-btn:hover { background: var(--glass-strong); }

  .header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .dropdown-wrap { position: relative; min-width: 0; }

  .switcher-btn, .more-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 11px;
    border-radius: 999px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    color: var(--ink);
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    max-width: min(240px, 52vw);
    transition: background-color 0.2s;
  }
  .more-btn { width: 30px; padding: 0; justify-content: center; font-size: 15px; letter-spacing: 0.05em; }
  .switcher-btn:hover, .more-btn:hover { background: var(--glass-strong); }
  .switcher-label { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .caret { font-size: 11px; color: var(--ink-2); flex: none; }

  .switcher-btn i, .menu-item i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ink-3);
    flex: none;
  }
  .switcher-btn i.on, .menu-item i.on {
    background: var(--good);
    box-shadow: 0 0 8px color-mix(in srgb, var(--good) 58%, transparent);
  }
  .switcher-btn i.working { animation: pulse 2s ease-in-out infinite; }
  @keyframes pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--good) 65%, transparent); }
    50% { box-shadow: 0 0 0 5px transparent; }
  }

  .menu {
    position: absolute;
    right: 0;
    top: calc(100% + 6px);
    z-index: 30;
    min-width: 196px;
    max-width: min(280px, calc(100vw - 32px));
    max-height: 260px;
    overflow-y: auto;
    padding: 5px;
    border-radius: 16px;
    background: var(--bubble);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), 0 14px 36px rgba(0, 0, 0, 0.32);
    backdrop-filter: blur(22px);
    -webkit-backdrop-filter: blur(22px);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .menu-compact { min-width: 140px; }
  .menu-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 7px 10px;
    border-radius: 10px;
    color: var(--ink);
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
    transition: background-color 0.15s;
  }
  .menu-item:hover, .menu-item:focus-visible { background: var(--glass-strong); }
  .menu-item[role='option'] { flex: none; min-height: 34px; }
  .menu-item[aria-selected='true'] { background: color-mix(in srgb, var(--ink) 8%, transparent); }
  .menu-item.active { font-weight: 600; }
  .menu-item.danger { color: var(--warn); font-weight: 500; }
  .admin-form { display: grid; gap: 6px; padding: 8px; min-width: 210px; }
  .admin-form > label:first-child { font-size: var(--type-caption); color: var(--ink-2); }
  .admin-form input[type='password'] {
    font: inherit;
    font-size: 13px;
    padding: 6px 8px;
    border-radius: 7px;
    border: none;
    color: var(--ink);
    background: var(--glass);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .admin-form .menu-item:disabled { opacity: 0.45; }
  .admin-problem { font-size: var(--type-caption); color: var(--warn); }
  .admin-remember { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink); cursor: pointer; }
  .admin-remember input { width: 14px; height: 14px; margin: 0; accent-color: var(--star); cursor: pointer; }
  .admin-hint { max-width: 220px; font-size: 11px; line-height: 1.4; color: var(--ink-2); }
  .item-check { width: 12px; flex: none; font-size: 11px; color: var(--star); text-align: center; }
  .item-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  /* The card: on a phone, who it is above its particulars; wide, side by side, the particulars past a rule. */
  .device-header { container-type: inline-size; }
  .device-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 16px 18px;
    border-radius: 22px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    min-width: 0;
  }
  .who { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .glyph {
    flex: none;
    display: grid;
    place-items: center;
    width: 52px;
    height: 52px;
    border-radius: 15px;
    color: var(--ink-2);
    background: color-mix(in srgb, var(--ink) 7%, transparent);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .online .glyph {
    color: var(--ink);
    background: color-mix(in srgb, var(--good) 14%, transparent);
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--good) 34%, transparent);
  }
  .working .glyph {
    color: var(--ink);
    background: linear-gradient(150deg, color-mix(in srgb, var(--star) 44%, transparent), color-mix(in srgb, var(--star) 14%, transparent));
    box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 52%, transparent), 0 8px 22px -10px color-mix(in srgb, var(--star) 80%, transparent);
    animation: glow 2.4s ease-in-out infinite;
  }
  @keyframes glow {
    0%, 100% { box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 52%, transparent), 0 8px 22px -10px color-mix(in srgb, var(--star) 80%, transparent); }
    50% { box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--star) 70%, transparent), 0 8px 28px -6px color-mix(in srgb, var(--star) 95%, transparent); }
  }
  :global(.stage.still) .working .glyph { animation: none; }
  .identity { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  h1 {
    margin: 0;
    font-size: clamp(20px, 2.4vw, 26px);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.2;
    color: var(--ink);
    overflow-wrap: anywhere;
    outline: none;
  }
  .status { margin: 0; display: flex; align-items: center; flex-wrap: wrap; gap: 4px 8px; min-width: 0; }
  .state-pill {
    flex: none;
    padding: 2px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    line-height: 1.35;
    white-space: nowrap;
    color: var(--ink-2);
    background: color-mix(in srgb, var(--ink) 8%, transparent);
  }
  .state-pill.working { color: var(--star); background: color-mix(in srgb, var(--star) 18%, transparent); }
  .state-pill.online { color: var(--good); background: color-mix(in srgb, var(--good) 15%, transparent); }
  .status-line { font-size: 13.5px; line-height: 1.4; color: var(--ink-2); overflow-wrap: anywhere; }
  .status-line.working { color: var(--ink); font-weight: 500; }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 26px;
    margin: 0;
    padding-top: 12px;
    border-top: 0.5px solid var(--line);
    min-width: 0;
  }
  .fact { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  dt { font-size: 11px; color: var(--ink-3); }
  dd { margin: 0; font-size: 13px; font-weight: 500; color: var(--ink); white-space: nowrap; }
  @container (min-width: 640px) {
    .device-card { flex-direction: row; align-items: center; gap: 24px; padding: 18px 24px; }
    .who { flex: 1 1 auto; }
    .glyph { width: 56px; height: 56px; border-radius: 16px; }
    .facts { flex: none; flex-wrap: nowrap; gap: 30px; padding: 2px 0 2px 26px; border-top: 0; border-left: 0.5px solid var(--line); }
  }
  .warn-note { margin: 0; font-size: 12px; color: var(--warn); }
</style>
