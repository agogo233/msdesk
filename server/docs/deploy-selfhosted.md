<!-- @author kongweiguang -->
# nnDesk 自建部署与 Windows x64 客户端使用指南

本文将「主服务端（账号同步 + 内置中继）+ 家宽中继（Natter 随机端口打洞）+ Windows x64 客户端」的完整部署流程串成一套可直接照做的操作手册。所有域名、账号、令牌均为示例，请按实际环境替换。

- **目标拓扑**：公网 Linux 主机运行 `nndesk-server`（Docker Compose + Caddy 自动 HTTPS，镜像 `latest`），家宽 Linux 主机运行第二个 `nndesk-server` 实例 + Natter 负责高带宽中继；Windows 客户端只需填写主服务端地址。
- **相关文档**：接口契约见 [api.md](api.md)，服务端参数与端口表见 [../README.zh-CN.md](../README.zh-CN.md)，Natter 脚本说明见 [../scripts/natter/README.md](../scripts/natter/README.md)。

## 1. 拓扑与端口

```text
形态 A（必做）：主服务端 = API + 账号/设备簿 + 内置中继兜底
Windows 主控/被控 ── HTTPS/WSS 443 ──► Caddy ──► nndesk-server:18080
                   └─ UDP 19000(QAD) / 19001,19002(STUN) ──► 宿主机
形态 B（可选）：家宽中继 = 家宽 server 实例 + Natter
家宽 Natter ── nftables 随机外端口──► 127.0.0.1:18443(TCP 中继) / 19000(QAD UDP)
          └─ 每 60s POST /api/v1/relay/announce（整组：中继URL+QAD端口+QAD证书）
主服务端 ◄── devices-snapshot(30s 镜像设备簿) ── 家宽实例
/api/v1/health 在通告 TTL(默认 120s) 内整组下发家宽中继，超时自动回退内置中继
```

| 位置 | 端口 | 协议 | 用途 |
| --- | --- | --- | --- |
| 主服务端 | `80` | TCP | Caddy HTTP-01 校验与跳转（Caddy 模式） |
| 主服务端 | `443` | TCP | HTTPS API、设备同步、同源 `/relay`、`/web/` |
| 主服务端 | `443` | UDP | Caddy HTTP/3（建议放行） |
| 主服务端 | `19000` | UDP | 内置 Iroh QAD（证书固定 + 地址发现） |
| 主服务端 | `19001`、`19002` | UDP | 内置双端口 STUN |
| 主服务端 | `18080`、`18443` | TCP | 仅 Docker 内网可达，**Caddy 模式不要对公网放行** |
| 家宽主机 | 随机外端口 | TCP/UDP | Natter 映射到 `127.0.0.1:18443` / `127.0.0.1:19000`，由路由器 NAT 回程进站 |
| 家宽主机 | `18080` | TCP | 建议仅监听 `127.0.0.1:18080`（仅 Natter 读取本机 health 证书） |

> 普通 HTTP CDN 或仅 TCP 的 HTTPS 反向代理无法转发 UDP；主服务端的 UDP `19000`~`19002` 必须直达宿主机。

---

## 2. 主服务端部署（形态 A，必做）

### 2.1 前置条件

- Linux x86_64 主机，Docker 与 Docker Compose **≥ 2.24.4**（Caddy 覆盖文件使用 `!override`）。
- 域名（示例 `nndesk.example.com`）的 DNS `A`/`AAAA` 记录指向主服务端公网 IP。
- 云安全组与宿主机防火墙放行：`80/tcp`、`443/tcp`、`443/udp`、`19000:19002/udp`。以 ufw 为例：

```bash
ufw allow 80/tcp
ufw allow 443/tcp
ufw allow 443/udp
ufw allow 19000:19002/udp
```

- 仅在可信局域网试用且没有域名时，可改用 `compose.yaml`（不带 Caddy），在 `.env` 设 `NNDESK_HTTP_BIND=0.0.0.0:18080`、`PUBLIC_RELAY_URL=http://192.168.1.10:18080`，客户端填 `http://192.168.1.10:18080` 并放行 TCP `18080` 与 UDP `19000`~`19002`。**公网请勿使用明文 HTTP**（登录密码与 Bearer Token 会明文传输）。

### 2.2 准备部署文件

```bash
git clone https://github.com/agogo233/msdesk.git
cd msdesk/server
# 确认部署文件齐全
ls compose.yaml compose.caddy.yaml Caddyfile .env.example
```

### 2.3 创建 `.env`（权限 0600，永不提交）

首次启动推荐先使用 `RELAY_AUTH=none` 完成账号与设备登记，再切换为 `device`（原因见第 3 节）。

