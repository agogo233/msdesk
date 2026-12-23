//! 容器健康探针：基于生产依赖发起本地 HTTP/1.1 `GET /api/v1/health`，不启动数据库、证书或监听端口。
//!
//! 关键约束：
//! - 仅复用已有生产依赖（`hyper` / `hyper-util` / `http-body-util` / `tokio` / `serde_json`），不引入额外 crate；
//! - 总超时严格限制在 3 秒内，响应体最多读取 64 KiB，校验 HTTP 200 且 JSON `status == "ok"`；
//! - 通配监听地址按协议栈映射到本机回环地址（`0.0.0.0` -> `127.0.0.1`，`::` -> `::1`），保留监听端口。
//!
//! @author kongweiguang

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use http_body_util::{BodyExt, Empty, Limited};
use hyper::{
    Method, Request, StatusCode,
    body::Bytes,
    header::{CONNECTION, HOST},
};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::{net::TcpStream, task::JoinHandle};

/// 健康探针总超时预算（含 TCP 建连、HTTP 握手、响应读取与 JSON 解析）。
pub const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);
/// 健康检查响应体最大读取字节数（64 KiB），防止异常响应耗尽探针内存。
pub const MAX_HEALTHCHECK_BODY_BYTES: usize = 64 * 1024;
/// 健康检查请求路径。
const HEALTHCHECK_PATH: &str = "/api/v1/health";

/// 健康探针失败原因；错误信息保持简洁，便于容器健康日志直接定位问题。
#[derive(Debug, thiserror::Error)]
pub enum HealthcheckError {
    /// 在总超时预算内未完成探测。
    #[error("探测 `{target}` 超时（上限 {timeout:?}）")]
    Timeout {
        target: SocketAddr,
        timeout: Duration,
    },
    /// TCP 建连失败（如服务未启动或端口不可达）。
    #[error("连接探测目标 `{target}` 失败：{source}")]
    Connect {
        target: SocketAddr,
        #[source]
        source: std::io::Error,
    },
    /// HTTP/1.1 握手或请求发送失败。
    #[error("HTTP 探测请求失败：{0}")]
    Http(String),
    /// 响应状态码不是 200。
    #[error("健康检查状态码异常：期望 200，实际 {0}")]
    UnexpectedStatus(StatusCode),
    /// 响应体超过上限或读取失败。
    #[error("读取健康检查响应体失败：{0}")]
    Body(String),
    /// 响应体不是合法 JSON。
    #[error("健康检查响应不是合法 JSON：{0}")]
    InvalidJson(String),
    /// JSON 缺少或未满足 `status == "ok"`。
    #[error("健康检查响应状态非 ok")]
    Unhealthy,
}

/// 将合并后的监听地址映射为同机可直连的探测目标地址。
///
/// 通配 IPv4/IPv6 地址映射到对应协议栈回环地址并保留端口；具体 IP 直接沿用（IPv4-mapped IPv6
/// 先按规范形式归一化，避免出现客户端无法直连的映射地址）。
pub fn healthcheck_target_addr(bind: SocketAddr) -> SocketAddr {
    let ip = bind.ip().to_canonical();
    if !ip.is_unspecified() {
        // 具体地址无需改写；若规范形式与原地址一致则保留原 SocketAddr（包括 IPv6 scope id 等元数据）。
        return if ip == bind.ip() {
            bind
        } else {
            SocketAddr::new(ip, bind.port())
        };
    }
    let target_ip = match ip {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
    };
    SocketAddr::new(target_ip, bind.port())
}

/// 基于合并后的 `bind` 配置执行一次默认 3 秒预算的本地健康探针。
pub async fn run_healthcheck(bind: SocketAddr) -> Result<(), HealthcheckError> {
    probe_health(healthcheck_target_addr(bind)).await
}

/// 以 3 秒总超时探测指定本地目标地址。
pub async fn probe_health(target: SocketAddr) -> Result<(), HealthcheckError> {
    probe_health_with_timeout(target, HEALTHCHECK_TIMEOUT).await
}

/// 使用显式总超时预算探测指定目标地址（供测试注入更短超时，生产默认始终为 3 秒）。
pub async fn probe_health_with_timeout(
    target: SocketAddr,
    timeout: Duration,
) -> Result<(), HealthcheckError> {
    tokio::time::timeout(timeout, probe_health_inner(target))
        .await
        .map_err(|_| HealthcheckError::Timeout { target, timeout })?
}

