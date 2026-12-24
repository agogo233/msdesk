#!/bin/sh
# @author kongweiguang
# 家宽中继打洞入口：顺序启动 TCP/UDP 两路 Natter（nftables 转发），
# 并以 60s 周期经 notify.sh 向主服务端续报中继通告（120s TTL 内保持新鲜）。
#
# 约束：省略 Natter 的 -b 绑定端口（避免与 18443/19000 冲突）；
# 两路进程共享 nftables 表 `ip natter`，初始化幂等，退出时各删自有规则；
# 容器退出时兜底整表清理，避免残留 DNAT 规则劫持后续流量。
set -eu

# 转发目标固定为本机回环上的家宽实例端口（host 网络）。
TCP_INNER_PORT="${TCP_INNER_PORT:-18443}"
UDP_INNER_PORT="${UDP_INNER_PORT:-19000}"
HEARTBEAT_INTERVAL="${ANNOUNCE_HEARTBEAT_INTERVAL:-60}"
STATE_DIR="${NATTER_STATE_DIR:-/run/natter}"
export TCP_INNER_PORT UDP_INNER_PORT NATTER_STATE_DIR="$STATE_DIR"

# 每次启动先清空上一轮外端口/外网 IP 状态，避免容器重启后旧 UDP 端口与新 TCP 端口混报。
mkdir -p "$STATE_DIR"
rm -f "$STATE_DIR/tcp_outer_port" "$STATE_DIR/udp_outer_port" "$STATE_DIR/outer_ip"

pids=""

cleanup() {
    # 先终止两路 Natter 让其删除自有 nftables 规则，再兜底清理整表。
    for pid in $pids; do
        kill "$pid" 2>/dev/null || true
    done
    for pid in $pids; do
        wait "$pid" 2>/dev/null || true
    done
    nft delete table ip natter 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# 顺序启动：先 TCP 路径建立 nftables 表，UDP 路径随后加入自有规则。
# 附加 -q：映射地址变化时 Natter 进程退出，由本容器整体重启并清空状态后两路重新打洞，
# 避免单路进程内重试写出新旧端口混合的整组通告。
python3 /natter.py -m nftables -t 127.0.0.1 -p "$TCP_INNER_PORT" -e /notify.sh -r -q &
pids="$pids $!"

python3 /natter.py -u -m nftables -t 127.0.0.1 -p "$UDP_INNER_PORT" -e /notify.sh -r -q &
pids="$pids $!"

# 心跳续报：每秒检查两路进程是否存活，任一路退出即整体退出（≤1s 感知），
# 交由容器重启策略清空状态后重打洞；到达心跳间隔时向主服务端续报当前整组通告。
# sleep 放入后台并 wait，保证 SIGTERM 立即打断等待、及时执行 trap 清理
# （前台 sleep 会让 trap 阻塞到心跳周期结束，可能超出 stop_grace_period 被 SIGKILL）。
while :; do
    elapsed=0
    while [ "$elapsed" -lt "$HEARTBEAT_INTERVAL" ]; do
        sleep 1 &
        sleep_pid=$!
        wait "$sleep_pid" || true
        for pid in $pids; do
            kill -0 "$pid" 2>/dev/null || exit 1
        done
        elapsed=$((elapsed + 1))
    done
    /notify.sh reannounce || echo "中继通告续报失败，将在下个周期重试" >&2
done