```bash
umask 077
INVITE_CODE="$(openssl rand -hex 16)"
RELAY_ADMIN_TOKEN="$(openssl rand -hex 16)"   # 供形态 B 家宽中继使用，妥善保存
cat > .env <<EOF
REGISTRATION_MODE=invite
INVITE_CODE=${INVITE_CODE}
NNDESK_DOMAIN=nndesk.example.com
NNDESK_VERSION=latest
# 首次联调：先 none；账号与设备登记完成后改为 device
RELAY_AUTH=none
# 形态 B 管理令牌（主服务端、家宽实例、Natter 三方必须一致）
RELAY_ADMIN_TOKEN=${RELAY_ADMIN_TOKEN}
RELAY_ANNOUNCEMENT_TTL_SECS=120
EOF
chmod 600 .env

# 记录邀请码与令牌，客户端注册与家宽部署时需要使用
grep -E '^(INVITE_CODE|RELAY_ADMIN_TOKEN)=' .env
```

字段说明：

- `REGISTRATION_MODE`：`invite`（推荐）/ `closed`（仅已有账号登录）/ `open`（开放注册）。`invite` 下 `INVITE_CODE` 为空会启动失败。
- `RELAY_AUTH`：中继转发准入，`none` 任意端点可连；`device` 仅设备簿中已登记且账号未禁用的端点可连（未知端点 fail-closed）；`token` 预留。邀请码**不是**中继访问控制。
- `RELAY_ADMIN_TOKEN`：启用 `POST /api/v1/relay/announce` 与 `GET /api/v1/relay/devices-snapshot` 管理端点；未设置时两端点返回 `403`。
- `NNDESK_VERSION=latest`：镜像仓库仅发布 `latest`；生产按第 2.6 步记录 digest 以便复现与回滚。

### 2.4 启动与验证

```bash
docker compose -f compose.yaml -f compose.caddy.yaml up -d --wait
docker compose -f compose.yaml -f compose.caddy.yaml ps
docker compose -f compose.yaml -f compose.caddy.yaml logs -f nndesk-server caddy
```

> 此后所有 Compose 命令（`ps`、`logs`、`pull`、`up`、`down`）都必须带 `-f compose.yaml -f compose.caddy.yaml`；省略 `compose.caddy.yaml` 会因缺少 `proxy` 网络导致服务离线。

验证健康接口：

```bash
curl -fsS https://nndesk.example.com/api/v1/health | jq '{
  relay_url,
  relay_quic_port,
  relay_auth,
  registration_mode,
  has_cert: (.relay_quic_cert_pem != null),
  nat_discovery: (.nat_discovery != null)
}'
```

预期（首次启动、`RELAY_AUTH=none`）：`relay_url="https://nndesk.example.com"`、`relay_quic_port=19000`、`relay_auth="none"`、`registration_mode="invite"`、`has_cert=true`、`nat_discovery=true`。

验证 HTTP 跳转与 captive portal 探测：

```bash
curl -sI http://nndesk.example.com/generate_204 | head -n 5   # 由 Caddy 直通服务端，返回 204 与 X-Iroh-Response
```

### 2.5 数据目录与备份

命名卷 `nndesk_data` 挂载到 `/data`，包含 SQLite 数据库（运行期伴随 `-wal`/`-shm`）与自动签发的 QAD 证书组（含权限 `0600` 的 `relay-qad-key.pem`）。备份/恢复覆盖**整个 `/data`**。

```bash
# 备份（先停服务获得一致的 SQLite WAL 快照）
docker compose -f compose.yaml -f compose.caddy.yaml stop nndesk-server
docker run --rm \
  --volumes-from "$(docker compose -f compose.yaml -f compose.caddy.yaml ps -aq nndesk-server)" \
  -v "$PWD":/backup alpine tar -czf /backup/nndesk-data-backup.tar.gz -C /data .
docker compose -f compose.yaml -f compose.caddy.yaml start nndesk-server

# 恢复（会清空当前 /data）
docker compose -f compose.yaml -f compose.caddy.yaml stop nndesk-server
docker run --rm \
  --volumes-from "$(docker compose -f compose.yaml -f compose.caddy.yaml ps -aq nndesk-server)" \
  -v "$PWD":/backup alpine sh -c 'rm -rf /data/* && tar -xzf /backup/nndesk-data-backup.tar.gz -C /data'
docker compose -f compose.yaml -f compose.caddy.yaml start nndesk-server
```

### 2.6 升级、回滚与 digest 锁定

```bash
# 升级：先备份，再拉取并重建
docker compose -f compose.yaml -f compose.caddy.yaml pull
docker compose -f compose.yaml -f compose.caddy.yaml up -d --wait

# 记录当前运行镜像 digest
docker image inspect ghcr.io/agogo233/msdesk-server:latest \
  --format '{{index .RepoDigests 0}}'
```

生产建议固定 digest：新建 `compose.pin.yaml`：

```yaml
services:
  nndesk-server:
    image: ghcr.io/agogo233/msdesk-server@sha256:<digest>
```

之后统一使用 `docker compose -f compose.yaml -f compose.caddy.yaml -f compose.pin.yaml ...`。回滚时把 digest 改回旧值再 `up -d --wait`。**绝不要执行 `down -v`**（会删除数据卷）。

---

## 3. 创建账号并登记设备（启用 `device` 认证前必做）

