//! nnDesk Server 管理后台 API 集成测试：fail-closed 404、令牌鉴权与防爆破限流、用户管理全流程、
//! 禁用即时失效与会话管理、邀请码查看与旋转。
//!
//! @author kongweiguang

use std::{net::SocketAddr, time::Duration};

use nndesk_server::{
    RunningServer,
    config::{RegistrationMode, ServerConfig},
    security::PasswordHashParams,
};
use reqwest::{Client, StatusCode};
use serde_json::json;
use tempfile::TempDir;

const ADMIN_TOKEN: &str = "slzta-wkfmk-test-admin-token-34062";
const OLD_INVITE_CODE: &str = "0123456789abcdef0123456789abcdef";

/// 辅助函数：构造快速测试 Argon2id 参数。
fn fast_params() -> PasswordHashParams {
    PasswordHashParams {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    }
}

/// 辅助函数：构造环回监听、关闭内置中继/STUN 的测试配置（避免固定端口冲突）。
fn base_config(dir: &TempDir) -> ServerConfig {
    ServerConfig {
        bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_dir: dir.path().join("data"),
        disable_embedded_relay: true,
        disable_relay_quic: true,
        disable_embedded_stun: true,
        ..ServerConfig::default()
    }
}

/// 辅助函数：初始化 rustls `ring` 加密后端并构造禁用系统代理的本地测试 HTTP 客户端。
///
/// server 以 `rustls-no-provider` 特性依赖 reqwest，构造 Client 前必须显式安装进程级加密后端。
fn test_http_client() -> Result<Client, reqwest::Error> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().build()
}

/// 辅助函数：以快速哈希参数启动完整服务端。
async fn start_server(
    config: ServerConfig,
) -> Result<RunningServer, nndesk_server::error::ServerError> {
    RunningServer::start_with_password_params(config, fast_params()).await
}

/// 验证未配置 `admin_token` 时，管理静态页面与管理 API 全部路径统一 404（fail-closed，不暴露管理界面存在）。
#[tokio::test]
async fn admin_paths_404_when_admin_token_unset() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server = start_server(base_config(&dir)).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    for path in [
        "/admin",
        "/admin/",
        "/admin/admin.js",
        "/admin/admin.css",
        "/api/v1/admin/stats",
        "/api/v1/admin/users",
        "/api/v1/admin/sessions",
    ] {
        let response = client.get(format!("{base}{path}")).send().await?;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "未配置管理令牌时 {path} 必须返回 404"
        );
    }

    server.shutdown().await?;
    Ok(())
}

