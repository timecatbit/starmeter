<script lang="ts">
  // Shared Starmeter App icon (dark-blue rounded square with halftone 4-point star from `starmeter-small.svg`).
  // Used in the top bar (PhoneStage & Hub), Hub login page, phone error gate, and StageWaiting (`LOGO-1`).
  // Always keeps its deep midnight-blue brand surface across dark, light, and sketch themes without hand-wobble filter.
  let {
    size = 28,
    reading = false,
    class: className = '',
  }: {
    size?: number;
    reading?: boolean;
    class?: string;
  } = $props();

  const uid = $props.id();
  const bgId = `sm-bg-${uid}`;
  const sheenId = `sm-sheen-${uid}`;
  const glowId = `sm-glow-${uid}`;

  // 17 halftone star dots from `docs/images/starmeter-small.svg`, with normalized radial distance `d` for reading ripple.
  const DOTS: [number, number, number, string][] = [
    [512, 295.7, 22.58, '#CBDBFB'],
    [512, 367.8, 30.81, '#EEF3FE'],
    [439.9, 439.9, 26.99, '#DEE8FC'],
    [512, 439.9, 34.61, '#FFFFFF'],
    [584.1, 439.9, 26.99, '#DEE8FC'],
    [295.7, 512, 22.58, '#CBDBFB'],
    [367.8, 512, 30.81, '#EEF3FE'],
    [439.9, 512, 34.61, '#FFFFFF'],
    [512, 512, 34.61, '#FFFFFF'],
    [584.1, 512, 34.61, '#FFFFFF'],
    [656.2, 512, 30.81, '#EEF3FE'],
    [728.3, 512, 22.58, '#CBDBFB'],
    [439.9, 584.1, 26.99, '#DEE8FC'],
    [512, 584.1, 34.61, '#FFFFFF'],
    [584.1, 584.1, 26.99, '#DEE8FC'],
    [512, 656.2, 30.81, '#EEF3FE'],
    [512, 728.3, 22.58, '#CBDBFB'],
  ];
</script>

<svg
  class="app-icon {className}"
  class:reading
  viewBox="100 100 824 824"
  width={size}
  height={size}
  aria-hidden="true"
>
  <defs>
    <linearGradient id={bgId} x1="0" y1="0" x2="0.35" y2="1">
      <stop offset="0" stop-color="#1F3A7A" />
      <stop offset="0.55" stop-color="#0E1D4C" />
      <stop offset="1" stop-color="#050A24" />
    </linearGradient>
    <radialGradient id={sheenId} cx="0.28" cy="0.1" r="0.8">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.22" />
      <stop offset="1" stop-color="#FFFFFF" stop-opacity="0" />
    </radialGradient>
    <radialGradient id={glowId} cx="0.5" cy="0.5" r="0.5">
      <stop offset="0" stop-color="#C4D8FF" stop-opacity="0.5" />
      <stop offset="1" stop-color="#C4D8FF" stop-opacity="0" />
    </radialGradient>
  </defs>
  <rect x="100" y="100" width="824" height="824" rx="185" fill="url(#{bgId})" />
  <rect x="100" y="100" width="824" height="824" rx="185" fill="url(#{sheenId})" />
  <rect x="101.5" y="101.5" width="821" height="821" rx="183.5" fill="none" stroke="#FFFFFF" stroke-opacity="0.14" stroke-width="3" />
  <circle cx="512" cy="512" r="296.64" fill="url(#{glowId})" />
  {#each DOTS as [cx, cy, r, fill], i (i)}
    <circle
      class="star-dot"
      {cx}
      {cy}
      {r}
      {fill}
      style:--d={Math.hypot(cx - 512, cy - 512) / 72.1}
    />
  {/each}
</svg>

<style>
  .app-icon {
    display: block;
    flex: none;
    filter: none;
  }
  :global(.light) .app-icon,
  :global(.sketch) .app-icon,
  :global(:root[data-theme='light']) .app-icon {
    filter: drop-shadow(0 2px 6px rgba(14, 29, 76, 0.22));
  }
  .star-dot {
    transform-box: fill-box;
    transform-origin: center;
  }
  .reading .star-dot {
    animation: app-icon-ripple 1.25s ease-in-out infinite;
    animation-delay: calc(var(--d) * 0.13s);
  }
  :global(.still) .reading .star-dot {
    animation: none;
  }
  @keyframes app-icon-ripple {
    0%, 100% { opacity: 1; transform: scale(1); }
    40% { opacity: 0.28; transform: scale(0.58); }
  }
</style>