`RELAY_AUTH=device` 只允许设备簿中已登记的 `endpoint_id` 连接中继，且为 fail-closed。账号登录/注册、设备登记与心跳都走 HTTPS API，不依赖中继，因此按下面顺序可以安全完成初始化。

### 3.1 客户端注册账号与登录

1. 在一台 Windows 客户端安装并启动 nnDesk（见第 5 节）。点击标题栏右上角**用户图标**（tooltip「账号与设备同步」）进入「账号与同步」。
2. 在「自建服务器地址」填 `https://nndesk.example.com`，切到「注册新账号」，填用户名、密码与 `.env` 中的 `INVITE_CODE`，点「注册并登录」。
   - 服务端 `403 registration_closed` 表示当前关闭注册；`403 invite_code_invalid` 表示邀请码错误。
3. 在其余 Windows 设备（以及可选的 Android/iOS/Web 客户端）上填写同一服务器地址并「登录」同一账号。
4. 每台设备登录后会做两件事：
   - 把本机 `endpoint_id` 通过 `POST /api/v1/devices/register` 登记到账号设备簿，并每 30s 发心跳；
   - 拉取 `/api/v1/health` 发现自建中继；若当前中继策略为默认 `DefaultN0`，桌面/被控端会自动切换并持久化为 `Custom`（该服务器通告的中继地址）。未自动切换时，在「账号与同步」点「一键切换自建中继」，或到「设置 → 网络」点「切换至该自建中继」。

**一台 Windows 设备的 endpoint 数量说明**：

- 安装并启用系统服务 `NNDeskHostService` 时：桌面端以 `role=controller` 登记一个 endpoint（同时进入同账号免密主控白名单），桌面端会把登录会话推送给系统服务，系统服务再以 `role=host` 登记另一个 endpoint（真正被远控的永久在线节点）。→ **一台装服务的 Windows 机有 2 个 endpoint，都会出现在设备簿中**。
- 便携版未启用系统服务时：桌面端自身以 `role=host` 登记。
- Android/iOS：登录后以 `role=controller` 登记。
- Web：登录后把浏览器自身 endpoint 以 `role=controller` 登记。

### 3.2 核对已登记设备

在主服务端（或任意装有 `curl`/`jq` 的机器）执行：

```bash
SERVER="https://nndesk.example.com"
read -r -s NNDESK_PASSWORD   # 输入账号密码后回车（不回显、不进历史）
TOKEN=$(jq -n --arg u '<账号>' --arg p "$NNDESK_PASSWORD" \
    '{username:$u,password:$p}' \
  | curl -fsS -X POST "$SERVER/api/v1/auth/login" \
      -H 'content-type: application/json' -d @- \
  | jq -r .token)
unset NNDESK_PASSWORD

# 默认只返回 host；带 include_controllers=true 才包含控制器节点
curl -fsS "$SERVER/api/v1/devices?include_controllers=true" \
  -H "Authorization: Bearer $TOKEN" \
  | jq -r '.devices[] | [.role, .os, .name, .endpoint_id] | @tsv'
```

核对要点：

- 每台需要走中继的 Windows 设备应出现：`controller` + `host`（装服务）或单个 `host`（无服务便携版）；手机/网页为 `controller`。
- 若某设备缺失：在客户端重新点「立即同步设备」或重启桌面/系统服务，等待 30s 心跳后再核对。
- 多账号场景：只有账号未禁用的已登记端点才放行；把某账号 `disabled` 后其已登记端点将被拒绝。

### 3.3 切换 `RELAY_AUTH=device`

确认设备簿无误后，在主服务端修改 `.env`：

```dotenv
RELAY_AUTH=device
```

重建并验证：

```bash
docker compose -f compose.yaml -f compose.caddy.yaml up -d --force-recreate --wait nndesk-server
curl -fsS https://nndesk.example.com/api/v1/health | jq '{relay_url, relay_quic_port, relay_auth}'
# 预期 relay_auth 为 "device"
```

- 客户端无需重新登录：已连通中继的端点由服务端按 `endpoint_id` 放行；未登记端点会被拒绝（fail-closed）并限速，客户端重连/重新登录登记后自愈。
- 若出现大范围中继被拒，先临时回退 `RELAY_AUTH=none` 重建定位缺失的 endpoint，再改回 `device`。

### 3.4 移除/解绑设备

丢失或不再使用的设备可立即移除（同时移出同账号免密白名单）：

```bash
curl -fsS -X DELETE "$SERVER/api/v1/devices/<endpoint_id>" \
  -H "Authorization: Bearer $TOKEN"
```

家宽实例的镜像表会在下一个轮询周期（默认 30s）同步删除该 endpoint，主服务端在下次客户端连接时立即拒绝。

---

## 4. 家宽中继 + Natter 部署（形态 B，可选增强）

### 4.1 前置条件

