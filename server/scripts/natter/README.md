<!-- @author kongweiguang -->
# 家宽 NAT 打洞中继（Natter）部署指南

把家宽网络中的 nnDesk 中继实例暴露到公网：Natter 在全锥型 NAT 下把内网端口
映射为随机外端口，并把「中继地址 + QAD 随机端口 + QAD 证书」整组上报给主服务端，
客户端随后即可直连家宽中继。主服务端保留内置中继兜底，家宽通告在 120s TTL
内才被采纳，失效自动回退。

## 拓扑

```text
                    ┌─ announce(整组) ──► 主服务端 (18080)
                    │                        │ health 整组下放
家宽机：Natter ─────┘                        ▼
  ├─ TCP 随机外端口 ─nftables─► 127.0.0.1:18443 客户端中继
  ├─ UDP 随机外端口 ─nftables─► 127.0.0.1:19000  QAD 地址发现
  └─ 家宽 server 实例 (18080) 提供 QAD 证书链（health 下放 relay_quic_cert_pem）

主服务端 ── devices-snapshot(管理令牌) ──► 家宽实例镜像表 (30s 轮询)
```

## 前置条件

- 家宽为全锥型（full-cone）NAT，且路由器/光猫无端口转发占用问题；Natter 以
  “目标端口测试”校验映射可用性，不可用会告警（日志 `!! Hole punching failed !!`）。
- Docker Compose；容器需 `--network host` + `NET_ADMIN`（nftables 转发在宿主机
  网络命名空间生效）。
- 主服务端已配置 `--relay-admin-token`（管理令牌），家宽侧三处令牌必须一致：
  主服务端通告端点、家宽实例镜像拉取、Natter 上报共用同一个令牌。

## 部署步骤

1. 复制示例并填写环境变量（`.env` 权限收紧为 0600，永不提交）：

   ```bash
   cp compose.example.yaml compose.yaml
   # .env: RELAY_ADMIN_TOKEN=... RELAY_MIRROR_URL=https://主服务端
   #       RELAY_ADMIN_URL=https://主服务端 DDNS_DOMAIN=你的DDNS域名(可选)
   ```

2. 启动：

   ```bash
   docker compose up -d --build
   docker compose logs -f nndesk-natter
   ```

   日志出现 `中继通告已上报: http://<外网>:<端口> QAD=<端口> HTTP 200`
   即通告生效；随后任何客户端拉一次 `GET /api/v1/health` 应看到
   `relay_url` 指向家宽随机端口、`relay_auth` 与主服务端模式一致。

3. 验证主服务端在 TTL 内整组采纳通告（预期 `relay_quic_port` 非空、
   `relay_quic_cert_pem` 为家宽实例证书），断开 Natter 后 120s 内自动回退内置中继。

## 脚本说明

| 文件 | 作用 |
| --- | --- |
| `natter.py` | 上游 Natter 单文件（GPLv3，与本仓一致），双通道顺序启动 |
| `entrypoint.sh` | 以 `nftables` 转发模式拉起 TCP(18443)/UDP(19000) 两路，并 60s 心跳续报 |
| `notify.sh` | Natter 回调落盘外端口；齐备后读本机 health 证书并向主服务端整组上报 |

### 关键设计约束

- **省略 `-b`**：不绑定业务端口，避免与 18443/19000 冲突；映射源端口由系统分配。
- **nftables 表名固定** `ip natter`：两路进程共享、初始化幂等，各删自有 handle；
  容器退出时 entrypoint 兜底整表清理。
- **顺序启动**：先 TCP 建立表结构，UDP 随后附加规则；任一路退出容器整体重启重打洞。
- **通告须齐备**：地址（TCP 外端口）与 QAD 端口（UDP 外端口）齐备才上报，
  半组通告不会覆盖主服务端已有新鲜通告。
- **证书来源**：家宽实例自身 `GET /api/v1/health` 的 `relay_quic_cert_pem`，
  实例自签证书自动生成并轮换；证书指纹须被客户端 QAD 校验接受（以通告为准）。
- **Phase 1 明文**：`RELAY_SCHEME=http`；Web HTTPS 页面会剔除跨主机明文地址并
  回退同源 `/relay`，不影响桌面/移动端。Phase 3 配置真实 TLS 后改 `https`
  并使用 `CertConfig::Manual`（灰云 DDNS + DNS-01）。

## 家宽实例要点

- `--relay-auth device --relay-mirror --relay-mirror-url <主服务端> --relay-admin-token <令牌>`：
  准入查本地镜像表（周期轮询主服务端全量快照），新设备最长延迟一个轮询周期生效；
  拉取失败保留旧镜像继续服务，窗口内新设备被 fail-closed 拒绝，客户端重连自愈。
- 家宽实例不需要保存账号库；注册模式固定 `closed`。
- 主服务端命令对应：`--relay-auth device --relay-admin-token <令牌>`，
  并保留内置中继（`18443`/QAD `19000`）作为兜底与 Web 同源入口。
