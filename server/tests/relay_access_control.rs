//! 内置中继访问控制网关（`AccessControl`）单元测试。
//!
//! 覆盖 `device` 模式（本地目录/镜像表数据源）、`token` 模式（常数时间比较）、
//! `none` 模式（历史兼容全放行）与按端点失败限流网关的边界行为。
//!
//! @author kongweiguang

use std::{net::SocketAddr, sync::Arc, time::Duration};

use chrono::Utc;
use iroh::PublicKey;
use iroh_relay::{
    http::ProtocolVersion,
    server::{Access, AccessControl, ClientRequest},
};
use nndesk_server::{
    config::{RelayAuthMode, ServerConfig},
    domain::{DeviceOs, DeviceRole},
    relay_access::RelayAccessControl,
    security::constant_time_eq,
    storage::{RegisterDeviceInput, RelayMirrorEntry, SqliteStore},
};
use tempfile::TempDir;

/// 构造携带（可选）Bearer 中继访问令牌的 `ClientRequest`（端点公钥为固定测试向量）。
fn make_request(endpoint: &str, token: Option<&str>) -> ClientRequest {
    let endpoint_id: PublicKey = endpoint.parse().expect("测试端点公钥向量合法");
    let mut request = http::request::Request::new("");
    if let Some(token) = token {
        request.headers_mut().insert(
            http::header::AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .expect("合法 Authorization 头"),
        );
    }
    ClientRequest::new(endpoint_id, ProtocolVersion::V1, request.into_parts().0)
}

/// 构造指定认证模式的隔离测试配置（`0.0.0.0:0` 监听 + 独立临时数据目录）。
fn test_config(data_dir: &TempDir, mode: RelayAuthMode, token: Option<String>) -> ServerConfig {
    let mut config = ServerConfig {
        bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_dir: data_dir.path().to_path_buf(),
        relay_bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        relay_auth: mode,
        relay_auth_token: token,
        ..ServerConfig::default()
    };
    config.public_relay_url = None;
    config
}

/// 构造已登记设备的临时数据库（用户 + 设备各一条）。
async fn store_with_device(
    dir: &TempDir,
    endpoint: &str,
) -> Result<Arc<SqliteStore>, Box<dyn std::error::Error>> {
    let store = Arc::new(SqliteStore::open(
        dir.path().join("nndesk-server.db").as_path(),
    )?);
    let now = Utc::now();
    let user = store
        .create_user("alice".to_owned(), "phc-fixture-hash".to_owned(), now)
        .await?;
    store
        .upsert_device(RegisterDeviceInput {
            user_id: user.id,
            endpoint_id: endpoint.to_owned(),
            name: "测试主机".to_owned(),
            os: DeviceOs::Linux,
            role: DeviceRole::Host,
            favorite: None,
            wol_mac: None,
            wol_broadcast: None,
            wol_port: None,
            host_endpoint_id: None,
            client_kind: None,
            rebind: false,
            relay_url: None,
            direct_addrs: Vec::new(),
            now,
        })
        .await?;
    Ok(store)
}

/// 从拒绝响应中提取拒绝原因文本（放行结果返回哨兵值便于断言）。
fn deny_reason(actual: &Access) -> Option<String> {
    match actual {
        Access::Deny { reason } => reason.clone(),
        Access::Allow => None,
    }
}

#[tokio::test]
async fn none_mode_keeps_historical_allow_all_behavior() {
    let control = RelayAccessControl::none();
    let endpoint = "aa".repeat(32);
    let granted = AccessControl::on_connect(&control, &make_request(&endpoint, None)).await;
    assert!(
        matches!(granted, Access::Allow),
        "none 模式必须全放行：{granted:?}"
    );
}

#[test]
fn token_mode_requires_secret_at_config_validation() {
    let dir = TempDir::new().unwrap();
    let missing_secret = test_config(&dir, RelayAuthMode::Token, None);
    assert!(
        missing_secret.validate().is_err(),
        "token 模式缺少密钥必须拒绝启动（fail-closed）"
    );
    let with_secret = test_config(&dir, RelayAuthMode::Token, Some("k".to_owned()));
    assert!(with_secret.validate().is_ok());
}

#[test]
fn token_constant_time_compare_matches_only_exact_secret() {
    let secret = "nndesk-relay-secret-01";
    assert!(constant_time_eq(secret.as_bytes(), secret.as_bytes()));
    assert!(!constant_time_eq(
        secret.as_bytes(),
        "nndesk-relay-secret-02".as_bytes()
    ));
}