- 家宽 Linux 主机，Docker 与 Docker Compose，能访问主服务端 HTTPS 域名。
- **全锥型（full-cone）NAT**：Natter 通过目标端口测试校验映射可用性，失败时日志出现 `!! Hole punching failed !!`。非全锥型 NAT 请放弃形态 B，保留形态 A 内置中继即可。
- 一个 DDNS 域名（示例 `home.example.com`）解析到家宽公网 IP，并随 IP 变化更新。家宽实例的 QAD 自签证书 SAN 来自 `PUBLIC_RELAY_URL` 主机名与 `PUBLIC_RELAY_QUIC_HOST`；不使用域名会随公网 IP 变化出现证书 SAN 错配。
- 家宽主机端口 `18080`、`18443`、`19000`、`19001`、`19002` 空闲（server 实例用 host 网络占用）；建议家宽实例 API 仅监听回环（模板已配置 `NNDESK_SERVER_BIND=127.0.0.1:18080`），Natter 仍可通过 nftables 把公网随机端口转发到 `127.0.0.1:18443`（中继 TCP）与 `127.0.0.1:19000`（QAD UDP）。

### 4.2 主服务端确认

主服务端 `.env` 需保持：

```dotenv
RELAY_AUTH=device
RELAY_ADMIN_TOKEN=<32位十六进制令牌>
RELAY_ANNOUNCEMENT_TTL_SECS=120
```

修改后重建（Caddy 模式带两个 `-f`）：

```bash
docker compose -f compose.yaml -f compose.caddy.yaml up -d --force-recreate --wait nndesk-server
```

### 4.3 家宽主机部署

```bash
git clone https://github.com/agogo233/msdesk.git
cd msdesk/server/scripts/natter
cp compose.example.yaml compose.yaml
cp .env.example .env
chmod 600 .env
# 编辑 .env，逐项填写：
#   RELAY_ADMIN_TOKEN  = 与主服务端 .env 中 RELAY_ADMIN_TOKEN 完全一致
#   RELAY_MIRROR_URL   = https://nndesk.example.com
#   RELAY_ADMIN_URL    = https://nndesk.example.com
#   DDNS_DOMAIN        = home.example.com（必填）
#   HOME_API_URL       = http://127.0.0.1:18080
#   RELAY_SCHEME       = http
#   RELAY_MIRROR_INTERVAL_SECS = 30
#   ANNOUNCE_HEARTBEAT_INTERVAL = 60
vi .env
```

启动（Natter 镜像在本地构建，无需另推送镜像）：

```bash
docker compose up -d --build
docker compose logs -f nndesk-home-relay nndesk-natter
```

`compose.yaml` 中已设置：

- 家宽实例：`NNDESK_SERVER_REGISTRATION_MODE=closed`、`NNDESK_SERVER_RELAY_AUTH=device`、`NNDESK_SERVER_RELAY_MIRROR=true`、`NNDESK_SERVER_RELAY_MIRROR_URL=${RELAY_MIRROR_URL}`、`NNDESK_SERVER_RELAY_ADMIN_TOKEN=${RELAY_ADMIN_TOKEN}`、`NNDESK_SERVER_PUBLIC_RELAY_URL=${RELAY_SCHEME:-http}://${DDNS_DOMAIN}`、`NNDESK_SERVER_PUBLIC_RELAY_QUIC_HOST=${DDNS_DOMAIN}`、`NNDESK_SERVER_BIND=127.0.0.1:18080`。
- Natter 容器：`network_mode: host`、`cap_add: [NET_ADMIN]`，env `RELAY_ADMIN_TOKEN`、`RELAY_ADMIN_URL`、`HOME_API_URL`、`DDNS_DOMAIN`、`RELAY_SCHEME`、`ANNOUNCE_HEARTBEAT_INTERVAL`。

> `compose.yaml` 中 `DDNS_DOMAIN` 为必填项（`${DDNS_DOMAIN:?...}`）；家宽实例的 QAD 证书 SAN、通告的 `relay_url` 主机名与 Natter 上报主机共用该域名，请勿留空。`NNDESK_SERVER_BIND=127.0.0.1:18080` 只限制家宽实例的 HTTP API 监听回环（`notify.sh` 读本机 `/api/v1/health` 证书使用），不影响 `relay_bind`（`18443/tcp`）与 `relay_quic_bind`（`19000/udp`）经 Natter 打洞对外服务；如确实需要局域网直连家宽实例 API，可从 `compose.yaml` 删除该变量。

### 4.4 验证家宽中继生效

1. Natter 日志应出现（可能需等待几十秒）：

```text
中继通告已上报: http://home.example.com:<随机TCP端口> QAD=<随机UDP端口> HTTP 200
```

2. 主服务端 health 应整组切换为家宽中继：

```bash
curl -fsS https://nndesk.example.com/api/v1/health | jq '{
  relay_url,
  relay_quic_port,
  relay_auth,
  cert_head: (.relay_quic_cert_pem // "" | split("\n")[0])
}'
```

预期：`relay_url` 指向 `http://home.example.com:<随机TCP端口>`，`relay_quic_port` 为随机 UDP 端口，证书为家宽实例签发（与主服务端内置证书不同），`relay_auth="device"`；通告生效期间 `nat_discovery.stun_sites` 为空数组，QAD 条目整组指向家宽地址。

