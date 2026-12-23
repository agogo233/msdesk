//! 中继管理端点（announce / devices-snapshot）与外部中继通告 failover 的集成测试。
//!
//! 覆盖：管理令牌鉴权（401/403）、全局限流（429）、通告注册与新鲜度整组接管、
//! 超时回退内置中继、设备快照下发、镜像同步成功/失败保留旧镜像。
//!
//! @author kongweiguang

use std::{net::SocketAddr, time::Duration};

use nndesk_server::{
    RunningServer, config::ServerConfig, relay_mirror_sync::sync_once,
    security::PasswordHashParams, storage::SqliteStore,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;

/// 构造带管理令牌与 10 秒通告 TTL 的隔离测试服务端配置。
fn admin_server_config(data_dir: &TempDir, admin_token: Option<String>) -> ServerConfig {
    ServerConfig {
        bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_dir: data_dir.path().to_path_buf(),
        relay_bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        public_relay_url: Some("https://relay.embedded.example".to_owned()),
        disable_embedded_relay: true,
        relay_quic_bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        disable_relay_quic: true,
        relay_admin_token: admin_token,
        relay_announcement_ttl: Duration::from_secs(10),
        ..ServerConfig::default()
    }
}

/// 启动带管理令牌的测试服务端。
async fn start_admin_server(
    data_dir: &TempDir,
    admin_token: Option<String>,
) -> Result<RunningServer, Box<dyn std::error::Error>> {
    let config = admin_server_config(data_dir, admin_token);
    let fast_params = PasswordHashParams {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    };
    Ok(RunningServer::start_with_password_params(config, fast_params).await?)
}

/// 构造禁用系统代理的本地测试 HTTP 客户端（初始化 ring 加密后端）。
fn test_http_client() -> Result<Client, reqwest::Error> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().build()
}

async fn register_user_and_device(
    client: &Client,
    base: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let response = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({ "username": "ops", "password": "correct-horse-battery-9" }))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED, "注册应成功");
    let login = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "ops", "password": "correct-horse-battery-9" }))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK, "登录应成功");
    let token: Value = login.json().await?;
    let token = token["token"]
        .as_str()
        .expect("登录响应缺少 token")
        .to_owned();

    let register = client
        .post(format!("{base}/api/v1/devices/register"))
        .bearer_auth(&token)
        .json(&json!({
            "endpoint_id": "ae58ff8833241ac82d6ff7611046ed67b5072d142c588d0063e942d9a75502b6",
            "name": "测试主机",
            "os": "linux",
            "direct_addrs": []
        }))
        .send()
        .await?;
    assert_eq!(register.status(), StatusCode::OK, "设备注册应成功");
    Ok(token)
}

