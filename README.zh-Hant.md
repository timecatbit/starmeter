<p align="center">
  <img src="assets/starmeter.svg" width="88" height="88" alt="Starmeter">
</p>

<h1 align="center">Starmeter</h1>

<p align="center">
  在菜單欄、托盤、網頁與終端裡，一眼看清 AI 編程工具的用量、訂閱額度與 API 餘額。<br>
  本地優先、免費開源，數據留在你自己的設備。
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>繁體中文</b> · <a href="https://timecatbit.github.io/starmeter/">網站</a> · <a href="#安裝">安裝</a> · <a href="#命令行">命令行</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh-Hant/home-dark.png">
    <img src="docs/images/zh-Hant/home-light.png" width="260" alt="Starmeter 主頁">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh-Hant/subscription-dark.png">
    <img src="docs/images/zh-Hant/subscription-light.png" width="260" alt="訂閱額度">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh-Hant/live-dark.png">
    <img src="docs/images/zh-Hant/live-light.png" width="260" alt="實時監控">
  </picture>
</p>

---

## 核心功能

- **本機工具用量** — 自動讀取 Claude Code、ChatGPT/Codex、Grok Build（原名 Cursor）、Gemini CLI、Antigravity、DeepSeek、Kimi、OpenCode、Qoder、WorkBuddy 及 Magpie、OpenCodex 網關的本機記錄，展示 Token、請求數、緩存命中率、API 等值估算、熱力圖，支持按工具、模型或項目分組。
- **訂閱額度與多賬號** — 統一展示 ChatGPT、Claude、Gemini（Antigravity）、Grok、Grok Build、Kimi、MiniMax、Qoder 的各個時間窗口（5 小時、本週，以及 Claude Max 的 Fable、ChatGPT 的 Codex Spark 等，三個額度排一行）、儲備額度、重置節奏與回本倍數；支持多把命名 API Key、本機多配置目錄（`CODEX_HOME`、`CLAUDE_CONFIG_DIR`）、賬號別名及多設備賬號去重合併（換賬號後，舊賬號最後的讀數標「已切換」保留 14 天），不托管登錄憑證。
- **API 餘額與花費** — 支持 DeepSeek、Kimi、Grok、Claude Admin、Qoder 組織 API 的官方餘額/花費查詢，以及 ChatGPT、Gemini、MiniMax 的只讀 Key 校驗。
- **實時監控與網頁版** — 實時 Token/s 速率曲線、活躍會話列表、多種風格分享圖，支持在手機或瀏覽器通過局域網、反代、Tailscale/WireGuard 或臨時 Cloudflare 鏈接查看。模型、項目、會話和請求歷史默認顯示 5 條，點 **查看全部** 原地展開，點 **收起** 回到預覽。
- **多設備匯總與自建 Hub** — 支持通過同步文件夾、WebDAV 或自建 [Starmeter Hub](docker/hub/README.md) 匯總多台 Mac、Windows、Linux 與無界面服務器的數據，並在統一網頁看板查看。連接後，點首頁的 **Hub 看板** 即可在瀏覽器查看，鏈接不附帶上報 Key。管理入口保留在 **網絡訪問 → 多設備**。
- **自動語言與主題** — 默認跟隨系統或瀏覽器語言（支持 **English**、**簡體中文**、**繁體中文**，未覆蓋的語言默認顯示英文），內置淺色、深色與手繪風格。打開“允許折疊”後，工具卡片和訂閱、API、服務行都收起，點一下就地展開，右側箭頭進入詳情頁。

## 安裝