3. 验证家宽实例镜像表已同步主服务端设备簿（家宽实例镜像存放在独立表，**不要**用家宽本机的 `/api/v1/relay/devices-snapshot` 校验，该接口查询的是账号设备表，家宽实例不保存账号库）：

在**家宽机**查看镜像同步日志（每 `RELAY_MIRROR_INTERVAL_SECS` 秒一轮）：

```bash
cd /path/to/msdesk/server/scripts/natter   # 替换为家宽机实际路径
docker compose logs --tail=200 nndesk-home-relay | grep -E "设备镜像(首轮|周期)同步成功"
# 预期类似：设备镜像周期同步成功，已整表替换本地镜像 ... written_devices=N
```

在**主服务端**对比设备快照条数（`devices-snapshot` 全局限流 120 次/分钟，勿循环请求）：

```bash
cd /path/to/msdesk/server   # 替换为主服务端实际部署目录
TOKEN_ADMIN="$(grep '^RELAY_ADMIN_TOKEN=' .env | cut -d= -f2-)"
curl -fsS https://nndesk.example.com/api/v1/relay/devices-snapshot \
  -H "Authorization: Bearer $TOKEN_ADMIN" | jq '.devices | length'
# 预期与家宽实例日志中的 written_devices 一致（新登记设备最长延迟一个轮询周期）
```

4. 验证 TTL 自动回退（可选，建议正式上线前做一次）：

```bash
cd /path/to/msdesk/server/scripts/natter   # 替换为家宽机实际路径（若当前已在该目录可省略）
docker compose stop nndesk-natter
sleep 130
curl -fsS https://nndesk.example.com/api/v1/health | jq '{relay_url, relay_quic_port}'
# 预期 health 整组回退为主服务端内置中继（relay_url=https://nndesk.example.com、relay_quic_port=19000）
docker compose start nndesk-natter
```

> **客户端中继切换说明（重要）**：服务端会在通告 TTL 内整组通告家宽地址并在过期后整组回退，但已登录客户端**不会自动把已保存的 `Custom` 中继 URL 替换为新的通告地址**（自动切换仅在登录时原策略为 `DefaultN0` 时发生；当前 `Custom` URL 与通告 URL 不匹配时，客户端忽略该中继的 QAD/证书提示并继续使用已保存地址）。
>
> - 首次启用形态 B：已切到 `Custom(https://nndesk.example.com)` 的客户端会继续走主服务端内置中继（仍可用）；要改走家宽中继，请在桌面端「账号与同步」点「一键切换自建中继」，或到「设置 → 网络」点「切换至该自建中继」。之后界面显示「已启用自建中继（UDP <随机端口> P2P 打洞就绪）」。
> - Natter 重启更换随机外端口或 TTL 过期回退后：原本指向旧家宽地址的客户端不会自动重绑，需再次按当前通告的 `relay_url` 执行一键切换（回退到主服务端地址后即可恢复经内置中继连接）；证书随 Natter 每 60s 心跳从家宽实例 health 重新读取，但仅在客户端 `Custom` 地址与通告 URL 匹配时生效。
> - 移动端同样不会自动替换已有 `Custom` 中继地址，可按当前通告地址手动切换；Web 端在 HTTPS 下会剔除跨主机明文 `http://` 中继地址并回退主服务端同源 `/relay`（见 Phase 1 说明）。

### 4.5 限制与注意事项

- **Phase 1 为明文 `http` 中继 URL**：端到端内容仍由 Iroh QUIC（TLS 1.3）端到端加密，中继层无法解密；但中继 HTTP/WS 连接本身未走 TLS。桌面端、移动端可用；**Web 页面会剔除跨主机明文中继地址，回退到主服务端同源 `/relay`（即内置中继）**。
- **新设备延迟**：家宽实例准入查本地镜像表，新登记设备最长延迟 `RELAY_MIRROR_INTERVAL_SECS`（默认 30s）在家宽中继放行；期间该设备经家宽中继连接会被 fail-closed 拒绝，客户端重连自愈。若拉取主服务端快照失败，家宽实例保留旧镜像继续服务。
- **Natter 重启与重打洞**：两路 Natter 以 `-r -q` 运行，映射地址变化或进程退出时容器整体重启并重新打洞（外端口可能变化）；entrypoint 每秒检查子进程存活，容器启动时先清空旧的 TCP/UDP 外端口与 IP 状态文件，两路新回调齐备后才整组上报，避免**映射地址变化时的单路进程内重试**与容器重启造成混报。`docker compose restart`/`stop && start` 同理。（目标端口关闭时的进程内重试仍可能触发短暂的单路回调整组上报窗口，随后会自愈。）
- **host 网络端口与 STUN**：家宽实例占用宿主 `18080/18443/19000/19001/19002`，避免同机其他服务冲突；Natter 只映射 `18443/tcp`（中继）与 `19000/udp`（QAD）两路，家宽机的 STUN 端口不对外映射。通告生效期间主服务端 `/api/v1/health` 的 `nat_discovery.stun_sites` 为空数组（顶层 `relay_stun_ports` 仍为主服务端端口），QAD 条目整组指向家宽实例。
- **Natter 容器能力**：需要 host 网络与 `NET_ADMIN`；nftables 表名固定 `ip natter`，容器退出时 entrypoint 兜底清理，异常退出后如怀疑残留可 `sudo nft delete table ip natter` 后重启容器。

