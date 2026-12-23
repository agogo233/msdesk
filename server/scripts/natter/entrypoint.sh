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
export TCP_INNER_PORT UDP_INNER_PORT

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
python3 /natter.py -m nftables -t 127.0.0.1 -p "$TCP_INNER_PORT" -e /notify.sh -r &
pids="$pids $!"

python3 /natter.py -u -m nftables -t 127.0.0.1 -p "$UDP_INNER_PORT" -e /notify.sh -r &
pids="$pids $!"

# 心跳续报：任一路 Natter 退出即整体退出，交由容器重启策略拉起重打洞。
# sleep 放入后台并 wait，保证 SIGTERM 立即打断等待、及时执行 trap 清理
# （前台 sleep 会让 trap 阻塞到心跳周期结束，可能超出 stop_grace_period 被 SIGKILL）。
while :; do
    sleep "$HEARTBEAT_INTERVAL" &
    sleep_pid=$!
    wait "$sleep_pid" || true
    for pid in $pids; do
        kill -0 "$pid" 2>/dev/null || exit 1
    done
    /notify.sh reannounce || echo "中继通告续报失败，将在下个周期重试" >&2
done
