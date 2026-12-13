<p align="center">
  <img src="assets/starmeter.svg" width="88" height="88" alt="Starmeter">
</p>

<h1 align="center">Starmeter</h1>

<p align="center">
  Menu bar, tray, web, and CLI monitor for AI coding tool usage, subscription quotas, and API balances.<br>
  Local-first, open source, and free.
</p>

<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-Hant.md">繁體中文</a> · <a href="https://timecatbit.github.io/starmeter/">Website</a> · <a href="#install">Install</a> · <a href="#cli">CLI</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/en/home-dark.png">
    <img src="docs/images/en/home-light.png" width="260" alt="Starmeter overview">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/en/subscription-dark.png">
    <img src="docs/images/en/subscription-light.png" width="260" alt="Subscriptions and quotas">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/en/live-dark.png">
    <img src="docs/images/en/live-light.png" width="260" alt="Live usage monitor">
  </picture>
</p>

---

## Highlights

- **Local Tool Usage** — Reads existing local logs for Claude Code, ChatGPT/Codex, Grok Build (formerly Cursor), Gemini CLI, Antigravity, DeepSeek, Kimi, OpenCode, Qoder, WorkBuddy, plus Magpie and OpenCodex gateways. Tracks tokens, requests, cache hit rate, API-equivalent cost, heatmaps, and breakdowns by tool, model, or project.
- **Subscriptions & Multi-Account** — Shows every quota window (5 hours, the week, and extras such as Claude Max's Fable or ChatGPT's Codex Spark, three to a row), credits/extra usage, reset pacing, and payback ratio for ChatGPT, Claude, Gemini (Antigravity), Grok, Grok Build, Kimi, MiniMax, and Qoder. Supports multiple API keys, extra local profile folders (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`), account aliases, and multi-device account union (an account you switch away from keeps its last reading, marked Switched, for 14 days), without storing OAuth credentials.
- **API Balances** — Official balance/spend tracking for DeepSeek, Kimi, Grok, Claude Admin, and Qoder Org, plus read-only key verification for ChatGPT, Gemini, and MiniMax.
- **Live Monitor & Web View** — Real-time token/s throughput curve, active sessions, shareable usage cards, and mobile/browser access over LAN, reverse proxy, Tailscale/WireGuard, or a temporary Cloudflare tunnel. Models, projects, sessions, and request history show five items by default. Use **Show all** to expand a list and **Show fewer** to collapse it.
- **Multi-Device Sync & Hub** — Merge usage across macOS, Windows, Linux, and headless servers via Sync Folder, WebDAV, or self-hosted [Starmeter Hub](docker/hub/README.md) with a unified web dashboard. After connecting, select **Hub dashboard** on the home panel to open the dashboard in your browser without passing the upload key. Admin access stays under **Network access → Multiple devices**.
- **Adaptive Language & Themes** — Automatically follows your system or browser language (**English**, **简体中文**, **繁體中文**, falling back to **English** for other locales) with Light, Dark, and Sketch themes. Turn on **Allow folding** and the tool cards and the plan, API and service rows fold, each opening where it is with a click, the arrow on the right going to its detail page.

## Install

Download from the [latest release](https://github.com/timecatbit/starmeter/releases/latest) or install via package manager:

| Platform | Option | How |
| --- | --- | --- |
| **macOS** *(recommended)* | SwiftBar Plugin | Install [SwiftBar](https://github.com/swiftbar/SwiftBar), download **Mac · SwiftBar plugin**, unzip, and run `python3 install.py` |
| **macOS** | Standalone App | `brew install --cask timecatbit/tap/starmeter` or download **Mac · Apple Silicon / Intel** DMG |
| **Windows** | Installer / Portable | Download **Windows · Installer** (no admin required) or **Windows · Portable** ZIP |
| **Linux** | `.deb` / `AppImage` | `sudo apt install ./starmeter_*.deb` or `chmod +x starmeter-*.AppImage && ./starmeter-*.AppImage` |
| **CLI only** | macOS & Linux | `brew install timecatbit/tap/starmeter-cli` (`.deb` and Windows builds include `starmeter`) |
| **Self-Hosted Hub** | Docker / Source | See [docker/hub/README.md](docker/hub/README.md) for Docker Compose, reverse proxy, updates, and headless agents |

> [!NOTE]
> The standalone macOS DMG is currently not Apple-notarized. If macOS blocks the first launch, allow it under **System Settings → Privacy & Security → Open Anyway** — or use the **SwiftBar plugin**, which runs the exact same panel without that step.

## CLI

`starmeter` shares settings, connections, and caches with the desktop app:

```sh
starmeter                     # Today's summary, tools, and quotas
starmeter usage 7d            # 7-day usage and trend (today|yesterday|24h|7d|30d|week|month|all)
starmeter usage -g model -d   # Group by tool|model|project with details
starmeter quota               # Subscription limits and API balances
starmeter usage 30d --json    # Machine-readable JSON output
starmeter agent run           # Report a headless server to Starmeter Hub (run `agent init` first)
```

Use `--device all|local|<name>` for multi-device views and `--lang en|zh|zh-Hant` (or `STARMETER_LANG`) to override language.

## Privacy

- **Local-only logs**: Reads local usage counters and folder names only; never saves conversation content.
- **No cloud relay**: API keys stay in local mode-`600` files (`keys/`); multi-device sync goes only to your own folder, WebDAV server, or self-hosted Hub, and a Hub gets accounts only as one-way fingerprints and aliases (an account without an alias goes by the first few letters of its address, like go7…), never emails.
- **Minimal network calls**: Queries only official endpoints for services you enable, plus daily pricing/update checks from GitHub (disable with `OCX_PRICING_UPDATES=0` / `OCX_SELF_UPDATES=0`); a new version is downloaded, checked and installed while the panel is closed, unless you turn off General → Update Starmeter automatically (the `.deb` and the Windows portable build only link to the release).
- **Estimates, not bills**: Cost figures are API-equivalent estimates from official model pricing, not your subscription invoice.

## Development

Rust engine (`crates/`), Tauri shell (`app/src-tauri/`), and Svelte UI (`app/ui/`):

```sh
python3 scripts/check.py     # UI check & build, Rust tests, Python parity tests
python3 scripts/install.py   # Build and install into SwiftBar
python3 scripts/package.py   # Build release archive
```

See [AGENTS.md](AGENTS.md) for maintenance conventions and [CHANGELOG.md](CHANGELOG.md) for release notes.

## Star History

<p align="center">
  <a href="https://github.com/timecatbit/starmeter/stargazers">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars-dark.svg">
      <img src="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars.svg" width="640" alt="Starmeter GitHub Star History">
    </picture>
  </a>
</p>

## License

[MIT](LICENSE) © timecatbit. Brand logos belong to their respective owners ([assets/logos/LICENSE](assets/logos/LICENSE)). Sketch Chinese fonts (LXGW WenKai) are bundled under SIL OFL 1.1 ([app/ui/public/fonts](app/ui/public/fonts)).
