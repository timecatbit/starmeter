# Starmeter Hub 部署说明

`starmeter-hub` 是 Starmeter 的自建多端聚合服务端（单二进制 + 内置 SQLite + 内嵌同一套 Starmeter 网页版）：接收 Mac / Windows / Linux 桌面端和无头 Linux 服务器 `starmeter agent` 的心跳与用量上报，同时把其他设备的用量同步回桌面面板合并展示。浏览器打开 Hub 地址即可看到与「在手机上看」同一套 Starmeter 网页版（外加多台设备的在线状态与切换栏）。

## 协议与端口

- **协议**：纯 HTTP/1.1（默认不内置 TLS，适合放局域网、Tailscale/WireGuard，或放在反代后绑定自定义 HTTPS 域名）。
- **默认端口**：`9870`。
  - 直接运行二进制默认监听 `0.0.0.0:9870`，可用 `--listen <主机:端口>` 或环境变量 `STARMETER_HUB_LISTEN` 修改（如 `--listen 127.0.0.1:18080`）。
  - Docker Compose 默认映射 `127.0.0.1:9870:9870`，可在同目录 `.env` 里通过 `STARMETER_HUB_PORT` / `STARMETER_HUB_BIND` 修改。
- **鉴权**：
  - `STARMETER_HUB_AGENT_TOKEN`（`--agent-token`）：设备上报口令。未设置时，首次启动会自动生成高强度随机口令并持久化到 `<数据目录>/agent-token`（权限 `0600`），日志中会打印一次。
  - `STARMETER_HUB_VIEW_TOKEN`（`--view-token`）：可选的只读网页看板口令；留空时打开网页看板必须使用 `AGENT_TOKEN`（绝不匿名开放）。

---

## 方式一：Docker 直接运行（推荐）

预构建多架构镜像地址（支持 `linux/amd64` + `linux/arm64`，每次发版自动推送）：

```text
ghcr.io/timecatbit/starmeter-hub:latest
```

无需手动写密钥，也无需克隆仓库——**首次启动会自动生成随机密钥并持久化保存**（类似 Komari，重启不变）：

### 一条命令直接启动

```sh
docker run -d --name starmeter-hub --restart unless-stopped \
  -p 127.0.0.1:9870:9870 \
  -v starmeter-hub-data:/data \
  ghcr.io/timecatbit/starmeter-hub:latest
```

查看自动生成的密钥（桌面端、Linux 探针和网页看板共用）：

```sh
docker logs starmeter-hub
```

### 使用 Docker Compose

在服务器上新建一份 `docker-compose.yml`：

```yaml
services:
  starmeter-hub:
    image: ghcr.io/timecatbit/starmeter-hub:latest
    container_name: starmeter-hub
    restart: unless-stopped
    ports:
      # 如需改端口，把左边的 9870 改成你想要的端口；公网访问请配合反代上 HTTPS
      - "127.0.0.1:9870:9870"
    volumes:
      - ./data:/data
```

启动并查看自动生成的密钥：

```sh
docker compose up -d
cat ./data/agent-token
```

### 在仓库内从源码本地构建镜像

如果你已克隆本仓库并想自己从源码构建镜像（同目录可选放 `.env` 改 `STARMETER_HUB_PORT` / `STARMETER_HUB_BIND`）：

```sh
docker compose -f docker/hub/docker-compose.yml up -d --build
```

---

## 方式二：从源码直接构建运行

构建前提：**Rust 1.89+**；在 Debian / Ubuntu 等 Linux 服务器上还需先安装 OpenSSL 开发依赖：

```sh
sudo apt update && sudo apt install -y pkg-config libssl-dev
```

构建并直接运行（无需传密钥，首次启动自动生成并打印密钥，同时保存在 `./starmeter-hub-data/agent-token`；如需内嵌同一套网页版，需 Node.js 22+ 先编前端）：

```sh
npm --prefix app ci && npm --prefix app run build && cargo build --release --locked -p starmeter-hub && ./target/release/starmeter-hub
```

如需自定义端口或数据目录，只需加上 `--listen` / `--data`（例如 `./target/release/starmeter-hub --listen 127.0.0.1:18080`）。

常用参数与环境变量（全部可选）：

| 参数 | 环境变量 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `--listen <HOST:PORT>` | `STARMETER_HUB_LISTEN` | `0.0.0.0:9870` | 监听地址与端口 |
| `--data <DIR>` | `STARMETER_HUB_DATA` | `./starmeter-hub-data` | SQLite 数据与密钥保存目录 |
| `--agent-token <TOKEN>` | `STARMETER_HUB_AGENT_TOKEN` | 首次启动自动生成并持久化 | 自定义上报口令（一般无需填写） |
| `--view-token <TOKEN>` | `STARMETER_HUB_VIEW_TOKEN` | 同自动生成的口令 | 可选：单独的只读网页看板口令 |

---

## 绑定自定义域名与 HTTPS

Hub 本身使用 HTTP 协议；公网访问请放在反向代理或内网穿透后面，用你自己的域名提供 HTTPS：

### Caddy（自动签发 HTTPS 证书）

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

也可以直接使用 **Cloudflare Tunnel**（将 Public Hostname 指向 `http://127.0.0.1:9870`）或 **Tailscale / WireGuard** 内网直连（如 `http://100.x.y.z:9870`）。

---

## 接入设备与打开看板

1. **浏览器查看网页看板**：打开 `https://hub.example.com`（或 `http://<服务器IP>:9870`），输入 `VIEW_TOKEN`（或 `AGENT_TOKEN`）即可查看所有设备的在线状态、实时输出、用量统计、API 余额和订阅额度。
2. **Mac / Windows / Linux 桌面端**：打开 **设置 → Hub → 自建 Hub → 连接自建 Hub…**，填入 Hub 地址（如 `https://hub.example.com` 或 `http://192.168.1.10:9870`）和上报口令。桌面端会自动上报本机数据，并把其他设备拉回面板合并或按单机切换查看。
3. **无头 Linux / macOS 服务器探针**：安装 `starmeter` 命令行后执行：

```sh
starmeter agent init --hub https://hub.example.com --token "<上报口令>" --name "prod-gpu-1"
starmeter agent install-service   # 自动安装并启动 systemd / launchd 后台服务
starmeter agent status            # 查看连接与上报状态
```

如需在前台运行或由 tmux / 自定义 supervisor 托管，执行 `starmeter agent run` 即可。
