//! 中继管理端点：外部（家宽）中继通告注册与全量设备目录快照下发。
//!
//! 安全边界：
//! - 两个端点仅接受 `Authorization: Bearer <relay_admin_token>`（常数时间比较），未配置令牌时
//!   端点恒返回 `403`，功能不启用；
//! - 全局滑动窗口限流（每 60 秒最多 120 次），防管理令牌被猜测洪泛；
//! - 快照仅含 `endpoint_id` 与账号禁用聚合标记，不含设备名、寻址地址等隐私字段。
//!
//! @author kongweiguang

use std::{
    collections::VecDeque,
    sync::Mutex,
    time::Duration,
};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, header::AUTHORIZATION},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    error::ServerError,
    http::AppState,
    security::constant_time_eq,
};

/// 管理端点全局限流窗口长度（60 秒）。
const ADMIN_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
/// 管理端点全局滑动窗口内允许的最大请求次数。
const ADMIN_RATE_LIMIT_MAX: usize = 120;

/// 外部中继通告：一组配套的下放材料（中继地址、QAD 端口与 QAD 证书 PEM），
/// 由家宽中继实例上报，健康检查在新鲜度窗口内整组下发，超时整组回退内置中继。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelayAnnouncement {
    pub relay_url: String,
    pub relay_quic_port: u16,
    pub relay_quic_cert_pem: String,
    pub updated_at: DateTime<Utc>,
}

/// 外部中继通告注册表：单值覆盖存储当前通告，并以可配置 TTL 判定新鲜度。
pub struct RelayAnnouncementRegistry {
    current: Mutex<Option<RelayAnnouncement>>,
    ttl: Duration,
}

impl RelayAnnouncementRegistry {
    /// 以指定新鲜度 TTL 创建空注册表。
    pub fn new(ttl: Duration) -> Self {
        Self {
            current: Mutex::new(None),
            ttl,
        }
    }

    /// 注册或覆盖当前外部中继通告（幂等单值语义，刷新心跳时间戳）。
    pub fn record(
        &self,
        relay_url: String,
        relay_quic_port: u16,
        relay_quic_cert_pem: String,
        now: DateTime<Utc>,
    ) -> RelayAnnouncement {
        let announcement = RelayAnnouncement {
            relay_url,
            relay_quic_port,
            relay_quic_cert_pem,
            updated_at: now,
        };
        let mut guard = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(announcement.clone());
        announcement
    }

    /// 若当前通告在新鲜度窗口内返回其克隆，否则返回 `None`（触发内置中继回退）。
    pub fn fresh(&self, now: DateTime<Utc>) -> Option<RelayAnnouncement> {
        let guard = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let announcement = guard.as_ref()?;
        let fresh_until =
            announcement.updated_at + chrono::TimeDelta::seconds(self.ttl.as_secs() as i64);
        if fresh_until > now {
            Some(announcement.clone())
        } else {
            None
        }
    }

    /// 返回当前通告（无论是否过期），供诊断与测试观测。
    pub fn current(&self) -> Option<RelayAnnouncement> {
        let guard = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clone()
    }
}

/// 管理端点全局限流器：60 秒滑动窗口内最多放行固定次数，超限返回 `429`。
#[derive(Debug, Default)]
pub struct AdminRateLimiter {
    window: Mutex<VecDeque<DateTime<Utc>>>,
}

impl AdminRateLimiter {
    /// 创建空限流器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 消费一次配额：窗口内超限返回 `TooManyRequests`（含 `Retry-After` 秒数），否则记入窗口。
    pub fn check(&self, now: DateTime<Utc>) -> Result<(), ServerError> {
        let mut guard = self
            .window
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cutoff =
            now - chrono::TimeDelta::seconds(ADMIN_RATE_LIMIT_WINDOW.as_secs() as i64);
        while guard.front().is_some_and(|ts| *ts < cutoff) {
            guard.pop_front();
        }
        if guard.len() >= ADMIN_RATE_LIMIT_MAX {
            // 最老的窗口条目离开窗口后即可再放行，据此给出精确 Retry-After。
            let oldest = guard.front().copied().unwrap_or(now);
            let free_at = oldest + chrono::TimeDelta::seconds(ADMIN_RATE_LIMIT_WINDOW.as_secs() as i64);
            let retry_after = free_at.signed_duration_since(now).num_seconds().max(1);
            return Err(ServerError::TooManyRequests {
                retry_after_secs: retry_after as u64,
            });
        }
        guard.push_back(now);
        Ok(())
    }
}