在 [最新發佈頁](https://github.com/timecatbit/starmeter/releases/latest) 下載對應文件，或通過包管理器安裝：

| 平台 | 方式 | 說明 |
| --- | --- | --- |
| **macOS** *（推薦）* | SwiftBar 插件 | 先安裝 [SwiftBar](https://github.com/swiftbar/SwiftBar)，下載 **Mac · SwiftBar plugin**，解壓後運行 `python3 install.py` |
| **macOS** | 獨立版 App | `brew install --cask timecatbit/tap/starmeter`，或下載 **Mac · Apple Silicon / Intel** DMG |
| **Windows** | 安裝版 / 免安裝版 | 下載 **Windows · Installer**（無需管理員權限）或 **Windows · Portable** ZIP |
| **Linux** | `.deb` / `AppImage` | `sudo apt install ./starmeter_*.deb`，或 `chmod +x starmeter-*.AppImage && ./starmeter-*.AppImage` |
| **僅命令行** | macOS & Linux | `brew install timecatbit/tap/starmeter-cli`（`.deb` 與 Windows 版已自帶 `starmeter`） |
| **自建 Hub** | Docker / 源碼 | 詳見 [docker/hub/README.md](docker/hub/README.md)（含 Docker Compose、反代、更新與無界面服務器上報） |

> [!NOTE]
> macOS 獨立版 DMG 暫未經過 Apple 公證，首次打開若被系統攔截，請在「系統設置 → 隱私與安全性 → 仍要打開」中放行；也可以先用 **SwiftBar 插件版**，面板與統計完全一致且無需放行步驟。

## 命令行

`starmeter` 與桌面端共用設置、連接與緩存：

```sh
starmeter                     # 今日總覽：Summary、各工具與訂閱額度
starmeter usage 7d            # 近 7 天用量與趨勢（支持 today|yesterday|24h|7d|30d|week|month|all）
starmeter usage -g model -d   # 按 tool|model|project 分組並顯示明細
starmeter quota               # 訂閱額度與 API 餘額及重置時間
starmeter usage 30d --json    # 供腳本使用的 JSON 輸出
starmeter agent run           # 向自建 Hub 上報服務器用量（先運行 agent init 接入）
```

可用 `--device all|local|<名稱>` 切換設備範圍，用 `--lang en|zh|zh-Hant` 或 `STARMETER_LANG` 指定語言。

## 隱私

- **只讀本機統計**：僅統計用量數字與項目文件夾名，絕不保存對話內容。
- **無中轉服務器**：API Key 僅保存在本機 `600` 權限文件中（`keys/`）；多設備同步僅發往你自己的同步目錄、WebDAV 或自建 Hub；上報 Hub 時賬號只發單向指紋和別名（沒起別名的只發地址開頭幾個字母，如 go7…），不發郵箱。
- **最小化聯網**：僅請求你啟用服務的官方接口，外加每日一次 GitHub 價格表與版本檢查（可通過 `OCX_PRICING_UPDATES=0` / `OCX_SELF_UPDATES=0` 關閉）；有新版本時默認趁面板關著自動下載、校驗並裝好，可在「通用 → 自動更新 Starmeter」關掉（`.deb` 和 Windows 便攜版不自動更新，只給出發佈頁鏈接）。
- **費用僅為估算**：費用按官方 API 公開單價估算，並非你的實際訂閱賬單。

## 開發

Rust 數據引擎（`crates/`）、Tauri 外殼（`app/src-tauri/`）與 Svelte 界面（`app/ui/`）：

```sh
python3 scripts/check.py     # 界面檢查與構建、Rust 測試與 Python 一致性測試
python3 scripts/install.py   # 編譯並安裝到 SwiftBar
python3 scripts/package.py   # 打包發佈壓縮包
```

維護約定見 [AGENTS.md](AGENTS.md)，版本記錄見 [CHANGELOG.md](CHANGELOG.md)。

## Star 趨勢

<p align="center">
  <a href="https://github.com/timecatbit/starmeter/stargazers">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars-dark.svg">
      <img src="https://raw.githubusercontent.com/timecatbit/starmeter/stars/stars.svg" width="640" alt="Starmeter GitHub Star 趨勢">
    </picture>
  </a>
</p>

## 許可

[MIT](LICENSE) © timecatbit。品牌圖標歸各自所有者，僅用於服務標識（[assets/logos/LICENSE](assets/logos/LICENSE)）。手繪風格中文字體霞鶩文楷採用 SIL OFL 1.1 許可（[app/ui/public/fonts](app/ui/public/fonts)）。
