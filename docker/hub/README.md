# Starmeter Hub 部署说明

`starmeter-hub` 是 Starmeter 的自建多设备汇总服务（单个程序，内置 SQLite 与同一套 Starmeter 网页版）：接收 Mac / Windows / Linux 桌面端和服务器 `starmeter agent` 的心跳与用量，也把其他设备的用量同步回桌面端合并。浏览器打开 Hub 先看总览：各台设备的在线状态与用量，点一台看它的统计；在「实时」页点一台看它的实时曲线和动态。平时每 10 秒报告状态，用量变化时上传。进入「实时」后，支持的设备每 2 秒报告速度；离开页面约 20 秒恢复。实时页 10 分钟没人操作会暂停，点一下继续；标签页进入管理模式后不暂停（从已连接的电脑点主页左上角的“Starmeter Hub”或“以管理模式打开网页看板”，或在实时页的暂停提示旁直接填上报 Key）。单台设备可以关闭实时：桌面端在“网络访问 → 多设备”里关掉“允许在 Hub 上实时查看”，命令行运行 `starmeter agent live off`（接入时也可加 `--no-live`），设置会一直保留。

## 端口、时区与 Key

- **协议与端口**：默认 HTTP 端口 `9870`，本身不带 TLS。
  - **放在反代后（Caddy / Nginx / Cloudflare Tunnel）**：只绑本机 `-p 127.0.0.1:9870:9870`。
  - **局域网或 Tailscale / WireGuard 直连**：改为 `-p 9870:9870`（Compose 里设 `STARMETER_HUB_BIND=0.0.0.0`），否则其他设备连不上 `http://<服务器IP>:9870`。
  - 直接运行二进制默认监听 `0.0.0.0:9870`，可用 `--listen <主机:端口>` 或 `STARMETER_HUB_LISTEN` 修改。
- **时区**：容器默认 UTC，建议加上 `-e TZ=Asia/Shanghai`（或你常用的时区）。浏览器里的时间与小时图会自动按查看者本地时区显示。
- **上报 Key（自动生成、重启不变）**：
  - 首次启动会自动生成一把 **上报 Key**（`agent-token`，权限 `0600`）存在数据目录，用于桌面端和 Linux 服务器连接并上报数据；重启或重建容器后保持不变，随时可用 `docker exec` 查看。
  - **网页看板默认直接打开**：浏览器访问 Hub 地址即可查看看板，无需输入 Key（如需加访问密码，设置环境变量 `STARMETER_HUB_VIEW_TOKEN`，之后打开看板要先输入这个密码）。

---

## 方式一：Docker 运行（推荐）

预构建镜像（支持 `linux/amd64`、`linux/arm64`）：

```text
ghcr.io/timecatbit/starmeter-hub:latest
```

### 一条命令启动

给本机反代用（只监听本机 127.0.0.1）：

```sh
docker run -d --name starmeter-hub --restart unless-stopped \
  -p 127.0.0.1:9870:9870 \
  -e TZ=Asia/Shanghai \
  -v starmeter-hub-data:/data \
  ghcr.io/timecatbit/starmeter-hub:latest
```

如果是局域网或 Tailscale / WireGuard 直连，把 `-p 127.0.0.1:9870:9870` 改成 `-p 9870:9870`。

### 使用 Docker Compose

新建一份 `docker-compose.yml`（使用 Docker 命名卷，避免宿主机空目录权限不对导致无法启动）：

```yaml
services:
  starmeter-hub:
    image: ghcr.io/timecatbit/starmeter-hub:latest
    container_name: starmeter-hub
    restart: unless-stopped
    ports:
      # 仅反代用写 127.0.0.1:9870:9870；局域网或 VPN 直连改成 9870:9870
      - "127.0.0.1:9870:9870"
    environment:
      TZ: Asia/Shanghai
    volumes:
      - starmeter-hub-data:/data

volumes:
  starmeter-hub-data:
```

启动：

```sh
docker compose up -d
```

### 查看、找回或更换上报 Key

首次启动日志会打印上报 Key；容器重建或升级后，随时通过容器直接读取：

