<!-- @author kongweiguang -->
# 家宽 NAT 打洞中继（Natter）部署指南

本文是 `server/scripts/natter/` 的简明说明；**完整生产部署流程（主服务端 + 认证 bootstrap + 家宽中继 + Windows 客户端）见 [../../docs/deploy-selfhosted.md](../../docs/deploy-selfhosted.md)**。

把家宽网络中的 nnDesk 中继实例暴露到公网：Natter 在全锥型 NAT 下把内网端口映射为随机外端口，并把「中继地址 + QAD 随机端口 + QAD 证书」整组上报给主服务端，客户端切换到该通告地址（或新登录时原策略为 `DefaultN0`）后即可直连家宽中继。主服务端保留内置中继兜底，家宽通告在 120s TTL 内才被采纳，失效后 health 自动回退。

## 拓扑

```text
                    ┌─ announce(整组) ──► 主服务端 (18080)
                    │                        │ health 整组下放
家宽机：Natter ─────┘                        ▼
  ├─ TCP 随机外端口 ─nftables─► 127.0.0.1:18443 客户端中继
  ├─ UDP 随机外端口 ─nftables─► 127.0.0.1:19000  QAD 地址发现
  └─ 家宽 server 实例 (127.0.0.1:18080) 提供 QAD 证书链（health 下放 relay_quic_cert_pem）

主服务端 ── devices-snapshot(管理令牌) ──► 家宽实例镜像表 (30s 轮询)
```

## 前置条件

- 家宽为全锥型（full-cone）NAT，且路由器/光猫无端口转发占用问题；Natter 以“目标端口测试”校验映射可用性，不可用会告警（日志 `!! Hole punching failed !!`）。
- 自备 DDNS 域名解析到家宽公网 IP（家宽实例 QAD 证书 SAN 需覆盖该域名）。
- Docker Compose；容器需 `network_mode: host` + `NET_ADMIN`（nftables 转发在宿主机网络命名空间生效）。
- 主服务端已完成账号创建与设备登记并启用 `RELAY_AUTH=device` + `RELAY_ADMIN_TOKEN`（见完整文档第 3 节）；家宽侧三处令牌必须一致：主服务端通告端点、家宽实例镜像拉取、Natter 上报共用同一个 `RELAY_ADMIN_TOKEN`。

## 快速启动

```bash
cd server/scripts/natter
cp compose.example.yaml compose.yaml
cp .env.example .env
chmod 600 .env
# 编辑 .env：RELAY_ADMIN_TOKEN、RELAY_MIRROR_URL、RELAY_ADMIN_URL、DDNS_DOMAIN 等
docker compose up -d --build
docker compose logs -f nndesk-home-relay nndesk-natter
```

日志出现 `中继通告已上报: http://<DDNS域名>:<随机TCP端口> QAD=<随机UDP端口> HTTP 200` 即通告生效；随后主服务端 `GET /api/v1/health` 应整组指向家宽中继，`relay_auth` 与主服务端一致。断开 Natter 后 120s 内 health 整组回退主服务端内置中继（已切到旧家宽地址的客户端不会自动重绑，需按当前通告地址在客户端重新一键切换；保持主服务端地址的客户端继续走内置中继）。

> 模板已为家宽实例设置 `NNDESK_SERVER_BIND=127.0.0.1:18080`：本机 API 仅回环可达，供 `notify.sh` 读取 QAD 证书；中继 `18443/tcp` 与 QAD `19000/udp` 仍由 Natter 转发对外服务。如确需局域网直连该 API，可删除该变量。

## 文件说明

| 文件 | 作用 |
| --- | --- |
| `compose.example.yaml` | 家宽实例 + Natter 两容器（host 网络）Compose 模板 |
| `.env.example` | 家宽实例与 Natter 共用环境变量模板 |
| `natter.py` | 上游 Natter 单文件（GPLv3，与本仓一致），双通道顺序启动 |
| `entrypoint.sh` | 以 `nftables` 转发模式拉起 TCP(18443)/UDP(19000) 两路，并按 `ANNOUNCE_HEARTBEAT_INTERVAL`（默认 60s）心跳续报 |
| `notify.sh` | Natter 回调落盘外端口；齐备后读本机 health 证书并向主服务端整组上报 |
| `Dockerfile` | 本地构建 Natter 容器镜像（python:3.12-slim + nftables） |

## 关键设计约束

- **省略 `-b`**：不绑定业务端口，避免与 18443/19000 冲突；映射源端口由系统分配。
- **nftables 表名固定** `ip natter`：两路进程共享、初始化幂等，各删自有 handle；容器退出时 entrypoint 兜底整表清理。
- **顺序启动**：先 TCP 建立表结构，UDP 随后附加规则；任一路退出容器整体重启重打洞。
- **通告须齐备**：地址（TCP 外端口）与 QAD 端口（UDP 外端口）齐备才上报，半组通告不会覆盖主服务端已有新鲜通告；两路 Natter 使用 `-r -q`，映射地址变化即退出并由 entrypoint（每秒检查子进程存活）整体退出容器、清空旧状态后重启，避免映射地址变化时的单路进程内重试或容器重启造成混报（目标端口关闭时的进程内重试仍可能有短暂窗口，随后自愈）。
- **证书来源**：家宽实例自身 `GET /api/v1/health` 的 `relay_quic_cert_pem`，实例自签证书自动生成并轮换；每次心跳从本机 health 重新读取，证书轮换后自动刷新通告。
- **Phase 1 明文**：`RELAY_SCHEME=http`；Web HTTPS 页面会剔除跨主机明文地址并回退同源 `/relay`，不影响桌面/移动端。Phase 3 配置真实 TLS 后改 `https` 并使用 `CertConfig::Manual`（灰云 DDNS + DNS-01）。

## 家宽实例要点

- `--relay-auth device --relay-mirror --relay-mirror-url <主服务端> --relay-admin-token <令牌>`：准入查本地镜像表（周期轮询主服务端全量快照），新设备最长延迟一个轮询周期（默认 30s）生效；拉取失败保留旧镜像继续服务，窗口内新设备被 fail-closed 拒绝，客户端重连自愈。
- 家宽实例不需要保存账号库；注册模式固定 `closed`。
- 主服务端命令对应：`--relay-auth device --relay-admin-token <令牌>`，并保留内置中继（`18443`/QAD `19000`）作为兜底与 Web 同源入口。
