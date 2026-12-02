# Starmeter Hub 部署说明

`starmeter-hub` 是 Starmeter 的自建多端聚合服务端（单二进制 + 内置 SQLite + 内置网页看板）：接收 Mac / Windows / Linux 桌面端和无头 Linux 服务器 `starmeter agent` 的心跳与用量上报，同时把其他设备的用量同步回桌面面板合并展示。

## 协议与端口

- **协议**：纯 HTTP/1.1（默认不内置 TLS，适合放局域网、Tailscale/WireGuard，或放在反代后绑定自定义 HTTPS 域名）。
- **默认端口**：`9870`。
  - 直接运行二进制默认监听 `0.0.0.0:9870`，可用 `--listen <主机:端口>` 或环境变量 `STARMETER_HUB_LISTEN` 修改（如 `--listen 127.0.0.1:18080`）。
  - Docker Compose 默认映射 `127.0.0.1:9870:9870`，可在同目录 `.env` 里通过 `STARMETER_HUB_PORT` / `STARMETER_HUB_BIND` 修改。
- **鉴权**：
  - `STARMETER_HUB_AGENT_TOKEN`（`--agent-token`）：设备上报口令。未设置时，首次启动会自动生成高强度随机口令并持久化到 `<数据目录>/agent-token`（权限 `0600`），日志中会打印一次。
  - `STARMETER_HUB_VIEW_TOKEN`（`--view-token`）：可选的只读网页看板口令；留空时打开网页看板必须使用 `AGENT_TOKEN`（绝不匿名开放）。

---

## 方式一：Docker Compose（推荐）

每次发版时 GitHub Actions 会自动构建多架构镜像（`linux/amd64` + `linux/arm64`）并推送到 GHCR：

- `ghcr.io/timecatbit/starmeter-hub:latest`（或指定版本号如 `:6.0.34`）

`docker-compose.yml` 默认直接拉取该预构建镜像（无需在服务器上克隆整个源码库或安装 Rust）；如果需要从本地源码现编，在命令后加 `--build` 即可。

在仓库根目录或本目录创建 `.env`（可选）：

```env
# 自定义宿主机绑定地址与端口（默认 127.0.0.1:9870）
STARMETER_HUB_BIND=127.0.0.1
STARMETER_HUB_PORT=9870

# 上报口令（留空则首次启动自动生成并保存在 ./data/agent-token）
STARMETER_HUB_AGENT_TOKEN=换成长随机字符串

# 可选：独立的只读网页看板口令
STARMETER_HUB_VIEW_TOKEN=
```

启动服务：

```sh
docker compose -f docker/hub/docker-compose.yml up -d
```

查看首次自动生成的口令（如果 `.env` 里留空）：

```sh
cat docker/hub/data/agent-token
```

---

## 方式二：从源码直接构建运行

构建前提：**Rust 1.89+**；在 Debian / Ubuntu 等 Linux 服务器上还需先安装 OpenSSL 开发依赖：

```sh
sudo apt update && sudo apt install -y pkg-config libssl-dev
```

构建并运行：

```sh
cargo build --release --locked -p starmeter-hub
./target/release/starmeter-hub \
  --listen 127.0.0.1:9870 \
  --data ./starmeter-hub-data \
  --agent-token "<上报口令>" \
  --view-token "<只读看板口令>"
```

常用参数与环境变量：

| 参数 | 环境变量 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `--listen <HOST:PORT>` | `STARMETER_HUB_LISTEN` | `0.0.0.0:9870` | 监听地址与端口 |
| `--data <DIR>` | `STARMETER_HUB_DATA` | `./starmeter-hub-data` | SQLite 数据目录 |
| `--agent-token <TOKEN>` | `STARMETER_HUB_AGENT_TOKEN` | 自动生成并持久化 | 桌面端与探针上报口令 |
| `--view-token <TOKEN>` | `STARMETER_HUB_VIEW_TOKEN` | 同 `AGENT_TOKEN` | 网页看板只读口令 |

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
