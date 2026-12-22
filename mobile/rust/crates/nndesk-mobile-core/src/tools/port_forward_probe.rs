//! 手机本机 `127.0.0.1` 端口占用冲突检测、`< 1024` 特权端口智能规避推荐与 HTTP 预览 URL 推导。
//!
//! @author kongweiguang

use std::{collections::BTreeSet, sync::atomic::Ordering, time::Duration};

use nndesk_domain::PortMappingRule;
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    error::MobileError,
    tools::port_forward_worker::TunnelLiveMetrics,
    types::{MobileLocalPortCheck, MobilePortForwardTunnel, MobilePortTunnelState},
};

pub(crate) struct RunningListenerHandle {
    pub(crate) cancel: CancellationToken,
    pub(crate) accept_task: JoinHandle<()>,
}

pub(crate) struct TunnelRuntimeEntry {
    pub(crate) created_seq: u64,
    pub(crate) local_port: u16,
    pub(crate) state: MobilePortTunnelState,
    pub(crate) metrics: TunnelLiveMetrics,
    pub(crate) running: Option<RunningListenerHandle>,
}

pub(crate) fn map_tunnel_snapshot(
    rule: PortMappingRule,
    rt_opt: Option<&TunnelRuntimeEntry>,
) -> (u64, MobilePortForwardTunnel) {
    let Some(rt) = rt_opt else {
        return (
            u64::MAX,
            MobilePortForwardTunnel {
                rule_id: rule.id.to_string(),
                name: rule.name,
                bind_host: rule.bind_host,
                local_port: i32::from(rule.bind_port),
                remote_host: rule.target_host,
                remote_port: i32::from(rule.target_port),
                enabled: rule.enabled,
                state: MobilePortTunnelState::Stopped,
                active_connections: 0,
                total_connections: 0,
                bytes_tx: 0,
                bytes_rx: 0,
                local_url_hint: None,
                last_error: None,
            },
        );
    };
    let active = rt.metrics.active_connections.load(Ordering::Acquire) as i32;
    let total = rt
        .metrics
        .total_connections
        .load(Ordering::Relaxed)
        .min(i64::MAX as u64) as i64;
    let tx = rt
        .metrics
        .bytes_tx
        .load(Ordering::Relaxed)
        .min(i64::MAX as u64) as i64;
    let rx = rt
        .metrics
        .bytes_rx
        .load(Ordering::Relaxed)
        .min(i64::MAX as u64) as i64;
    let url_hint = if rule.enabled && rt.state == MobilePortTunnelState::Listening {
        infer_local_http_url_hint(&rule.name, rule.target_port, rt.local_port)
    } else {
        None
    };
    (
        rt.created_seq,
        MobilePortForwardTunnel {
            rule_id: rule.id.to_string(),
            name: rule.name,
            bind_host: rule.bind_host,
            local_port: i32::from(rt.local_port),
            remote_host: rule.target_host,
            remote_port: i32::from(rule.target_port),
            enabled: rule.enabled,
            state: rt.state,
            active_connections: active,
            total_connections: total,
            bytes_tx: tx,
            bytes_rx: rx,
            local_url_hint: url_hint,
            last_error: rt.metrics.error_snapshot(),
        },
    )
}

pub(crate) async fn stop_listener_handle(handle: RunningListenerHandle) {
    handle.cancel.cancel();
    let abort_handle = handle.accept_task.abort_handle();
    if tokio::time::timeout(Duration::from_millis(500), handle.accept_task)
        .await
        .is_err()
    {
        abort_handle.abort();
    }
}

