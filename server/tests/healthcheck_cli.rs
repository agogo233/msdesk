//! 内置 `--healthcheck` 容器健康探针集成测试：HTTP 响应判定、通配地址映射、真实服务端到端与 CLI 行为。
//!
//! @author kongweiguang

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    process::Command,
    time::Duration,
};

use clap::Parser;
use nndesk_server::{
    RunningServer,
    config::{CliArgs, ServerConfig},
    healthcheck::{
        healthcheck_target_addr, probe_health, probe_health_with_timeout, run_healthcheck,
    },
    security::PasswordHashParams,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

/// 最小合法 Argon2id 参数，缩短端到端启动时间且保持真实算法路径。
fn fast_params() -> PasswordHashParams {
    PasswordHashParams {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    }
}

/// 启动只接受一次连接并返回固定原始 HTTP 响应的本地桩服务。
async fn spawn_stub_http_server(response: String) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request_buf = [0u8; 2048];
        let _ = stream.read(&mut request_buf).await;
        let _ = stream.write_all(response.as_bytes()).await;
    });
    (addr, task)
}

/// 构造带 Content-Length 的单次 HTTP/1.1 响应文本。
fn raw_http_response(status_line: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// 构造隔离外部环境变量的服务端二进制命令，避免测试机预设 NNDESK_SERVER_* 干扰。
fn server_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nndesk-server"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("NNDESK_SERVER_") {
            command.env_remove(key);
        }
    }
    command
}

/// 200 + `{"status":"ok"}` 判定健康；非 200、错误 JSON 与错误 status 均返回失败。
#[tokio::test]
async fn probe_validates_status_code_json_and_ok_flag() {
    let cases = [
        (
            raw_http_response("200 OK", r#"{"status":"ok","version":"0.1.6"}"#),
            true,
        ),
        (
            raw_http_response("503 Service Unavailable", r#"{"status":"ok"}"#),
            false,
        ),
        (raw_http_response("200 OK", "not-valid-json"), false),
        (
            raw_http_response("200 OK", r#"{"status":"degraded"}"#),
            false,
        ),
        (raw_http_response("200 OK", r#"{"version":"0.1.6"}"#), false),
    ];

    for (response, should_pass) in cases {
        let (addr, task) = spawn_stub_http_server(response).await;
        let result = probe_health(addr).await;
        task.await.unwrap();
        if should_pass {
            assert!(result.is_ok(), "健康响应应通过，实际：{result:?}");
        } else {
            assert!(result.is_err(), "异常响应不应通过：{result:?}");
        }
    }
}

/// 通配监听地址映射到对应协议栈回环地址并保留端口；连接失败快速返回错误。
#[tokio::test]
async fn wildcard_mapping_and_connection_refused_are_handled() {
    assert_eq!(
        healthcheck_target_addr("0.0.0.0:18080".parse().unwrap()),
        "127.0.0.1:18080".parse().unwrap()
    );
    assert_eq!(
        healthcheck_target_addr("[::]:18080".parse().unwrap()),
        "[::1]:18080".parse().unwrap()
    );
    assert_eq!(
        healthcheck_target_addr("192.168.1.100:18080".parse().unwrap()),
        "192.168.1.100:18080".parse().unwrap()
    );

    // 监听后立即释放端口，确保探测目标确定处于连接拒绝状态。
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let closed = listener.local_addr().unwrap();
    drop(listener);
    let err = probe_health_with_timeout(closed, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("连接探测目标"),
        "连接拒绝应返回简洁连接错误，实际：{err}"
    );
}

/// `--healthcheck` 仅作为 CLI 标志解析且不读取环境变量；`--help` 不泄露邀请码环境变量值。
#[test]
fn cli_healthcheck_flag_and_invite_code_env_value_are_safe() {
    let cli = CliArgs::try_parse_from(["nndesk-server"]).unwrap();
    assert!(!cli.healthcheck);
    let cli = CliArgs::try_parse_from(["nndesk-server", "--healthcheck"]).unwrap();
    assert!(cli.healthcheck);

    let secret = "TOP-SECRET-INVITE-CODE-123";
    let output = server_command()
        .arg("--help")
        .env("NNDESK_SERVER_INVITE_CODE", secret)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains(secret),
        "`--help` 绝不能输出环境变量中的邀请码明文"
    );
    assert!(stdout.contains("--healthcheck"));
}

/// 真实启动服务端（通配监听）后，二进制 `--healthcheck` 走 `0.0.0.0 -> 127.0.0.1` 映射成功，
/// 且探针请求本身不会在数据目录创建数据库或 QAD 证书。
#[tokio::test]
async fn binary_healthcheck_succeeds_against_live_server_without_startup_side_effects()
-> Result<(), Box<dyn std::error::Error>> {
    let server_dir = TempDir::new()?;
    let server = RunningServer::start_with_password_params(
        ServerConfig {
            bind: SocketAddr::from(([0, 0, 0, 0], 0)),
            data_dir: server_dir.path().join("server-data"),
            disable_embedded_relay: true,
            disable_relay_quic: true,
            disable_embedded_stun: true,
            ..ServerConfig::default()
        },
        fast_params(),
    )
    .await?;
    let port = server.http_addr().port();
    let wildcard_bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);

    // 库级探针直接验证通配映射与真实健康接口。
    run_healthcheck(wildcard_bind).await?;

    // 二进制 CLI 验证 `--healthcheck` 分流发生在任何启动副作用之前。
    // 子进程输出采集会阻塞线程，必须放到 spawn_blocking 中以保持当前运行时持续服务 HTTP 监听。
    let probe_dir = TempDir::new()?;
    let probe_dir_path = probe_dir.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        server_command()
            .arg("--healthcheck")
            .arg("--bind")
            .arg(wildcard_bind.to_string())
            .arg("--data-dir")
            .arg(probe_dir_path)
            .output()
    })
    .await??;
    assert!(
        output.status.success(),
        "健康探针应返回 0；stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!probe_dir.path().join("nndesk-server.db").exists());
    assert!(!probe_dir.path().join("relay-qad-cert.pem").exists());

    // 关闭服务后同一二进制健康探针必须快速返回非零并输出简洁错误日志。
    server.shutdown().await?;
    let closed_dir = TempDir::new()?;
    let closed_dir_path = closed_dir.path().to_path_buf();
    let failed = tokio::task::spawn_blocking(move || {
        server_command()
            .arg("--healthcheck")
            .arg("--bind")
            .arg(wildcard_bind.to_string())
            .arg("--data-dir")
            .arg(closed_dir_path)
            .output()
    })
    .await??;
    assert!(!failed.status.success());
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(
        combined.contains("健康检查失败"),
        "失败探针应输出简洁错误日志，实际输出：{combined}"
    );
    assert!(!closed_dir.path().join("nndesk-server.db").exists());
    Ok(())
}

/// 验证纯函数在 IPv4-mapped IPv6 与 IPv6 具体地址上的规范化映射保持协议一致。
#[test]
fn healthcheck_target_addr_keeps_specific_ipv6_and_maps_ipv4_mapped_wildcard() {
    let specific_v6 = SocketAddr::new(
        IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().unwrap()),
        19000,
    );
    assert_eq!(healthcheck_target_addr(specific_v6), specific_v6);
    let mapped_wildcard =
        SocketAddr::new(IpAddr::V6(Ipv4Addr::UNSPECIFIED.to_ipv6_mapped()), 18080);
    assert_eq!(
        healthcheck_target_addr(mapped_wildcard),
        SocketAddr::from(([127, 0, 0, 1], 18080))
    );
}
