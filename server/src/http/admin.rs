//! nnDesk 管理后台：内置单页界面（`include_str!` 编译期嵌入二进制）与 `/api/v1/admin/*` 管理 API。
//!
//! 设计约束：
//! - 管理后台与客户端完全物理隔离（`/admin/` + `/api/v1/admin/*` vs `/web/` + `/api/v1/*`）；
//! - 鉴权使用独立 `X-Admin-Token` 请求头（恒定时间比较 + 复用登录防爆破指数退避限流），不复用用户 Bearer 会话；
//! - 未配置 `--admin-token` 时全部管理路径统一 404（fail-closed），不暴露管理界面存在；
//! - 管理页面 HTML/JS/CSS 嵌入二进制，不依赖 `--web-dir` 挂载，天然免疫目录穿越。
//!
//! @author kongweiguang

use axum::{
    Json,
    body::Body,
    extract::{FromRequestParts, Path, State},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::task;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    config::RegistrationMode,
    domain::validate_password,
    error::ServerError,
    http::{AppState, ClientIp, auth::StatusOkResponse},
    security::{constant_time_eq, hash_password},
};

// ===== 内置静态页面（编译期嵌入二进制）=====

const ADMIN_INDEX_HTML: &str = include_str!("../../admin/index.html");
const ADMIN_JS: &str = include_str!("../../admin/admin.js");
const ADMIN_CSS: &str = include_str!("../../admin/admin.css");
/// 管理后台 HTML 专属 CSP：纯同源资源，无 WASM、无内联脚本（内联样式与 Web 主控端同口径）。
const ADMIN_HTML_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'";

// ===== 管理令牌鉴权 =====

/// `X-Admin-Token` 防爆破限流主体键；独立命名空间前缀，与登录（`login:`）/邀请码（`invite:`）桶严格物理隔离。
const ADMIN_RATE_LIMIT_SUBJECT: &str = "admin:__token__";
/// 管理令牌请求头名称。
const ADMIN_TOKEN_HEADER: &str = "X-Admin-Token";

/// 管理后台鉴权提取器：校验 `X-Admin-Token` 请求头（恒定时间比较 + 指数退避防爆破限流）。
pub struct AdminToken;

impl FromRequestParts<AppState> for AdminToken {
    type Rejection = ServerError;

    /// 未配置管理令牌直接 404 不暴露存在；处于退避锁定期返回 429（附 `Retry-After`）；
    /// 校验失败计入防爆破退避（5 次免费尝试后 15s→30s→…→900s），成功立即清零。
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(stored_token) = state.admin_token.as_deref() else {
            return Err(ServerError::NotFound("资源不存在".to_owned()));
        };
        // `ClientIp` 的 Rejection 为 `Infallible`（msdesk 实现绝不因缺失扩展拒绝），
        // `?` 无法把 `Infallible` 转换为 `ServerError`，故用空枚举 match 显式消解。
        let ClientIp(client_ip) = ClientIp::from_request_parts(parts, state)
            .await
            .map_err(|never| match never {})?;
        let now = Utc::now();
        state
            .rate_limiter
            .check_allowed(ADMIN_RATE_LIMIT_SUBJECT, &client_ip, now)?;
        let provided = parts
            .headers
            .get(ADMIN_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .unwrap_or("");
        if !constant_time_eq(provided.as_bytes(), stored_token.as_bytes()) {
            state
                .rate_limiter
                .record_failure(ADMIN_RATE_LIMIT_SUBJECT, &client_ip, now);
            return Err(ServerError::Unauthorized("管理令牌无效".to_owned()));
        }
        state
            .rate_limiter
            .record_success(ADMIN_RATE_LIMIT_SUBJECT, &client_ip);
        Ok(AdminToken)
    }
}

// ===== 内置静态页面服务 =====

/// `GET /admin` 与 `GET /admin/`：返回管理后台入口页面；未配置管理令牌时统一 404（fail-closed）。
pub async fn serve_admin_index(State(state): State<AppState>) -> Response {
    if state.admin_token.is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    admin_static_html(ADMIN_INDEX_HTML)
}