#[tokio::test]
async fn token_mode_admits_valid_secret_and_denies_others() {
    let control = RelayAccessControl::token("nndesk-relay-secret-01".to_owned());
    let endpoint = "ad".repeat(32);

    let granted = AccessControl::on_connect(
        &control,
        &make_request(&endpoint, Some("nndesk-relay-secret-01")),
    )
    .await;
    assert!(
        matches!(granted, Access::Allow),
        "正确密钥应放行：{granted:?}"
    );

    let denied = AccessControl::on_connect(&control, &make_request(&endpoint, Some("wrong"))).await;
    assert!(
        matches!(denied, Access::Deny { .. }),
        "错误密钥应拒绝：{denied:?}"
    );
    assert!(deny_reason(&denied).is_some(), "拒绝应附原因");

    let anonymous = AccessControl::on_connect(&control, &make_request(&endpoint, None)).await;
    assert!(matches!(anonymous, Access::Deny { .. }), "无令牌应拒绝");
}

#[tokio::test]
async fn device_mode_local_directory_admits_registered_endpoint() {
    let dir = TempDir::new().unwrap();
    let endpoint = "aa".repeat(32);
    let store = store_with_device(&dir, &endpoint).await.unwrap();
    let control = RelayAccessControl::device(Arc::clone(&store), false);

    let granted = AccessControl::on_connect(&control, &make_request(&endpoint, None)).await;
    assert!(
        matches!(granted, Access::Allow),
        "已登记端点应放行：{granted:?}"
    );
}

#[tokio::test]
async fn device_mode_denies_unknown_endpoint_fail_closed() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(SqliteStore::open(dir.path().join("nndesk-server.db").as_path()).unwrap());
    let control = RelayAccessControl::device(Arc::clone(&store), false);
    let stranger = "bb".repeat(32);

    let denied = AccessControl::on_connect(&control, &make_request(&stranger, None)).await;
    assert!(
        matches!(denied, Access::Deny { .. }),
        "未登记端点应 fail-closed 拒绝：{denied:?}"
    );
    assert!(
        deny_reason(&denied)
            .is_some_and(|reason| reason.contains("未登记") || reason.contains("禁用")),
        "拒绝应携带可读原因：{:?}",
        deny_reason(&denied)
    );
}

#[tokio::test]
async fn device_mode_denies_endpoint_of_disabled_user() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("nndesk-server.db");
    let store = Arc::new(SqliteStore::open(db_path.as_path()).unwrap());
    let now = Utc::now();
    let user = store
        .create_user("bob".to_owned(), "phc-fixture-hash".to_owned(), now)
        .await
        .unwrap();
    // 直接以原生连接写入禁用账号与其设备（测试内部构造管理面数据）。
    let active_endpoint = "aa".repeat(32);
    let disabled_endpoint = "cc".repeat(32);
    {
        let conn = rusqlite::Connection::open(db_path).unwrap();
        let now_str = now.to_rfc3339();
        conn.execute(
            "INSERT INTO users (id, username, password_hash, created_at, disabled)
             VALUES ('u-disabled', 'carol', 'phc-fixture-hash', ?1, 1)",
            rusqlite::params![now_str],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (user_id, endpoint_id, name, os, favorite, direct_addrs_json, last_seen_at, created_at, updated_at)
             VALUES ('u-disabled', ?1, '禁用手机', 'android', 0, '[]', ?2, ?2, ?2)",
            rusqlite::params![disabled_endpoint, now_str],
        )
        .unwrap();
    }

    // 登记一个正常设备用于对照。
    store
        .upsert_device(RegisterDeviceInput {
            user_id: user.id,
            endpoint_id: active_endpoint.clone(),
            name: "正常主机".to_owned(),
            os: DeviceOs::Linux,
            role: DeviceRole::Host,
            favorite: None,
            wol_mac: None,
            wol_broadcast: None,
            wol_port: None,
            host_endpoint_id: None,
            client_kind: None,
            rebind: false,
            relay_url: None,
            direct_addrs: Vec::new(),
            now,
        })
        .await
        .unwrap();

    let control = RelayAccessControl::device(Arc::clone(&store), false);
    let granted = AccessControl::on_connect(&control, &make_request(&active_endpoint, None)).await;
    assert!(
        matches!(granted, Access::Allow),
        "正常账号设备应放行：{granted:?}"
    );
    let denied = AccessControl::on_connect(&control, &make_request(&disabled_endpoint, None)).await;
    assert!(
        matches!(denied, Access::Deny { .. }),
        "禁用账号设备应拒绝：{denied:?}"
    );
}