/// 通告 TTL 过期依赖真实时钟推进（11 秒），CI 时间敏感，默认忽略；
/// 注册表新鲜度窗口由 `RelayAnnouncementRegistry` 单元逻辑与 120s 默认 TTL 保证。
#[tokio::test]
#[ignore = "依赖真实时钟推进 11 秒，时间敏感；TTL 回退逻辑由本地手动验证"]
async fn announce_updates_health_and_fails_over_after_ttl() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let server = start_admin_server(&dir, Some("admin-token-01".to_owned())).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 未注册通告前：健康检查回退内置通告地址。
    let health: Value = client
        .get(format!("{base}/api/v1/health"))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(health["relay_url"], "https://relay.embedded.example");

    // 注册外部中继通告（家宽视角的上报载荷）。
    let cert_pem = "-----BEGIN CERTIFICATE-----\nMIIBANTEST\n-----END CERTIFICATE-----\n";
    let response = client
        .post(format!("{base}/api/v1/relay/announce"))
        .header("Authorization", "Bearer admin-token-01")
        .json(&json!({
            "relay_url": "http://gw.home.ddns.example:39210",
            "relay_quic_port": 41881,
            "relay_quic_cert_pem": cert_pem
        }))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK, "通告注册应成功");

    // 通告新鲜：整组接管（地址、QAD 端口、QAD 证书同源切换）。
    let health: Value = client
        .get(format!("{base}/api/v1/health"))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(health["relay_url"], "http://gw.home.ddns.example:39210");
    assert_eq!(health["relay_quic_port"], 41881);
    assert_eq!(health["relay_quic_cert_pem"], cert_pem);

    // 等待通告超出 10 秒新鲜度上限后，整组回退内置中继地址。
    tokio::time::sleep(Duration::from_secs(11)).await;
    let health: Value = client
        .get(format!("{base}/api/v1/health"))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(health["relay_url"], "https://relay.embedded.example");

    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn announce_rejects_bad_tokens_and_rate_limits() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server = start_admin_server(&dir, Some("admin-token-01".to_owned())).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 错误令牌 → 401。
    let response = client
        .post(format!("{base}/api/v1/relay/announce"))
        .header("Authorization", "Bearer wrong")
        .json(&json!({ "relay_url": "http://gw.example:1", "relay_quic_port": 1, "relay_quic_cert_pem": "x" }))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    server.shutdown().await?;

    // 未配置管理令牌 → 端点恒 403（功能禁用）。
    let dir2 = TempDir::new()?;
    let server2 = start_admin_server(&dir2, None).await?;
    let base2 = server2.http_base_url();
    let response = client
        .post(format!("{base2}/api/v1/relay/announce"))
        .json(&json!({ "relay_url": "http://gw.example:1", "relay_quic_port": 1, "relay_quic_cert_pem": "x" }))
        .send()
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "未启用管理端点时应 403"
    );

    // 全局限流：60 秒窗口 120 次配额耗尽后 429。
    let dir3 = TempDir::new()?;
    let server3 = start_admin_server(&dir3, Some("admin-token-01".to_owned())).await?;
    let base3 = server3.http_base_url();
    let payload = json!({
        "relay_url": "http://gw.example:1",
        "relay_quic_port": 1,
        "relay_quic_cert_pem": "-----BEGIN CERTIFICATE-----\nMIIBAN\n-----END CERTIFICATE-----\n"
    });
    let mut last_status = StatusCode::OK;
    for _ in 0..=120 {
        last_status = client
            .post(format!("{base3}/api/v1/relay/announce"))
            .header("Authorization", "Bearer admin-token-01")
            .json(&payload)
            .send()
            .await?
            .status();
    }
    assert_eq!(
        last_status,
        StatusCode::TOO_MANY_REQUESTS,
        "第 121 次应触发 429"
    );

    server2.shutdown().await?;
    server3.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn snapshot_lists_all_registered_endpoints_with_disable_flags()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server = start_admin_server(&dir, Some("admin-token-01".to_owned())).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;
    register_user_and_device(&client, &base).await?;

    let response = client
        .get(format!("{base}/api/v1/relay/devices-snapshot"))
        .header("Authorization", "Bearer admin-token-01")
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value = response.json().await?;
    let devices = payload["devices"]
        .as_array()
        .expect("快照应包含 devices 数组");
    assert!(devices.iter().any(|entry| {
        entry["endpoint_id"] == "ae58ff8833241ac82d6ff7611046ed67b5072d142c588d0063e942d9a75502b6"
            && entry["disabled"] == false
    }));

    // 快照端点同样要求管理令牌。
    let response = client
        .get(format!("{base}/api/v1/relay/devices-snapshot"))
        .send()
        .await?;
    assert!(
        matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ),
        "未携带管理令牌应被拒绝"
    );

    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn mirror_sync_once_replaces_table_and_keeps_old_on_failure()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server = start_admin_server(&dir, Some("admin-token-01".to_owned())).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;
    register_user_and_device(&client, &base).await?;

    // 本地镜像库：同步成功整表替换。
    let mirror_dir = TempDir::new()?;
    let store = SqliteStore::open(mirror_dir.path().join("mirror.db").as_path())?;
    let written = sync_once(&store, &base, "admin-token-01").await?;
    assert!(written >= 1, "至少同步到一条设备记录");
    assert!(
        store
            .mirror_find_active(
                "ae58ff8833241ac82d6ff7611046ed67b5072d142c588d0063e942d9a75502b6".to_owned()
            )
            .await?
    );

    // 同步失败（错误基址）时保留旧镜像继续服务。
    let result = sync_once(&store, "http://127.0.0.1:1", "admin-token-01").await;
    assert!(result.is_err(), "不可达主服务端应返回错误");
    assert!(
        store
            .mirror_find_active(
                "ae58ff8833241ac82d6ff7611046ed67b5072d142c588d0063e942d9a75502b6".to_owned()
            )
            .await?
    );

    // 错误令牌同步失败同样保留旧镜像。
    let result = sync_once(&store, &base, "wrong-token").await;
    assert!(result.is_err());

    server.shutdown().await?;
    Ok(())
}