---

## 5. Windows x64 客户端获取与使用

### 5.1 获取安装包

当前 release workflow 的「Publish GitHub Release」job 为禁用状态，产物在 Actions artifact 中（每次重新触发 `release-desktop.yml` 会生成新 run）：

```bash
# 查看最近成功的桌面发布 run
gh run list -R agogo233/msdesk --workflow release-desktop.yml --limit 5

# 下载指定 run 的 Windows 产物（浏览器可在 Actions → NNDesk Release → 对应 run → Artifacts 下载）
gh run download <RUN_ID> -R agogo233/msdesk -n release-windows-x86_64
```

截至 2026-12-24，成功 run `51528814495` 的 `release-windows-x86_64` 对应版本 `0.1.41`，解压后包含：

- `nnDesk-v0.1.41-windows-x86_64-setup.exe`（管理员安装包，Inno Setup）
- `nnDesk-v0.1.41-windows-x86_64-portable.zip`（免安装便携包）

**默认服务器地址**：桌面/移动发布 workflow 均会读取仓库 Secret `NNDESK_DEFAULT_SERVER_URL` 并在编译期注入为首次启动的默认服务器地址（当前 Secret 已配置并进入构建）。已有本地偏好配置的客户端不会被覆盖；如需修改默认地址，在 GitHub `Settings → Secrets and variables → Actions` 更新 `NNDESK_DEFAULT_SERVER_URL`（规范写法、无末尾斜杠）后重新 dispatch `release-desktop.yml`（移动端为 `release-mobile.yml`）。

### 5.2 安装与系统服务

推荐 `setup.exe`：

1. 右键以管理员身份运行 `nnDesk-v0.1.41-windows-x86_64-setup.exe`，通过 UAC。
2. 安装器安装 `nnDesk.exe`（主控/被控界面）与 `nndesk-host.exe`，并自动注册、启动 Windows 系统服务 `NNDeskHostService`（配置根 `C:\ProgramData\nnDesk\host`），用于 **UAC 提权窗口、锁屏、注销后仍可被控**；同时添加防火墙规则允许局域网直连（DirectLan）与服务入站。
3. 若仓库在构建时配置了 GitHub Actions **Variables** `NNDESK_VDD_DRIVER_URL` 与 `NNDESK_VDD_DRIVER_SHA256`（`Settings → Secrets and variables → Actions → Variables`，两者必须同时配置），安装包会一并带入 MttVDD 虚拟显示器驱动，可在「设置 → 驱动」启用与管理。

> 升级安装时，若升级前服务处于运行态会自动恢复启动；若你此前在设置中手动停用过系统服务，安装器会尊重停用状态而不强行启动。

便携版：

1. 解压 `nnDesk-v0.1.41-windows-x86_64-portable.zip`，直接运行 `nnDesk.exe`（需要锁屏/UAC 穿透时再启用系统服务）。
2. 启用系统服务：在「设置 → 常规」启动后台系统服务；或以管理员身份执行：

```powershell
.\nndesk-host.exe --install-service --config-root "C:\ProgramData\nnDesk\host"
# 卸载
.\nndesk-host.exe --uninstall-service
```

数据隔离：release 桌面端配置在 `%USERPROFILE%\.nndesk`（debug 构建为 `~/.nndesk-dev`，可用 `NNDESK_CONFIG_ROOT` 覆盖）；系统服务使用 `C:\ProgramData\nnDesk\host`。

### 5.3 连接自建服务器并启用自建中继

1. 启动 `nnDesk.exe`，点击标题栏右上角**用户图标**（tooltip「账号与设备同步」）进入「账号与同步」页。
2. 在「自建服务器地址」填 `https://nndesk.example.com`（若 CI 注入的默认地址正确会自动预填）。
   - 到「设置 → 网络」点「保存地址」与「测试连通性」，应显示延迟、中继状态与 `UDP 19000`，结果中带 `注册模式：invite`（账号页切到「注册新账号」后状态徽章显示「邀请注册」）。
3. 首次使用点「注册新账号」，填用户名、密码与邀请码（主服务端 `grep '^INVITE_CODE=' .env`），点「注册并登录」；已有账号直接登录。
4. 登录成功后客户端自动拉取 `/api/v1/health`：
   - 若原中继策略为默认 N0，会自动切换为自建私有中继并持久化；「账号与同步」卡片显示「已启用自建中继（UDP <端口> P2P 打洞就绪）」。
   - 若显示「检测到服务器内置自建中继，当前尚未启用」，点击**「一键切换自建中继」**；也可在「设置 → 网络」点「切换至该自建中继」。
   - 注意：若手动设置过中继策略为 `Disabled` 或其他 `Custom` 地址，自动切换不会覆盖，请手动改回。