#[tokio::test]
async fn device_mode_mirror_source_queries_mirror_table() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(SqliteStore::open(dir.path().join("nndesk-server.db").as_path()).unwrap());

    // 空镜像表：全部拒绝（fail-closed）。
    let control = RelayAccessControl::device(Arc::clone(&store), true);
    let stranger = "bc".repeat(32);
    let denied = AccessControl::on_connect(&control, &make_request(&stranger, None)).await;
    assert!(
        matches!(denied, Access::Deny { .. }),
        "空镜像未登记端点应拒绝：{denied:?}"
    );

    // 写入镜像（放行一条、禁用一条）后按表判定。
    let active = "ee".repeat(32);
    store
        .replace_relay_mirror(
            vec![
                RelayMirrorEntry {
                    endpoint_id: active.clone(),
                    disabled: false,
                },
                RelayMirrorEntry {
                    endpoint_id: stranger.clone(),
                    disabled: true,
                },
            ],
            Utc::now(),
        )
        .await
        .unwrap();
    let granted = AccessControl::on_connect(&control, &make_request(&active, None)).await;
    assert!(
        matches!(granted, Access::Allow),
        "镜像放行条目应放行：{granted:?}"
    );
    let still_denied = AccessControl::on_connect(&control, &make_request(&stranger, None)).await;
    assert!(
        matches!(still_denied, Access::Deny { .. }),
        "镜像禁用条目应拒绝：{still_denied:?}"
    );
}

#[tokio::test]
async fn mirror_replace_is_atomic_and_exposes_last_synced() {
    let dir = TempDir::new().unwrap();
    let store = SqliteStore::open(dir.path().join("nndesk-server.db").as_path()).unwrap();

    assert!(store.relay_mirror_last_synced().await.unwrap().is_none());
    let written = store
        .replace_relay_mirror(
            vec![RelayMirrorEntry {
                endpoint_id: "ef".repeat(32),
                disabled: false,
            }],
            Utc::now(),
        )
        .await
        .unwrap();
    assert_eq!(written, 1);
    assert!(store.relay_mirror_last_synced().await.unwrap().is_some());
    assert!(store.mirror_find_active("ef".repeat(32)).await.unwrap());

    // 空快照清空全表（上游账号全被禁用场景），查询回到拒绝。
    store
        .replace_relay_mirror(Vec::new(), Utc::now())
        .await
        .unwrap();
    assert!(!store.mirror_find_active("ef".repeat(32)).await.unwrap());
}

#[tokio::test]
async fn failure_gate_blocks_burst_unknown_endpoints() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(SqliteStore::open(dir.path().join("nndesk-server.db").as_path()).unwrap());
    let control = RelayAccessControl::device(Arc::clone(&store), false);
    let stranger = "bb".repeat(32);

    // 窗口（60s）内同一未知端点反复失败超限后：跳过数据库查询直接限流拒绝。
    let mut last = Access::Allow;
    for _ in 0..12 {
        last = AccessControl::on_connect(&control, &make_request(&stranger, None)).await;
    }
    match last {
        Access::Deny {
            reason: Some(reason),
        } => {
            assert!(
                reason.contains("频繁") || reason.contains("未登记"),
                "超限拒绝应携带可识别原因：{reason}"
            );
        }
        other => panic!("连续失败超限后应拒绝：{other:?}"),
    }
}

#[test]
fn mirror_sync_and_announcement_bounds_are_validated() {
    let dir = TempDir::new().unwrap();
    let mut config = test_config(&dir, RelayAuthMode::None, None);
    config.relay_admin_token = Some("admin".to_owned());

    // 启用镜像同步缺少基址或管理令牌必须拒绝启动。
    config.relay_mirror = true;
    config.relay_mirror_url = None;
    assert!(config.validate().is_err(), "缺少镜像基址应拒绝启动");
    config.relay_mirror_url = Some("https://server.example.com".to_owned());
    config.relay_admin_token = None;
    assert!(config.validate().is_err(), "缺少管理令牌应拒绝启动");
    config.relay_admin_token = Some("admin".to_owned());

    // 同步间隔低于下限拒绝；通告新鲜度上限低于下限拒绝。
    config.relay_mirror_interval = Duration::from_secs(5);
    assert!(
        config.validate().is_err(),
        "镜像同步间隔低于 10s 应拒绝启动"
    );
    config.relay_mirror_interval = Duration::from_secs(30);
    config.relay_announcement_ttl = Duration::from_secs(5);
    assert!(config.validate().is_err(), "通告新鲜度低于 10s 应拒绝启动");
    config.relay_announcement_ttl = Duration::from_secs(120);
    assert!(config.validate().is_ok());
}