/// 验证管理令牌鉴权语义：缺失/错误令牌 401（结构化错误码），正确令牌 200。
#[tokio::test]
async fn admin_token_auth_flow() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 缺失与错误令牌均 401，且返回结构化 `unauthorized` 错误码。
    for provided in [None, Some("wrong-admin-token")] {
        let mut request = client.get(format!("{base}/api/v1/admin/stats"));
        if let Some(token) = provided {
            request = request.header("X-Admin-Token", token);
        }
        let response = request.send().await?;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "缺失或错误管理令牌必须返回 401"
        );
        let body: serde_json::Value = response.json().await?;
        assert_eq!(body["error"]["code"], "unauthorized");
    }

    // 正确令牌放行并返回统计视图。
    let response = client
        .get(format!("{base}/api/v1/admin/stats"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = response.json().await?;
    assert_eq!(body["total_users"], 0);
    assert_eq!(body["active_sessions"], 0);
    assert_eq!(body["registration_mode"], "open");

    server.shutdown().await?;
    Ok(())
}

/// 验证管理静态页面内置托管：精准 MIME、禁缓存、nosniff 与防点击劫持头，未知资源一律 404。
#[tokio::test]
async fn admin_static_pages_served_with_security_headers() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    let index = client.get(format!("{base}/admin/")).send().await?;
    assert_eq!(index.status(), StatusCode::OK);
    assert_eq!(
        index
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        index
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        index
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert!(
        index.headers().get("content-security-policy").is_some(),
        "管理后台 HTML 必须下发同源 CSP"
    );
    assert_eq!(
        index
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let html = index.text().await?;
    assert!(html.contains("nnDesk"), "管理后台入口页面必须可解析渲染");

    let script = client.get(format!("{base}/admin/admin.js")).send().await?;
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        script
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/javascript; charset=utf-8")
    );

    let style = client.get(format!("{base}/admin/admin.css")).send().await?;
    assert_eq!(style.status(), StatusCode::OK);
    assert_eq!(
        style
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/css; charset=utf-8")
    );

    // 白名单外的静态资源与未知管理 API 路径一律 404。
    let missing = client
        .get(format!("{base}/admin/unknown.bin"))
        .send()
        .await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    server.shutdown().await?;
    Ok(())
}

/// 验证用户管理全流程：注册、列表、详情、禁用、密码重置、级联删除与删除后不可见。
#[tokio::test]
async fn admin_user_crud_full_flow() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 1) 注册普通账号（开放注册模式）。
    let register = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({ "username": "alice", "password": "alice-2026" }))
        .send()
        .await?;
    assert_eq!(register.status(), StatusCode::CREATED);
    let user_id = register.json::<serde_json::Value>().await?["user"]["id"]
        .as_str()
        .expect("注册响应缺少用户 ID")
        .to_owned();

    // 2) 用户列表包含新账号且默认启用。
    let users: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/users"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        users["users"].as_array().expect("users 必须为数组").len(),
        1
    );
    assert_eq!(users["users"][0]["username"], "alice");
    assert_eq!(users["users"][0]["disabled"], false);

    // 3) 用户详情可读取（无设备时 devices 为空数组）。
    let detail: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(detail["username"], "alice");
    assert_eq!(
        detail["devices"]
            .as_array()
            .expect("devices 必须为数组")
            .len(),
        0
    );

    // 4) 禁用账号。
    let patched: serde_json::Value = client
        .patch(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .json(&json!({ "disabled": true }))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(patched["disabled"], true);

    // 5) 禁用后登录被拒绝。
    let login = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "alice", "password": "alice-2026" }))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::UNAUTHORIZED);

    // 6) 过短密码重置被拒（与注册相同的长度策略）：组合请求中的启用指令亦不得生效，
    //    且原密码保持不变（单独启用后原密码仍可登录）。
    let short_patch = client
        .patch(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .json(&json!({ "disabled": false, "password": "short" }))
        .send()
        .await?;
    assert_eq!(short_patch.status(), StatusCode::BAD_REQUEST);
    let short_body: serde_json::Value = short_patch.json().await?;
    assert_eq!(short_body["error"]["code"], "invalid_input");
    let after_short: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        after_short["disabled"], true,
        "校验失败不得连带改动禁用状态"
    );
    client
        .patch(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .json(&json!({ "disabled": false }))
        .send()
        .await?;
    let still_old_password = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "alice", "password": "alice-2026" }))
        .send()
        .await?;
    assert_eq!(
        still_old_password.status(),
        StatusCode::OK,
        "短密码请求不得改写原密码"
    );

    // 7) 重置密码（账号保持启用状态）。
    client
        .patch(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .json(&json!({ "disabled": false, "password": "alice-new-2026" }))
        .send()
        .await?;

    // 8) 新密码登录成功，旧密码被拒绝。
    let old_login = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "alice", "password": "alice-2026" }))
        .send()
        .await?;
    assert_eq!(old_login.status(), StatusCode::UNAUTHORIZED);
    let new_login = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "alice", "password": "alice-new-2026" }))
        .send()
        .await?;
    assert_eq!(new_login.status(), StatusCode::OK);

    // 9) 级联删除账号；重复删除与详情读取均 404。
    let deleted = client
        .delete(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(deleted.status(), StatusCode::OK);
    let again = client
        .delete(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
    let missing = client
        .get(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    server.shutdown().await?;
    Ok(())
}

/// 验证禁用账号后其已签发的 Bearer 会话在下一次鉴权时立即失效（无需额外吊销操作）。
#[tokio::test]
async fn disabled_user_sessions_invalidated_immediately() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    let register = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({ "username": "bob", "password": "wvaxo-3929" }))
        .send()
        .await?;
    assert_eq!(register.status(), StatusCode::CREATED);
    let user_id = register.json::<serde_json::Value>().await?["user"]["id"]
        .as_str()
        .expect("注册响应缺少用户 ID")
        .to_owned();

    // 登录获取 Bearer 令牌并验证当前可用。
    let login = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "bob", "password": "wvaxo-3929" }))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let bearer = login.json::<serde_json::Value>().await?["token"]
        .as_str()
        .expect("登录响应缺少令牌")
        .to_owned();
    let me = client
        .get(format!("{base}/api/v1/auth/me"))
        .bearer_auth(&bearer)
        .send()
        .await?;
    assert_eq!(me.status(), StatusCode::OK);

    // 管理端禁用账号后，同一 Bearer 令牌立即失效。
    client
        .patch(format!("{base}/api/v1/admin/users/{user_id}"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .json(&json!({ "disabled": true }))
        .send()
        .await?;
    let me_after = client
        .get(format!("{base}/api/v1/auth/me"))
        .bearer_auth(&bearer)
        .send()
        .await?;
    assert_eq!(me_after.status(), StatusCode::UNAUTHORIZED);

    server.shutdown().await?;
    Ok(())
}

/// 验证活跃会话列表：登录产生会话、注销吊销后从列表移除，且响应绝不泄露令牌摘要。
#[tokio::test]
async fn admin_active_sessions_lifecycle() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    let register = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({ "username": "cara", "password": "ytnqk-0845" }))
        .send()
        .await?;
    assert_eq!(register.status(), StatusCode::CREATED);
    let bearer = register.json::<serde_json::Value>().await?["token"]
        .as_str()
        .expect("注册响应缺少令牌")
        .to_owned();

    // 注册即产生一条活跃会话。
    let sessions: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/sessions"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        sessions["sessions"]
            .as_array()
            .expect("sessions 必须为数组")
            .len(),
        1
    );
    assert_eq!(sessions["sessions"][0]["username"], "cara");
    assert!(
        sessions["sessions"][0].get("token_hash").is_none(),
        "会话列表绝不返回 Bearer 令牌摘要"
    );

    // 注销后会话被吊销，活跃列表清空。
    let logout = client
        .post(format!("{base}/api/v1/auth/logout"))
        .bearer_auth(&bearer)
        .send()
        .await?;
    assert_eq!(logout.status(), StatusCode::OK);
    let sessions_after: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/sessions"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        sessions_after["sessions"]
            .as_array()
            .expect("sessions 必须为数组")
            .len(),
        0
    );

    server.shutdown().await?;
    Ok(())
}