```sh
docker exec starmeter-hub cat /data/agent-token   # 设备连接与上报 Key
```

- **更换 Key**：删除文件并重启容器即可重新生成（`docker exec starmeter-hub rm /data/agent-token && docker restart starmeter-hub`），或在环境变量里显式指定 `STARMETER_HUB_AGENT_TOKEN`（环境变量优先于文件）。
- **给网页看板加密码（可选）**：默认浏览器可直接打开看板；如需密码保护，在环境变量里设 `STARMETER_HUB_VIEW_TOKEN=<你的密码>`，打开看板时输入这个密码（不是上报 Key）。
- **仓库内本地构建镜像**：`docker compose -f docker/hub/docker-compose.yml up -d --build`（同目录 `.env` 可设 `STARMETER_HUB_PORT`、`STARMETER_HUB_BIND=0.0.0.0`、`TZ=Asia/Shanghai`）。

### 更新 Hub

Hub 不会自己更新。有新版本时，桌面 App 的“网络访问 → 多设备 → 自建 Hub”会写“Hub 可更新到 …”，管理模式下的网页看板顶部也会提示。记录和 Key 都在 `starmeter-hub-data` 卷里，更新不会丢。

用上面 `docker run` 启动的：

```sh
docker pull ghcr.io/timecatbit/starmeter-hub:latest
docker rm -f starmeter-hub
# 然后再运行一次“一条命令启动”里的 docker run
```

用 Docker Compose 的，在 `docker-compose.yml` 所在目录运行：

```sh
docker compose pull
docker compose up -d
```

想让它自己更新，可以交给定期检查新镜像的工具：

