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
    focusVersion?: number;
  } = $props();

  let heading: HTMLHeadingElement | undefined = $state();
  let switcherOpen = $state(false);
  let menuOpen = $state(false);
  let switcherWrap: HTMLDivElement | undefined = $state();
  let menuWrap: HTMLDivElement | undefined = $state();

  const working = $derived(device.online && device.state === 'working');
  const statusLine = $derived.by(() => {
    if (!device.online) {
      const seen = formatOfflineTime(device.lastSeen, language.current);
      return seen ? t('离线 · 上次在线 {time}', { time: seen }) : t('离线');
    }
    if (working) return workingSentence(device, t);
    return t('在线 · 空闲');
  });
  const syncMeta = $derived.by(() => {
    if (device.lastUsage <= 0) return t('还没上传过用量');
    const rel = relativeTime(device.lastUsage, now, t, language.current);
    return rel ? t('上次同步 {time}', { time: rel }) : '';
  });
  const metaLine = $derived(
    [platformLabel(device, t), device.version ? `v${device.version}` : '', syncMeta].filter(Boolean).join(' · '),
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

  $effect(() => {
    if (!switcherOpen && !menuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (switcherOpen && switcherWrap && !switcherWrap.contains(target)) switcherOpen = false;
      if (menuOpen && menuWrap && !menuWrap.contains(target)) menuOpen = false;
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') closeMenus();
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
    };
  });

  onDestroy(closeMenus);
</script>

<section class="device-header" class:stale>
  <div class="header-bar">
    <button type="button" class="back-btn" onclick={onback}>
      <Icon name="chevron.left" size={13} />
      <span>{from === 'live' ? t('实时') : t('设备')}</span>
    </button>

    <div class="header-actions">
      {#if devices.length > 1}
        <div class="dropdown-wrap" bind:this={switcherWrap}>
          <button
            type="button"
            class="switcher-btn"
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
                  class="menu-item"
                  class:active
                  aria-selected={active}
                  onclick={() => { switcherOpen = false; if (!active) onswitch(item.id); }}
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

      {#if admin}
        <div class="dropdown-wrap" bind:this={menuWrap}>
          <button
            type="button"
            class="more-btn"
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            aria-label={t('更多操作')}
            onclick={() => { switcherOpen = false; menuOpen = !menuOpen; }}
          >
            <span aria-hidden="true">⋯</span>
          </button>
          {#if menuOpen}
            <div class="menu menu-compact" role="menu">
              <button
                type="button"
                role="menuitem"
                class="menu-item danger"
                onclick={() => { menuOpen = false; onremove(); }}
              >
                {t('移除设备')}
              </button>
            </div>
          {/if}
        </div>
      {/if}
    </div>
  </div>

  <div class="identity">
    <h1 bind:this={heading} tabindex="-1">
      <i class:on={device.online && !stale} class:working={working && !stale} aria-hidden="true"></i>
      <span>{displayName}</span>
    </h1>
    <p class="status-line" class:working={working && !stale}>{statusLine}</p>
    {#if metaLine || (admin && offlineLong)}
      <p class="meta-line">
        {metaLine}{#if admin && offlineLong}{#if metaLine} · {/if}<span class="warn-note">{t('已离线超过 30 天')}</span>{/if}
      </p>
    {/if}
  </div>
</section>

<style>
  .device-header {
    display: flex;
    flex-direction: column;
    flex: 1;
    gap: 14px;
    padding: 16px 20px 18px;
    border-radius: 24px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    min-width: 0;
  }
  .device-header.stale { opacity: 0.68; }

  .header-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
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

  .switcher-btn i, .menu-item i, h1 i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ink-3);
    flex: none;
  }
  h1 i { width: 9px; height: 9px; }
  .switcher-btn i.on, .menu-item i.on, h1 i.on {
    background: var(--good);
    box-shadow: 0 0 8px color-mix(in srgb, var(--good) 58%, transparent);
  }
  h1 i.working, .switcher-btn i.working { animation: pulse 2s ease-in-out infinite; }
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
  .menu-item:hover { background: var(--glass-strong); }
  .menu-item.active { font-weight: 600; }
  .menu-item.danger { color: var(--warn); font-weight: 500; }
  .item-check { width: 12px; flex: none; font-size: 11px; color: var(--star); text-align: center; }
  .item-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .identity { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  :global(.desk) .identity { margin-block: auto; padding-bottom: 10px; }
  h1 {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: clamp(20px, 2.8vw, 26px);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.2;
    color: var(--ink);
    overflow-wrap: anywhere;
    outline: none;
  }
  .status-line {
    margin: 0;
    font-size: 14px;
    color: var(--ink-2);
    line-height: 1.4;
    overflow-wrap: anywhere;
  }
  .status-line.working { color: var(--ink); font-weight: 500; }
  .meta-line {
    margin: 0;
    font-size: 12px;
    color: var(--ink-3);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .warn-note { color: var(--warn); }
</style>