/// `GET /admin/{*path}`：仅服务 `admin.js` 与 `admin.css` 两个白名单资源，其余路径一律 404。
pub async fn serve_admin_asset(
    State(state): State<AppState>,
    Path(rel_path): Path<String>,
) -> Response {
    if state.admin_token.is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match rel_path.as_str() {
        "admin.js" => admin_static_asset(ADMIN_JS, "text/javascript; charset=utf-8"),
        "admin.css" => admin_static_asset(ADMIN_CSS, "text/css; charset=utf-8"),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// 构造管理后台 HTML 响应：精准 MIME、禁缓存、nosniff、防点击劫持与同源 CSP。
fn admin_static_html(body: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::X_FRAME_OPTIONS, "DENY")
        .header(header::CONTENT_SECURITY_POLICY, ADMIN_HTML_CSP)
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// 构造管理后台静态资源（JS/CSS）响应：精准 MIME、禁缓存与 nosniff。
fn admin_static_asset(body: &'static str, content_type: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// ===== 响应与请求载荷 =====

/// 管理后台服务总览统计视图。
#[derive(Debug, Serialize)]
pub struct AdminStatsResponse {
    pub total_users: u64,
    pub total_devices: u64,
    pub online_devices: u64,
    pub active_sessions: u64,
    pub registration_mode: &'static str,
    pub embedded_relay_enabled: bool,
    pub web_dir_configured: bool,
}

/// 管理后台用户列表中的单个账号（含设备角色分类计数，语义与 `GET /api/v1/auth/me` 对齐）。
#[derive(Debug, Serialize)]
pub struct AdminUserView {
    pub id: String,
    pub username: String,
    pub device_count: u64,
    pub controller_count: u64,
    pub disabled: bool,
    pub created_at: String,
}

/// 管理后台用户列表响应。
#[derive(Debug, Serialize)]
pub struct AdminUsersResponse {
    pub users: Vec<AdminUserView>,
}

/// 管理后台用户详情中的单台设备。
#[derive(Debug, Serialize)]
pub struct AdminDeviceView {
    pub endpoint_id: String,
    pub name: String,
    pub os: &'static str,
    pub role: &'static str,
    /// 按当前时刻与 `heartbeat_ttl` 实时判定的在线状态。
    pub online: bool,
    pub last_seen_at: String,
}

/// 管理后台单账号详情视图（含名下全部设备）。
#[derive(Debug, Serialize)]
pub struct AdminUserDetailResponse {
    pub id: String,
    pub username: String,
    pub disabled: bool,
    pub created_at: String,
    pub devices: Vec<AdminDeviceView>,
}

/// 管理后台账号更新请求载荷：两字段均可省略，省略即不修改。
#[derive(Debug, Deserialize)]
pub struct AdminPatchUserRequest {
    #[serde(default)]
    pub disabled: Option<bool>,
    #[serde(default)]
    pub password: Option<String>,
}

/// 管理后台只读运行配置摘要。
#[derive(Debug, Serialize)]
pub struct AdminConfigResponse {
    pub registration_mode: &'static str,
    pub bind: String,
    pub public_relay_url: Option<String>,
    pub embedded_relay_enabled: bool,
    pub web_dir_configured: bool,
}

/// 当前生效邀请码（完整值，管理端需要分享给新注册用户）。
#[derive(Debug, Serialize)]
pub struct AdminInviteCodeResponse {
    pub invite_code: String,
}

/// 邀请码旋转响应：返回完整新码与旋转时刻。
#[derive(Debug, Serialize)]
pub struct AdminRotateInviteCodeResponse {
    pub invite_code: String,
    pub rotated_at: String,
}

/// 管理后台活跃会话视图（绝不返回 Bearer Token 摘要）。
#[derive(Debug, Serialize)]
pub struct AdminSessionView {
    pub user_id: String,
    pub username: String,
    pub created_at: String,
    pub expires_at: String,
}

/// 管理后台活跃会话列表响应。
#[derive(Debug, Serialize)]
pub struct AdminSessionsResponse {
    pub sessions: Vec<AdminSessionView>,
}

// ===== 管理 API 处理函数 =====

/// `GET /api/v1/admin/stats`：服务总览统计（账号、设备、在线设备、活跃会话与注册策略）。
pub async fn stats(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminStatsResponse>, ServerError> {
    let now = Utc::now();
    let total_users = state.store.count_users().await?;
    let total_devices = state.store.count_devices().await?;
    let online_devices = state
        .store
        .count_online_devices(now, state.config.heartbeat_ttl)
        .await?;
    let active_sessions = state.store.count_active_sessions(now).await?;
    Ok(Json(AdminStatsResponse {
        total_users,
        total_devices,
        online_devices,
        active_sessions,
        registration_mode: state.config.registration_mode.as_str(),
        embedded_relay_enabled: state.embedded_relay_enabled,
        web_dir_configured: state.web_dir.is_some(),
    }))
}

/// `GET /api/v1/admin/users`：全部账号列表（含设备分类计数与禁用状态），按注册时间倒序。
pub async fn list_users(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminUsersResponse>, ServerError> {
    let users = state
        .store
        .list_all_users()
        .await?
        .into_iter()
        .map(|(user, counts)| AdminUserView {
            id: user.id,
            username: user.username,
            device_count: counts.host_count,
            controller_count: counts.controller_count,
            disabled: user.disabled,
            created_at: user.created_at.to_rfc3339(),
        })
        .collect();
    Ok(Json(AdminUsersResponse { users }))
}

/// `GET /api/v1/admin/users/{id}`：单账号详情与名下全部设备；账号不存在返回 404。
pub async fn get_user(
    State(state): State<AppState>,
    _auth: AdminToken,
    Path(user_id): Path<String>,
) -> Result<Json<AdminUserDetailResponse>, ServerError> {
    Ok(Json(build_user_detail(&state, user_id).await?))
}

/// `PATCH /api/v1/admin/users/{id}`：按需禁用/启用账号或重置其密码。
///
/// 语义：
/// - 禁用后该账号已签发的全部 Bearer 会话在下一次鉴权时立即失效（会话校验每次读取禁用状态）；
/// - 密码重置沿用与注册相同的 Argon2id 参数与长度策略（最少 8 字符、至多 128 字节）；
/// - 账号不存在返回 404。
pub async fn patch_user(
    State(state): State<AppState>,
    _auth: AdminToken,
    Path(user_id): Path<String>,
    Json(payload): Json<AdminPatchUserRequest>,
) -> Result<Json<AdminUserDetailResponse>, ServerError> {
    // 空操作 PATCH 仅校验账号存在性并返回最新详情，避免歧义写库。
    // 纯空白等价于未提供（空值判定用 trim）；但校验与哈希一律用原始值，与注册/登录口径严格一致，
    // 避免「注册存带空格原值、重置存 trim 后值」导致同一密码两条路径哈希不同、登录边界失效。
    let new_password = payload
        .password
        .as_deref()
        .filter(|raw| !raw.trim().is_empty());
    if payload.disabled.is_none() && new_password.is_none() {
        return Ok(Json(build_user_detail(&state, user_id).await?));
    }

    // 先按注册同款策略校验长度（最少 8 字符、至多 128 字节），再完成昂贵的 Argon2id 哈希落库，
    // 确保过短/超长密码在任何写入之前即被拒绝，不会残留半截更新。
    let phc_hash: Option<String> = if let Some(password_plain) = new_password {
        validate_password(password_plain)?;
        let password_zero = Zeroizing::new(password_plain.to_owned());
        let params = state.password_params;
        let hash = task::spawn_blocking(move || hash_password(password_zero.as_str(), params))
            .await
            .map_err(|err| ServerError::Internal(format!("密码哈希后台任务异常：{err}")))?;
        Some(hash?.to_string())
    } else {
        None
    };

    if let Some(disabled) = payload.disabled {
        state
            .store
            .set_user_disabled(user_id.clone(), disabled)
            .await?;
    }
    if let Some(hash) = phc_hash {
        state.store.set_user_password(user_id.clone(), hash).await?;
    }
    Ok(Json(build_user_detail(&state, user_id).await?))
}

/// `DELETE /api/v1/admin/users/{id}`：级联删除账号（名下设备与会话经外键自动清理，不可恢复）。
pub async fn delete_user(
    State(state): State<AppState>,
    _auth: AdminToken,
    Path(user_id): Path<String>,
) -> Result<Json<StatusOkResponse>, ServerError> {
    if !state.store.delete_user_cascade(user_id.clone()).await? {
        return Err(ServerError::NotFound(format!("未找到用户 {user_id}")));
    }
    Ok(Json(StatusOkResponse { status: "ok" }))
}

/// `GET /api/v1/admin/config`：只读运行配置摘要（运行期变更配置不在本功能范围）。
pub async fn get_config(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminConfigResponse>, ServerError> {
    Ok(Json(AdminConfigResponse {
        registration_mode: state.config.registration_mode.as_str(),
        bind: state.config.bind.to_string(),
        public_relay_url: state.config.public_relay_url.clone(),
        embedded_relay_enabled: state.embedded_relay_enabled,
        web_dir_configured: state.web_dir.is_some(),
    }))
}

/// `GET /api/v1/admin/invite-code`：当前生效的邀请码完整值。
pub async fn get_invite_code(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminInviteCodeResponse>, ServerError> {
    let current = state
        .invite_code
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let code = current.ok_or_else(|| ServerError::Forbidden("当前未配置邀请码".to_owned()))?;
    Ok(Json(AdminInviteCodeResponse { invite_code: code }))
}

/// `POST /api/v1/admin/invite-code/rotate`：重新生成 32 位 hex 邀请码（与 `openssl rand -hex 16` 同形），旧码立即失效。
///
/// 仅 `invite` 注册模式可用；新码写入运行时可变句柄，`config.invite_code` 保持启动初始值不变。
pub async fn rotate_invite_code(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminRotateInviteCodeResponse>, ServerError> {
    if state.config.registration_mode != RegistrationMode::Invite {
        return Err(ServerError::Forbidden(
            "当前服务器未开启邀请注册模式".to_owned(),
        ));
    }
    let code = Uuid::new_v4().simple().to_string();
    let mut guard = state
        .invite_code
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(code.clone());
    let rotated_at = Utc::now().to_rfc3339();
    tracing::info!(rotated_at = %rotated_at, "管理后台已重新生成邀请码，旧邀请码立即失效");
    Ok(Json(AdminRotateInviteCodeResponse {
        invite_code: code,
        rotated_at,
    }))
}

/// `GET /api/v1/admin/sessions`：当前全部有效会话（未吊销且未过期），按创建时间倒序。
pub async fn list_sessions(
    State(state): State<AppState>,
    _auth: AdminToken,
) -> Result<Json<AdminSessionsResponse>, ServerError> {
    let sessions = state
        .store
        .list_active_sessions(Utc::now())
        .await?
        .into_iter()
        .map(|session| AdminSessionView {
            user_id: session.user_id,
            username: session.username,
            created_at: session.created_at.to_rfc3339(),
            expires_at: session.expires_at.to_rfc3339(),
        })
        .collect();
    Ok(Json(AdminSessionsResponse { sessions }))
}

// ===== 内部辅助 =====

/// 组装单账号详情视图（账号记录 + 名下设备实时在线状态）；账号不存在返回 `NotFound`。
async fn build_user_detail(
    state: &AppState,
    user_id: String,
) -> Result<AdminUserDetailResponse, ServerError> {
    let now = Utc::now();
    let Some((user, _counts)) = state
        .store
        .get_user_with_device_counts(user_id.clone())
        .await?
    else {
        return Err(ServerError::NotFound(format!("未找到用户 {user_id}")));
    };
    let devices = state.store.list_devices_for_user(user.id.clone()).await?;
    Ok(AdminUserDetailResponse {
        id: user.id,
        username: user.username,
        disabled: user.disabled,
        created_at: user.created_at.to_rfc3339(),
        devices: devices
            .into_iter()
            .map(|device| {
                // 先计算在线状态（借用整个 `device`），再逐字段移动，避免 `name` 部分移动后借用失败。
                let online = device.is_online(now, state.config.heartbeat_ttl);
                AdminDeviceView {
                    endpoint_id: device.endpoint_id,
                    name: device.name,
                    os: device.os.as_str(),
                    role: device.role.as_str(),
                    online,
                    last_seen_at: device.last_seen_at.to_rfc3339(),
                }
            })
            .collect(),
    })
}