- 群晖 Container Manager、Unraid 等 NAS 系统自带的容器自动更新。
- Watchtower 的维护分支 [nickfedor/watchtower](https://github.com/nicholas-fedor/watchtower)。原版 containrrr/watchtower 已在 2025 年 12 月停止维护。下面这条只管 Hub，每天凌晨 4 点检查一次，更新后删掉旧镜像：

```sh
docker run -d --name watchtower --restart unless-stopped \
  -e TZ=Asia/Shanghai \
  -v /var/run/docker.sock:/var/run/docker.sock \
  nickfedor/watchtower --schedule "0 0 4 * * *" --cleanup starmeter-hub
```

---

## 方式二：从源码直接构建运行

需要 **Node.js 22+**（编译网页看板）和 **Rust 1.89+**；Debian / Ubuntu 还需先装 OpenSSL 开发依赖：

```sh
sudo apt update && sudo apt install -y pkg-config libssl-dev
```

在仓库根目录一条命令构建前端、编译并运行（首次启动自动生成上报 Key 并保存在 `./starmeter-hub-data/agent-token`）：

```sh
npm --prefix app ci && npm --prefix app run build && cargo build --release --locked -p starmeter-hub && ./target/release/starmeter-hub
```

常用参数与环境变量（全部可选）：

| 参数 | 环境变量 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `--listen <HOST:PORT>` | `STARMETER_HUB_LISTEN` | `0.0.0.0:9870` | 监听地址与端口 |
| `--data <DIR>` | `STARMETER_HUB_DATA` | `./starmeter-hub-data` | SQLite 数据库与 Key 保存目录 |
| `--heartbeat <SECS>` | `STARMETER_HUB_HEARTBEAT` | 10 秒 | 普通上报间隔，5–60 秒 |
| `--live-interval <SECS>` | `STARMETER_HUB_LIVE_INTERVAL` | 2 秒 | 实时上报间隔，0 关闭实时页 |
| `--agent-token <TOKEN>` | `STARMETER_HUB_AGENT_TOKEN` | 首次启动自动生成 | 设备上报 Key（优先于文件） |
| `--view-token <TOKEN>` | `STARMETER_HUB_VIEW_TOKEN` | 留空（无需密码） | 可选的网页看板访问密码 |

---

## 绑定域名与 HTTPS

公网使用请放在反代或隧道后提供 HTTPS：

### Caddy（自动签发证书）

```caddyfile
hub.example.com {
    reverse_proxy 127.0.0.1:9870
}
```

### Nginx

```nginx
server {
    listen 443 ssl http2;
    server_name hub.example.com;

    ssl_certificate     /path/to/fullchain.pem;
    ssl_certificate_key /path/to/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:9870;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        client_max_body_size 5m;
    }
}
```

也可以用 **Cloudflare Tunnel**（指向 `http://127.0.0.1:9870`），或在局域网 / **Tailscale / WireGuard** 里把容器端口绑到 `9870:9870` 后直连 `http://<服务器IP>:9870`。

电脑等待有人打开实时页时，Hub 会把一次心跳的回复留到最多 20 秒再发，所以反代等后端回复的时间要在 30 秒以上。常见反代的默认值都够：Nginx、群晖反向代理、Traefik 是 60 秒，Nginx Proxy Manager 是 90 秒，Cloudflare 和 Cloudflare Tunnel 是 125 秒，Caddy 不设上限。如果你把 `proxy_read_timeout`、Traefik 的 `readTimeout` 或 Caddy 的 `response_header_timeout` 改小了，别低于 30 秒。

---

## 接入设备与打开看板

1. **打开网页看板**：浏览器直接访问 `https://hub.example.com`（或 `http://<服务器IP>:9870`），已连接的桌面 App 也可以点主页左上角的“Starmeter Hub”（以管理模式打开），即可查看所有设备的在线状态、实时速度、用量统计、API 余额和订阅额度（未设 `STARMETER_HUB_VIEW_TOKEN` 时无需密码）。订阅和余额按账号合并，同一账号在几台电脑上只列一次；各台只上报账号的单向指纹和别名（没起别名时只有地址开头几个字母，如 go7…），不上报邮箱。
2. **Mac / Windows / Linux 桌面端**：打开 **网络访问 → 多设备 → 连接自建 Hub…**。地址就是浏览器里打开 Hub 看板的网址；**上报 Key** 可在已连上这个 Hub 的电脑上复制（网络访问 → 多设备 → 复制上报 Key），或看 Hub 首次启动的日志、用上面的 `docker exec` 命令查看。桌面端会上报本机数据，并把其他设备拉回面板合并或按单机查看。
3. **Linux / macOS 服务器命令行上报**：安装 `starmeter` 命令行后执行：

```sh
starmeter agent init --hub https://hub.example.com --token "<上报Key>" --name "prod-gpu-1"
starmeter agent install-service   # 生成 systemd / launchd 服务文件，并打印启用与启动命令
starmeter agent status            # 查看连接与上报状态
starmeter agent live off          # 不在 Hub 上实时查看这台（live on 恢复）
starmeter agent leave             # 从 Hub 移除本机、清除本地配置，并打印停用服务的命令
```

按 `install-service` 终端输出的命令启用并启动服务即可；它也接受 `--no-live`、`--interval`、`--usage-interval`，Linux 上加 `--system` 装成全系统服务。如需前台运行，直接执行 `starmeter agent run`。Mac 上已装 Starmeter App 并连着同一个 Hub 时，`agent run` 会等着，由 App 上报，不会重复。

4. **移除设备**：在已连接的桌面 App 里点 **网络访问 → 多设备 → 以管理模式打开网页看板**，或点主页左上角的 **Starmeter Hub**，点进这台设备，在右上角“⋯”里点“移除设备”（需要 Hub 6.0.48 或更新的版本；Hub 太旧时那里只写“打开网页看板”，两处打开的都是普通看板，没有管理权限）。用手机或别的浏览器时，点设备页右上角的锁形按钮“管理设备”（或实时页的暂停提示旁）粘贴上报 Key（电脑上 网络访问 → 多设备 → 复制上报 Key），Key 默认只对这个标签页有效，关掉就忘掉；勾上“在这台设备上记住”会一直记着，退出管理模式时才忘掉，公用电脑上别勾。有 Key 的标签页会标出“管理模式”，可以移除设备、实时不暂停；点“管理模式”旁的退出按钮就退出（没勾“记住”时关掉标签页也会退出）。在线的设备下次心跳会重新出现，先在那台电脑上断开 Hub 或运行 `starmeter agent leave`，再移除。
