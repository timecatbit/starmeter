<script lang="ts">
  import type { Device } from '../lib/hubStatus.svelte';
  import { language, t } from '../lib/i18n.svelte';

  let { device, live, admin, now, onlive, onremove }: {
    device: Device;
    live: boolean;
    admin: boolean;
    now: number;
    onlive: () => void;
    onremove: () => void;
  } = $props();
</script>

<section class="detail">
  <div class="info">
    <div class="head">
      <i class:on={device.online}></i>
      <h2>{device.name}</h2>
      <small>{[device.os === 'macos' ? 'macOS' : device.os, device.arch, device.version && 'v' + device.version, t(device.online ? '在线' : '离线')].filter(Boolean).join(' · ')}</small>
    </div>
    <p>{t('最后上传')} · {device.lastUsage ? new Date(device.lastUsage * 1000).toLocaleString(language.current) : '—'}</p>
  </div>
  <div class="actions">
    {#if live}
      <button type="button" class="primary" onclick={onlive}>{t('查看设备实时状态')}</button>
    {/if}
    {#if admin}
      <button type="button" class="danger" onclick={onremove}>{t('移除设备')}</button>
      {#if now - device.lastSeen > 30 * 86400}
        <small class="stale">{t('已离线超过 30 天')}</small>
      {/if}
    {/if}
  </div>
</section>

<style>
  .detail {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px 18px;
    padding: 14px 18px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .info { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .head { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
  .head i { width: 7px; height: 7px; border-radius: 50%; background: var(--ink-3); flex: none; }
  .head i.on { background: var(--good); box-shadow: 0 0 7px color-mix(in srgb, var(--good) 58%, transparent); }
  .detail h2 { margin: 0; font-size: 15px; font-weight: 600; color: var(--ink); overflow-wrap: anywhere; }
  .detail small, .detail p { margin: 0; color: var(--ink-2); font-size: 12.5px; }
  .actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
  .detail button {
    cursor: pointer;
    color: var(--ink);
    padding: 7px 14px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 500;
    background: var(--pill);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    transition: background-color 0.2s, transform 0.2s;
  }
  .detail button:hover { background: var(--glass-strong); }
  .detail button:active { transform: scale(0.97); }
  .detail button.danger { color: var(--warn); background: color-mix(in srgb, var(--warn) 12%, transparent); }
  .stale { color: var(--warn); }
</style>
