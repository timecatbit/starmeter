<p align="center">
  <img src="assets/starmeter.svg" width="88" height="88" alt="Starmeter">
</p>

<h1 align="center">Starmeter</h1>

<p align="center">
  在菜单栏、托盘、网页与终端里，一眼看清 AI 编程工具的用量、订阅额度与 API 余额。<br>
  本地优先、免费开源，数据留在你自己的设备。
</p>

<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b> · <a href="README.zh-Hant.md">繁體中文</a> · <a href="https://timecatbit.github.io/starmeter/">网站</a> · <a href="#安装">安装</a> · <a href="#命令行">命令行</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.png">
    <img src="docs/images/home-light.png" width="260" alt="Starmeter 主页">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/subscription-dark.png">
    <img src="docs/images/subscription-light.png" width="260" alt="订阅额度">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/live-dark.png">
    <img src="docs/images/live-light.png" width="260" alt="实时监控">
  </picture>
</p>

---

## 核心功能

- **本机工具用量** — 自动读取 Claude Code、ChatGPT/Codex、Grok Build（原名 Cursor）、Gemini CLI、Antigravity、DeepSeek、Kimi、OpenCode、Qoder、WorkBuddy 及 Magpie、OpenCodex 网关的本机记录，展示 Token、请求数、缓存命中率、API 等值估算、热力图，支持按工具、模型或项目分组。
- **订阅额度与多账号** — 统一展示 ChatGPT、Claude、Gemini（Antigravity）、Grok、Grok Build、Kimi、MiniMax、Qoder 的各个时间窗口（5 小时、本周，以及 Claude Max 的 Fable、ChatGPT 的 Codex Spark 等，三个额度排一行）、储备额度、重置节奏与回本倍数；支持多把命名 API Key、本机多配置目录（`CODEX_HOME`、`CLAUDE_CONFIG_DIR`）、账号别名及多设备账号去重合并（换账号后，旧账号最后的读数标「已切换」保留 14 天），不托管登录凭证。
- **API 余额与花费** — 支持 DeepSeek、Kimi、Grok、Claude Admin、Qoder 组织 API 的官方余额/花费查询，以及 ChatGPT、Gemini、MiniMax 的只读 Key 校验。
- **实时监控与网页版** — 实时 Token/s 速率曲线、活跃会话列表、多种风格分享图，支持在手机或浏览器通过局域网、反代、Tailscale/WireGuard 或临时 Cloudflare 链接查看。模型、项目、会话和请求历史默认显示 5 条，点 **查看全部** 原地展开，点 **收起** 回到预览。
- **多设备汇总与自建 Hub** — 支持通过同步文件夹、WebDAV 或自建 [Starmeter Hub](docker/hub/README.md) 汇总多台 Mac、Windows、Linux 与无界面服务器的数据，并在统一网页看板查看。连接后，点首页的 **Hub 看板** 即可在浏览器查看，链接不附带上报 Key。管理入口保留在 **网络访问 → 多设备**。
- **自动语言与主题** — 默认跟随系统或浏览器语言（支持 **English**、**简体中文**、**繁體中文**，未覆盖的语言默认显示英文），内置浅色、深色与手绘风格。打开“允许折叠”后，工具卡片和订阅、API、服务行都收起，点一下就地展开，右侧箭头进入详情页。

## 安装

在 [最新发布页](https://github.com/timecatbit/starmeter/releases/latest) 下载对应文件，或通过包管理器安装：

| 平台 | 方式 | 说明 |
| --- | --- | --- |
| **macOS** *（推荐）* | SwiftBar 插件 | 先安装 [SwiftBar](https://github.com/swiftbar/SwiftBar)，下载 **Mac · SwiftBar plugin**，解压后运行 `python3 install.py` |
| **macOS** | 独立版 App | `brew install --cask timecatbit/tap/starmeter`，或下载 **Mac · Apple Silicon / Intel** DMG |
| **Windows** | 安装版 / 免安装版 | 下载 **Windows · Installer**（无需管理员权限）或 **Windows · Portable** ZIP |
| **Linux** | `.deb` / `AppImage` | `sudo apt install ./starmeter_*.deb`，或 `chmod +x starmeter-*.AppImage && ./starmeter-*.AppImage` |
| **仅命令行** | macOS & Linux | `brew install timecatbit/tap/starmeter-cli`（`.deb` 与 Windows 版已自带 `starmeter`） |
| **自建 Hub** | Docker / 源码 | 详见 [docker/hub/README.md](docker/hub/README.md)（含 Docker Compose、反代、更新与无界面服务器上报） |

> [!NOTE]
> macOS 独立版 DMG 暂未经过 Apple 公证，首次打开若被系统拦截，请在「系统设置 → 隐私与安全性 → 仍要打开」中放行；也可以先用 **SwiftBar 插件版**，面板与统计完全一致且无需放行步骤。

## 命令行

`starmeter` 与桌面端共用设置、连接与缓存：

```sh
starmeter                     # 今日总览：Summary、各工具与订阅额度
starmeter usage 7d            # 近 7 天用量与趋势（支持 today|yesterday|24h|7d|30d|week|month|all）
starmeter usage -g model -d   # 按 tool|model|project 分组并显示明细
starmeter quota               # 订阅额度与 API 余额及重置时间
starmeter usage 30d --json    # 供脚本使用的 JSON 输出
starmeter agent run           # 向自建 Hub 上报服务器用量（先运行 agent init 接入）
```

可用 `--device all|local|<名称>` 切换设备范围，用 `--lang en|zh|zh-Hant` 或 `STARMETER_LANG` 指定语言。

## 隐私

- **只读本机统计**：仅统计用量数字与项目文件夹名，绝不保存对话内容。
- **无中转服务器**：API Key 仅保存在本机 `600` 权限文件中（`keys/`）；多设备同步仅发往你自己的同步目录、WebDAV 或自建 Hub；上报 Hub 时账号只发单向指纹和别名（没起别名的只发地址开头几个字母，如 go7…），不发邮箱。
- **最小化联网**：仅请求你启用服务的官方接口，外加每日一次 GitHub 价格表与版本检查（可通过 `OCX_PRICING_UPDATES=0` / `OCX_SELF_UPDATES=0` 关闭）；有新版本时默认趁面板关着自动下载、校验并装好，可在「通用 → 自动更新 Starmeter」关掉（`.deb` 和 Windows 便携版不自动更新，只给出发布页链接）。
- **费用仅为估算**：费用按官方 API 公开单价估算，并非你的实际订阅账单。

## 开发

Rust 数据引擎（`crates/`）、Tauri 外壳（`app/src-tauri/`）与 Svelte 界面（`app/ui/`）：

```sh
python3 scripts/check.py     # 界面检查与构建、Rust 测试与 Python 一致性测试
python3 scripts/install.py   # 编译并安装到 SwiftBar
python3 scripts/package.py   # 打包发布压缩包
```

维护约定见 [AGENTS.md](AGENTS.md)，版本记录见 [CHANGELOG.md](CHANGELOG.md)。

## Star 趋势

<p align="center">
  <a href="https://github.com/timecatbit/starmeter/stargazers">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars-dark.svg">
      <img src="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars.svg" width="640" alt="Starmeter GitHub Star 趋势">
    </picture>
  </a>
</p>

## 许可

[MIT](LICENSE) © timecatbit。品牌图标归各自所有者，仅用于服务标识（[assets/logos/LICENSE](assets/logos/LICENSE)）。手绘风格中文字体霞鹜文楷采用 SIL OFL 1.1 许可（[app/ui/public/fonts](app/ui/public/fonts)）。