/// `POST /api/v1/relay/announce` 请求载荷（家宽中继实例上报当前中继地址、QAD 端口与 QAD 证书）。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnounceRelayRequest {
    pub relay_url: String,
    /// 外部随机 QAD UDP 端口（必须非零）。
    pub relay_quic_port: u16,
    /// 家宽中继实例当前生效的 QAD 证书链 PEM（经健康检查读自实例本地）。
    pub relay_quic_cert_pem: String,
}

/// `POST /api/v1/relay/announce` 成功响应载荷。
#[derive(Debug, Serialize)]
pub struct AnnounceRelayResponse {
    pub status: &'static str,
    pub updated_at: String,
}

/// 全量设备目录快照条目：仅含准入判定所需的 `endpoint_id` 与账号禁用聚合标记。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayDeviceSnapshotEntry {
    pub endpoint_id: String,
    pub disabled: bool,
}

/// `GET /api/v1/relay/devices-snapshot` 响应载荷（全账号视角，供家宽实例镜像同步）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelayDeviceSnapshotResponse {
    pub devices: Vec<RelayDeviceSnapshotEntry>,
}

/// 从请求头提取 Bearer 令牌；缺失或格式非法时返回 401。
fn extract_admin_bearer_token(headers: &HeaderMap) -> Result<String, ServerError> {
    let value = headers
        .get(AUTHORIZATION)
        .and_then(|val| val.to_str().ok())
        .and_then(|raw| raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            ServerError::Unauthorized(
                "Authorization 头格式必须为 Bearer <token>".to_owned(),
            )
        })?;
    Ok(value.to_owned())
}

/// 校验管理 Bearer 令牌：未配置 `--relay-admin-token` 时功能禁用（403），配置后做常数时间比较。
fn check_admin_token(
    state: &AppState,
    headers: &HeaderMap,
    now: DateTime<Utc>,
) -> Result<(), ServerError> {
    state.admin_rate_limiter.check(now)?;
    let configured = state
        .config
        .relay_admin_token
        .as_deref()
        .ok_or_else(|| {
            ServerError::Forbidden(
                "中继管理端点未启用（服务端未配置 --relay-admin-token）".to_owned(),
            )
        })?;
    let provided = extract_admin_bearer_token(headers)?;
    if constant_time_eq(provided.as_bytes(), configured.as_bytes()) {
        return Ok(());
    }
    Err(ServerError::Unauthorized("中继管理令牌无效".to_owned()))
}

/// `POST /api/v1/relay/announce`：注册或覆盖当前外部（家宽）中继通告并刷新新鲜度心跳。
pub async fn announce_relay(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<AnnounceRelayRequest>,
) -> Result<Json<AnnounceRelayResponse>, ServerError> {
    let now = Utc::now();
    check_admin_token(&state, &headers, now)?;

    let relay_url = crate::config::validate_relay_url_str(&payload.relay_url)?;
    if payload.relay_quic_port == 0 {
        return Err(ServerError::invalid_input(
            "relay_quic_port",
            "QAD UDP 端口不能为 0",
        ));
    }
    // 严格解析 PEM 证书链：仅包含 `BEGIN CERTIFICATE` 子串的伪造文本必须在入口拒绝，
    // 否则客户端拿到无效证书做 QAD 固定校验必然失败。
    let certs = rustls_pki_types::CertificateDer::pem_slice_iter(
        payload.relay_quic_cert_pem.as_bytes(),
    )
    .collect::<Result<Vec<_>, _>>();
    match certs {
        Ok(certs) if !certs.is_empty() => {}
        _ => {
            return Err(ServerError::invalid_input(
                "relay_quic_cert_pem",
                "QAD 证书 PEM 必须能解析出至少一张有效证书",
            ));
        }
    }

    let announcement = state
        .relay_announcement
        .record(relay_url, payload.relay_quic_port, payload.relay_quic_cert_pem, now);
    Ok(Json(AnnounceRelayResponse {
        status: "ok",
        updated_at: announcement.updated_at.to_rfc3339(),
    }))
}

/// `GET /api/v1/relay/devices-snapshot`：下发全量设备目录快照（家宽中继实例镜像同步数据源）。
pub async fn relay_devices_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RelayDeviceSnapshotResponse>, ServerError> {
    check_admin_token(&state, &headers, Utc::now())?;
    let entries = state.store.snapshot_relay_devices().await?;
    let devices = entries
        .into_iter()
        .map(|entry| RelayDeviceSnapshotEntry {
            endpoint_id: entry.endpoint_id,
            disabled: entry.disabled,
        })
        .collect();
    Ok(Json(RelayDeviceSnapshotResponse { devices }))
}