5. 形态 B 生效时主服务端 health 的 `relay_url` 指向家宽中继：
   - 若客户端当前仍是 `Custom(https://nndesk.example.com)`（此前切到了主服务端内置中继），不会自动替换为家宽地址，仍继续走主服务端内置中继；要改走家宽中继，需按第 4.4 节说明在「账号与同步」或「设置 → 网络」点一键切换。Natter 换端口或回退后同样需要手动重新切换。
   - 若客户端刚好在新登录时原策略为 `DefaultN0`，会直接自动切换为当前通告的地址（可能是家宽地址）。

### 5.4 作为被控端（其他设备连接本机）

1. 确认后台系统服务运行（「设置 → 常规」显示服务状态；`setup.exe` 安装默认已启动）。被控时会出现防采集悬浮胶囊/托盘提示。
2. 配置访问凭证（可组合）：
   - **同账号免密**：登录同一自建账号后，同账号主控设备在 `controller_endpoint_ids` 白名单中，可直接连接（装服务的被控机由系统服务以 `host` 身份在线，桌面端自身 `controller` 身份进入白名单）。
   - **临时协助凭证**：打开「快速连接」页左卡「本机协助凭证」，点**「复制分享口令」**（格式含 `nnDesk 快速连接`、`票据：nnd1:...`、`验证码：6 位`）发给对方；也可分别复制「本机协助票据 (Iroh P2P)」与「6 位临时验证码」。
   - **无人值守密码**：在「设置 → 安全」设置无人值守密码，适合重启后锁屏/无人值守连接。
   - 「快速连接」左卡可切换入站接入开关；暂停后外部临时验证码与无人值守密码失效，仅同账号/已授权受信任设备可连。
3. 需要锁屏/息屏仍可被控：启用系统服务；需要息屏或扩展屏：在「设置 → 驱动」启用虚拟显示驱动（安装包内置驱动时）。

### 5.5 作为主控端（用本机控制远端 Windows）

- **同账号设备**：左侧边栏「我的设备」列出已同步的受控主机（在线状态与系统图标），点击即可连接（同账号受信任设备免密）。
- **快速连接/远程协助**：「快速连接」页顶部输入框粘贴对端发来的完整分享口令（自动拆填票据与验证码），或填入 `nnd1:...` 协助票据 / `EndpointId` + 6 位临时验证码 / 无人值守密码，回车发起连接。
- **局域网**：同一链路设备出现在「局域网附近设备 (mDNS)」卡片，可直接连接（需对端凭证）。
- 会话内可用远程终端、文件传输/拖放、双向文件剪贴板、端口映射、隐私黑屏、锁定远端输入、ViewOnly 观看等；连接异常时到「设置 → 网络」展开「链路诊断」查看中继/QAD/STUN 状态。

---

## 6. 端到端验收清单

1. 主服务端：`curl https://nndesk.example.com/api/v1/health` 返回 `relay_url`、`relay_quic_port=19000`、`relay_quic_cert_pem`、`nat_discovery`；切认证后 `relay_auth="device"`。
2. Windows 客户端：「设置 → 网络」测试连通性成功；注册/登录成功；「账号与同步」显示「已启用自建中继」。
3. 设备簿：`GET /api/v1/devices?include_controllers=true` 能看到每台 Windows 设备的 `controller` + `host` endpoint。
4. 两台 Windows 设备登录同一账号互相出现在「我的设备」并可免密远控；其中一台切手机热点（跨公网）仍可连接。
5. 阻断主服务端 UDP `19000`~`19002` 仅保留 443/TCP：连接退化为纯中继仍可用（验证兜底）。
6. 被控机锁屏或弹出 UAC 窗口时主控仍可操作（验证系统服务与虚拟显示驱动）。
7. 形态 B：Natter 上报后主服务端 health 切换为家宽随机端口/家宽证书，`nat_discovery.stun_sites` 为空；家宽实例日志显示 `设备镜像周期同步成功，已整表替换本地镜像`（`written_devices=N`）且与主服务端 `devices-snapshot` 条数一致；停止 Natter 后 120s 内 health 整组回退内置中继（relay_url=https://nndesk.example.com、relay_quic_port=19000）；重新启动 Natter 后新随机端口重新通告。
8. 客户端中继切换：在 health 通告家宽中继时，桌面端「账号与同步」点「一键切换自建中继」后状态变为「已启用自建中继（UDP <随机端口>）」并可正常远控；Natter 换端口/TTL 回退后需再次一键切换回当前通告地址（若客户端保持 `Custom(https://nndesk.example.com)` 则始终经主服务端内置中继可用）。

---

## 7. 常见问题排查