/// 验证邀请码查看与旋转：完整值可读、新码 32 位 hex、旧码旋转后立即失效、新码可用。
#[tokio::test]
async fn invite_code_view_and_rotate() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.registration_mode = RegistrationMode::Invite;
    config.invite_code = Some(OLD_INVITE_CODE.to_owned());
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 旧邀请码可注册。
    let register = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({
            "username": "carol",
            "password": "bqzxm-7731",
            "invite_code": OLD_INVITE_CODE
        }))
        .send()
        .await?;
    assert_eq!(register.status(), StatusCode::CREATED);

    // 当前邀请码完整可读（管理端需要分享给新注册用户）。
    let current: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/invite-code"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(current["invite_code"], OLD_INVITE_CODE);

    // 旋转生成 32 位 hex 新码，且立即生效。
    let rotated: serde_json::Value = client
        .post(format!("{base}/api/v1/admin/invite-code/rotate"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    let new_code = rotated["invite_code"]
        .as_str()
        .expect("旋转响应缺少新邀请码")
        .to_owned();
    assert_eq!(new_code.len(), 32);
    assert!(new_code.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(new_code, OLD_INVITE_CODE);
    assert!(
        !rotated["rotated_at"]
            .as_str()
            .expect("旋转响应缺少时间戳")
            .is_empty()
    );

    let refreshed: serde_json::Value = client
        .get(format!("{base}/api/v1/admin/invite-code"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(refreshed["invite_code"], new_code);

    // 旧码立即失效，新码可注册。
    let stale = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({
            "username": "dave",
            "password": "mzlqx-0497",
            "invite_code": OLD_INVITE_CODE
        }))
        .send()
        .await?;
    assert_eq!(stale.status(), StatusCode::FORBIDDEN);
    let fresh = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&json!({
            "username": "erin",
            "password": "jxwvt-2263",
            "invite_code": &new_code
        }))
        .send()
        .await?;
    assert_eq!(fresh.status(), StatusCode::CREATED);

    server.shutdown().await?;
    Ok(())
}

/// 验证管理令牌防爆破限流：5 次免费失败后进入指数退避锁定，锁定期内即使正确令牌也被 429 拒绝。
#[tokio::test]
async fn admin_token_brute_force_rate_limited() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.admin_token = Some(ADMIN_TOKEN.to_owned());
    let server = start_server(config).await?;
    let base = server.http_base_url();
    let client = test_http_client()?;

    // 前 5 次免费尝试 401；第 6 次起触发指数退避锁定（15s）返回 429 + Retry-After。
    for attempt in 0..6 {
        let response = client
            .get(format!("{base}/api/v1/admin/stats"))
            .header("X-Admin-Token", "definitely-wrong-token")
            .send()
            .await?;
        if attempt < 5 {
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "第 {attempt} 次免费尝试内必须 401"
            );
        } else {
            assert_eq!(
                response.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "超过免费尝试次数后必须进入退避锁定"
            );
            assert!(
                response.headers().get("retry-after").is_some(),
                "429 响应必须附带 Retry-After 头"
            );
        }
    }

    // 锁定期内即使携带正确令牌也被拒绝（与登录防爆破语义一致，防止锁定被探测绕过）。
    let locked = client
        .get(format!("{base}/api/v1/admin/stats"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after = locked
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .expect("429 响应必须附带可解析的 Retry-After");
    // 首次退避锁定 15 秒，但剩余秒数按 `num_seconds` 向零截断（触发时刻距锁定点毫秒级偏移），断言落在 [14, 15]。
    assert!(
        (14..=15).contains(&retry_after),
        "首次退避锁定窗口应为 15 秒（截断后至少 14），实际 {retry_after}"
    );

    // 等待锁定窗口自然解除后，正确令牌恢复可用（验证自愈路径）。
    tokio::time::sleep(Duration::from_secs(retry_after.saturating_add(1))).await;
    let recovered = client
        .get(format!("{base}/api/v1/admin/stats"))
        .header("X-Admin-Token", ADMIN_TOKEN)
        .send()
        .await?;
    assert_eq!(recovered.status(), StatusCode::OK);

    server.shutdown().await?;
    Ok(())
}