/// 单次探测内部流程；连接任务通过 RAII 守卫确保超时取消或错误返回时立即中止，避免套接字泄漏。
async fn probe_health_inner(target: SocketAddr) -> Result<(), HealthcheckError> {
    let stream = TcpStream::connect(target)
        .await
        .map_err(|source| HealthcheckError::Connect { target, source })?;
    let _ = stream.set_nodelay(true);

    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|err| HealthcheckError::Http(format!("HTTP/1.1 握手失败：{err}")))?;
    let _connection_guard = AbortOnDrop(tokio::spawn(async move {
        let _ = connection.await;
    }));

    let request = Request::builder()
        .method(Method::GET)
        .uri(HEALTHCHECK_PATH)
        .header(HOST, target.to_string())
        .header(CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|err| HealthcheckError::Http(format!("构造探测请求失败：{err}")))?;

    let response = sender
        .send_request(request)
        .await
        .map_err(|err| HealthcheckError::Http(format!("发送探测请求失败：{err}")))?;
    let status = response.status();
    if status != StatusCode::OK {
        return Err(HealthcheckError::UnexpectedStatus(status));
    }

    let body = Limited::new(response.into_body(), MAX_HEALTHCHECK_BODY_BYTES)
        .collect()
        .await
        .map_err(|err| HealthcheckError::Body(err.to_string()))?
        .to_bytes();
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|err| HealthcheckError::InvalidJson(err.to_string()))?;
    if payload.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(HealthcheckError::Unhealthy);
    }
    Ok(())
}

/// 任务句柄的 RAII 守卫：无论正常完成、提前返回还是上层超时取消，都立即中止后台连接任务。
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    /// 通配监听地址必须按协议栈映射为本机回环地址并严格保留端口，具体 IP 保持不变。
    #[test]
    fn maps_wildcard_bind_addresses_to_loopback_with_same_port() {
        assert_eq!(HEALTHCHECK_TIMEOUT, Duration::from_secs(3));
        assert_eq!(
            healthcheck_target_addr(SocketAddr::from(([0, 0, 0, 0], 18080))),
            SocketAddr::from(([127, 0, 0, 1], 18080))
        );
        assert_eq!(
            healthcheck_target_addr(SocketAddr::from(([0u16; 8], 19000))),
            SocketAddr::from((Ipv6Addr::LOCALHOST, 19000))
        );
        assert_eq!(
            healthcheck_target_addr(SocketAddr::from(([192, 168, 1, 100], 18080))),
            SocketAddr::from(([192, 168, 1, 100], 18080))
        );
        assert_eq!(
            healthcheck_target_addr(SocketAddr::new("2001:db8::1".parse().unwrap(), 18080)),
            SocketAddr::new("2001:db8::1".parse().unwrap(), 18080)
        );
    }

    /// 超时场景必须在上限内快速失败，且不会遗留挂起的连接任务。
    #[tokio::test]
    async fn timeout_returns_within_budget_when_server_never_responds() {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let hold_task = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let started = Instant::now();
        let err = probe_health_with_timeout(addr, Duration::from_millis(120))
            .await
            .unwrap_err();
        assert!(matches!(err, HealthcheckError::Timeout { .. }));
        assert!(started.elapsed() < Duration::from_secs(2));
        hold_task.abort();
    }

    /// 连接被拒绝必须返回连接错误而不是无限等待。
    #[tokio::test]
    async fn connection_refused_is_reported_as_connect_failure() {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let err = probe_health_with_timeout(addr, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(err, HealthcheckError::Connect { .. }),
            "未启动服务应返回连接失败，实际：{err}"
        );
    }

    /// 超过 64 KiB 的响应体必须被拒绝，避免异常端点耗尽容器探针内存。
    #[tokio::test]
    async fn oversized_response_body_is_rejected() {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request_buf = [0u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut request_buf).await;
            let oversized = "x".repeat(MAX_HEALTHCHECK_BODY_BYTES + 1);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                oversized.len(),
                oversized
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let err = probe_health_with_timeout(addr, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            matches!(err, HealthcheckError::Body(_)),
            "超大响应体应返回 Body 错误，实际：{err}"
        );
        server.await.unwrap();
    }
}