| 现象 | 原因与处理 |
| --- | --- |
| 注册 `403 registration_closed` | `.env` 的 `REGISTRATION_MODE=closed`；改为 `invite` 并填 `INVITE_CODE` 后按部署命令重建 |
| 注册 `403 invite_code_invalid` | 邀请码缺失/错误；`grep '^INVITE_CODE=' .env` 查看；注意限流退避 |
| Caddy 无法签发证书 | 域名 DNS 未指向本机、80/443 被占用或云防火墙拦截；`docker compose ... logs caddy` |
| 客户端只有纯中继、无 QAD/STUN | 检查云安全组与宿主机防火墙 UDP `19000`/`19001`/`19002`；`PUBLIC_RELAY_URL` 必须是公网域名（进入 QAD 证书 SAN）；外部 UDP 端口有转换时配 `NNDESK_SERVER_PUBLIC_RELAY_QUIC_PORT` / `NNDESK_SERVER_PUBLIC_STUN_PORTS` |
| `RELAY_AUTH=device` 后中继被拒 | 该客户端 `endpoint_id` 未登记到主服务端设备簿（或账号已禁用）。重新登录/「立即同步设备」/重启系统服务；用第 3.2 节 curl 核对；可临时切 `none` 重建定位 |
| 切 `device` 后新设备连不上家宽中继 | 家宽实例镜像表最多延迟 `RELAY_MIRROR_INTERVAL_SECS`（默认 30s）；确认主服务端 `RELAY_ADMIN_TOKEN` 与家宽 `.env` 一致、`RELAY_MIRROR_URL` 可达；客户端重连自愈 |
| Natter 日志 `!! Hole punching failed !!` | 家宽不是全锥型 NAT 或路由/光猫限制；放弃形态 B，使用主服务端内置中继（形态 A）或改用有固定公网端口的主机 |
| Natter 未上报 / health 未切换 | 查看 `docker compose logs nndesk-natter`：是否两路外端口齐备、`RELAY_ADMIN_TOKEN` 是否一致、`RELAY_ADMIN_URL` 是否可达；家宽实例 health 是否已生成 `relay_quic_cert_pem`；compose 报 `DDNS_DOMAIN 未设置` 时先在 `.env` 填好 DDNS 域名 |
| 家宽实例日志 `设备镜像周期同步失败` | 检查主服务端 URL、管理令牌一致性与网络；失败时保留旧镜像继续服务，5 分钟限频告警 |
| 家宽中继 120s 后总是回退内置中继 | 心跳续报失败或 Natter 容器重启循环；检查 `docker compose logs nndesk-natter`、宿主网络/防火墙与 Natter 进程 |
| 客户端 Web 仍走内置中继 | 形态 B Phase 1 为 `http`，浏览器 HTTPS 页面会剔除跨主机明文地址并回退同源 `/relay`；属预期行为，桌面/移动端在切换后可直接使用家宽中继 |
| 家宽实例 `18080` 局域网不可访问 | 模板设置了 `NNDESK_SERVER_BIND=127.0.0.1:18080`（仅回环，供 Natter 读取 health）；如确需局域网访问该 API 可删除该变量后重建 |
| Windows 锁屏/UAC 不可控 | 未安装/未运行 `NNDESKHostService`；`setup.exe` 安装默认启用，便携版需在「设置 → 常规」启用或管理员执行 `--install-service --config-root "C:\ProgramData\nnDesk\host"` |
| 客户端仍显示 N0/未走自建中继 | 「设置 → 网络」确认中继策略为 `Custom` 且地址为服务器当前通告的 `relay_url`；`Disabled` 或其他 `Custom` 不会自动覆盖；形态 B 换端口/TTL 回退后需重新一键切换 |
| 默认服务器地址未预填 | 检查仓库 Secret `NNDESK_DEFAULT_SERVER_URL` 是否设置为目标 `https://` 地址；修改后重新触发 `release-desktop.yml`。既有安装保留已保存地址：直接在界面「自建服务器地址」修改，或关闭客户端后仅删除 `%USERPROFILE%\.nndesk\ui_preferences.json`（切勿删除整个 `.nndesk` 目录，其中还有设备身份、加密凭据与会话；系统服务配置在 `C:\ProgramData\nnDesk\host` 不受影响） |

---

## 8. 日常运维速查

- **轮换邀请码**：`umask 077` 下改 `.env` 的 `INVITE_CODE`，仅重建服务：`docker compose -f compose.yaml -f compose.caddy.yaml up -d --force-recreate --wait nndesk-server`（已有账号与会话保留）。
- **轮换家宽管理令牌**：重新 `openssl rand -hex 16` 生成，同步更新主服务端 `.env`、家宽 `.env` 与 Natter 环境变量，重建两端（先改主服务端再改家宽侧）。家宽实例与 Natter 使用同一 `RELAY_ADMIN_TOKEN`。
- **备份**：主服务端与家宽实例的 `/data` 卷都要备份（含 SQLite 与 QAD 私钥/证书），`.env` 单独保管且保持 `0600`。
- **检查服务健康**：主服务端 `docker compose -f compose.yaml -f compose.caddy.yaml ps`、`logs`；家宽 `docker compose ps`、`logs -f nndesk-natter`；客户端「设置 → 网络」链路诊断。