/// 独立检测手机本机 `127.0.0.1` 指定端口可用性并推荐非特权空闲端口（纯本地探测，无需已连会话）。
pub fn check_local_tcp_port_standalone(
    preferred_port: i32,
    reserved_ports: &BTreeSet<u16>,
) -> MobileLocalPortCheck {
    if preferred_port <= 0 || preferred_port > 65535 {
        let suggested = find_free_unprivileged_port(18080, reserved_ports);
        return MobileLocalPortCheck {
            requested_port: preferred_port,
            available: false,
            suggested_port: i32::from(suggested),
            reason: Some(format!(
                "端口号需在 1024..65535 之间，已自动推荐空闲端口 {suggested}"
            )),
        };
    }
    if preferred_port < 1024 {
        let candidate_base = (preferred_port + 10_000).clamp(1024, 65000) as u16;
        let suggested = find_free_unprivileged_port(candidate_base, reserved_ports);
        return MobileLocalPortCheck {
            requested_port: preferred_port,
            available: false,
            suggested_port: i32::from(suggested),
            reason: Some(format!(
                "手机系统限制绑定 1024 以下特权端口（{preferred_port}），推荐使用 {suggested}"
            )),
        };
    }

    let port_u16 = preferred_port as u16;
    if !reserved_ports.contains(&port_u16) && is_local_port_bindable(port_u16) {
        return MobileLocalPortCheck {
            requested_port: preferred_port,
            available: true,
            suggested_port: preferred_port,
            reason: None,
        };
    }

    let next_start = port_u16.saturating_add(1).max(1024);
    let suggested = find_free_unprivileged_port(next_start, reserved_ports);
    MobileLocalPortCheck {
        requested_port: preferred_port,
        available: false,
        suggested_port: i32::from(suggested),
        reason: Some(format!(
            "本地端口 {preferred_port} 已被占用，推荐使用空闲端口 {suggested}"
        )),
    }
}

/// 判断目标服务是否为常见 HTTP/HTTPS 网页端口，生成手机浏览器一键打开预览 URL。
pub fn infer_local_http_url_hint(name: &str, remote_port: u16, local_port: u16) -> Option<String> {
    if matches!(remote_port, 443 | 8443) {
        return Some(format!("https://127.0.0.1:{local_port}"));
    }
    if matches!(
        remote_port,
        80 | 3000
            | 3001
            | 4000
            | 4173
            | 4200
            | 5000
            | 5173
            | 5174
            | 7860
            | 8000
            | 8080
            | 8081
            | 8088
            | 8123
            | 8888
            | 9000
            | 9090
    ) {
        return Some(format!("http://127.0.0.1:{local_port}"));
    }
    let lower = name.to_ascii_lowercase();
    if (lower.contains("web") || lower.contains("http"))
        && !lower.contains("ssh")
        && !lower.contains("mysql")
        && !lower.contains("redis")
        && !lower.contains("rdp")
    {
        return Some(format!("http://127.0.0.1:{local_port}"));
    }
    None
}

/// 在指定 Tokio Reactor 上绑定非阻塞 `127.0.0.1:<port>` 监听器并返回实际端口号。
pub(crate) fn bind_tokio_local_listener(
    rt_handle: &tokio::runtime::Handle,
    port: u16,
) -> Result<(TcpListener, u16), std::io::Error> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    std_listener.set_nonblocking(true)?;
    let bound_port = std_listener.local_addr()?.port();
    let _enter = rt_handle.enter();
    let tokio_listener = TcpListener::from_std(std_listener)?;
    Ok((tokio_listener, bound_port))
}

/// 解析端口映射规则 UUID 字符串。
pub(crate) fn parse_rule_uuid(raw: &str) -> Result<Uuid, MobileError> {
    Uuid::parse_str(raw.trim())
        .map_err(|err| MobileError::invalid_arg(format!("非法端口映射规则 ID `{raw}`：{err}")))
}

fn is_local_port_bindable(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn find_free_unprivileged_port(start: u16, reserved: &BTreeSet<u16>) -> u16 {
    let base = start.max(1024);
    for offset in 0..64u16 {
        let candidate = base.saturating_add(offset);
        if candidate >= 1024 && !reserved.contains(&candidate) && is_local_port_bindable(candidate)
        {
            return candidate;
        }
    }
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|sock| sock.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(18080)
}
