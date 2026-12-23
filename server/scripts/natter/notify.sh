#!/bin/sh
# @author kongweiguang
# Natter 回调与外部中继通告脚本。
#
# Natter 以 `<protocol> <inner_ip> <inner_port> <outer_ip> <outer_port>` 调用本脚本；
# 本脚本按 inner_port 归档两路随机外端口，齐备后读取家宽实例健康接口中的 QAD
# 证书链，经 `POST /api/v1/relay/announce` 向主服务端整组上报（地址+QAD端口+证书），
# 主服务端在通告 120s TTL 内把整组下放给客户端，超时自动回退内置中继。
# entrypoint 以 `reannounce` 参数周期重入本脚本续期。
set -eu

STATE_DIR="${NATTER_STATE_DIR:-/run/natter}"
mkdir -p "$STATE_DIR"

TCP_INNER_PORT="${TCP_INNER_PORT:-18443}"
UDP_INNER_PORT="${UDP_INNER_PORT:-19000}"

# 必填变量：管理令牌须与主服务端 --relay-admin-token 一致。
: "${RELAY_ADMIN_TOKEN:?RELAY_ADMIN_TOKEN 未设置，无法向主服务端通告}"
# 主服务端 API 基址（家宽实例不在同一台机器时填公网/内网可达地址）。
ADMIN_URL="${RELAY_ADMIN_URL:-http://127.0.0.1:18080}"
# 家宽实例自身 API 基址（读取 QAD 证书链的 health 来源；同机部署同为 18080）。
HOME_API_URL="${HOME_API_URL:-http://127.0.0.1:18080}"
# 对外域名（DDNS）；未设置时使用 Natter 回报的外网 IP。
DDNS_DOMAIN="${DDNS_DOMAIN:-}"
# 中继 URL 协议：Phase 1 明文 http，Phase 3 配置真实 TLS 证书后改为 https。
RELAY_SCHEME="${RELAY_SCHEME:-http}"

# 向主服务端上报当前齐备的整组通告；证书通过本机 health 实时读取（重试至就绪）。
announce() {
    tcp_port="$(cat "$STATE_DIR/tcp_outer_port")"
    udp_port="$(cat "$STATE_DIR/udp_outer_port")"
    outer_ip="$(cat "$STATE_DIR/outer_ip")"
    host="${DDNS_DOMAIN:-$outer_ip}"
    relay_url="${RELAY_SCHEME}://${host}:${tcp_port}"

    HOME_API_URL="$HOME_API_URL" ADMIN_URL="$ADMIN_URL" \
    RELAY_ADMIN_TOKEN="$RELAY_ADMIN_TOKEN" \
    RELAY_URL="$relay_url" RELAY_QUIC_PORT="$udp_port" \
    python3 - <<'PYEOF'
import json
import os
import time
import urllib.request

home_api = os.environ["HOME_API_URL"].rstrip("/")
admin_url = os.environ["ADMIN_URL"].rstrip("/")
token = os.environ["RELAY_ADMIN_TOKEN"]

# 读取家宽实例 health 中的当前 QAD 证书链；实例未就绪（证书尚未生成）时重试至多 ~60s。
cert_pem = None
last_err = None
for _ in range(30):
    try:
        with urllib.request.urlopen(home_api + "/api/v1/health", timeout=5) as resp:
            payload = json.load(resp)
        cert_pem = payload.get("relay_quic_cert_pem")
        if cert_pem and "BEGIN CERTIFICATE" in cert_pem:
            break
    except Exception as err:  # noqa: BLE001 - 脚本内重试逻辑，最终失败统一报错
        last_err = err
    time.sleep(2)
if not cert_pem or "BEGIN CERTIFICATE" not in cert_pem:
    raise SystemExit(f"读取家宽实例 QAD 证书失败（health 未就绪）: {last_err}")

body = json.dumps({
    "relay_url": os.environ["RELAY_URL"],
    "relay_quic_port": int(os.environ["RELAY_QUIC_PORT"]),
    "relay_quic_cert_pem": cert_pem,
}).encode()
request = urllib.request.Request(
    admin_url + "/api/v1/relay/announce",
    data=body,
    headers={
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
    },
    method="POST",
)
with urllib.request.urlopen(request, timeout=10) as resp:
    print(f"中继通告已上报: {os.environ['RELAY_URL']} QAD={os.environ['RELAY_QUIC_PORT']} HTTP {resp.status}")
PYEOF
}

if [ "${1:-}" = "reannounce" ]; then
    # 周期续期：两路外端口齐备才上报，避免半组通告覆盖主服务端的新鲜通告。
    if [ -f "$STATE_DIR/tcp_outer_port" ] && [ -f "$STATE_DIR/udp_outer_port" ]; then
        announce
    fi
    exit 0
fi

# Natter 回调参数：<protocol> <inner_ip> <inner_port> <outer_ip> <outer_port>
protocol="$1"
inner_port="$3"
outer_ip="$4"
outer_port="$5"

case "$protocol:$inner_port" in
  tcp:${TCP_INNER_PORT})
    printf '%s' "$outer_port" > "$STATE_DIR/tcp_outer_port"
    ;;
  udp:${UDP_INNER_PORT})
    printf '%s' "$outer_port" > "$STATE_DIR/udp_outer_port"
    ;;
  *)
    echo "忽略无关映射: protocol=$protocol inner_port=$inner_port" >&2
    exit 0
    ;;
esac
printf '%s' "$outer_ip" > "$STATE_DIR/outer_ip"

# 两路齐备后整组上报；未齐备等待另一路 Natter 回调触发。
if [ -f "$STATE_DIR/tcp_outer_port" ] && [ -f "$STATE_DIR/udp_outer_port" ]; then
    announce
fi
