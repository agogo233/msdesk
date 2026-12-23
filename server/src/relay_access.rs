//! 内置 Iroh Relay 访问控制：实现 `iroh-relay` 的 `AccessControl` 网关，对握手后已认证的
//! 客户端端点执行二次准入校验。
//!
//! 三种模式（`RelayAuthMode`）：
//! - `None`：默认放行（等同 iroh 内置 `AllowAll`，与历史行为 100% 兼容）；
//! - `Device`：仅放行设备目录中存在且所属账号未禁用的端点——主服务端查本地 `devices`
//!   表，家宽中继实例查本地 `relay_mirror_devices` 镜像表（数据源由构造器选择）；
//! - `Token`：对客户端 Bearer 中继访问密钥做常数时间比较（预留模式，需客户端
//!   `with_auth_token` 适配后启用）。
//!
//! 安全设计：
//! - 任何查询或校验失败一律 `fail-closed`（拒绝并附原因），绝不因数据源故障放行未知端点；
//! - 失败频率按端点滑动窗口限流，超限直接拒绝并跳过 SQLite 查询，防止未知端点洪泛
//!   反复压垮 SQLite 单连接；告警日志按时间窗限频。
//!
//! @author kongweiguang

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use iroh_relay::server::{Access, AccessControl, ClientRequest};
use tracing::{debug, warn};

use crate::{config::RelayAuthMode, security::constant_time_eq, storage::SqliteStore};

/// 单个端点失败滑动窗内允许的最大失败次数。
const FAILURE_GATE_MAX_PER_WINDOW: usize = 10;
/// 失败滑动窗时长（60 秒）。
const FAILURE_GATE_WINDOW: Duration = Duration::from_secs(60);
/// 失败网关最多追踪的独立端点数量上限（防内存洪泛）。
const FAILURE_GATE_MAX_KEYS: usize = 10_000;
/// 超限拒绝告警的限频窗口（5 分钟），避免恶意洪泛刷屏日志。
const FAILURE_GATE_WARN_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// 按端点滑动的认证失败限流网关：同一端点窗口内失败超过上限后直接拒绝并跳过数据库查询。
#[derive(Debug)]
pub struct FailureGate {
    table: Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>,
    last_warned_at: Mutex<Option<Instant>>,
}

impl Default for FailureGate {
    fn default() -> Self {
        Self::new()
    }
}

impl FailureGate {
    /// 创建空的失败限流网关。
    pub fn new() -> Self {
        Self {
            table: Mutex::new(HashMap::new()),
            last_warned_at: Mutex::new(None),
        }
    }

    /// 记录一次认证失败（滑动窗口裁剪），返回该端点当前是否已超限。
    fn record_failure(&self, endpoint: &str, now: DateTime<Utc>) -> bool {
        let mut guard = self
            .table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.len() >= FAILURE_GATE_MAX_KEYS && !guard.contains_key(endpoint) {
            evict_oldest_failure_entry(&mut guard);
        }
        let window = guard.entry(endpoint.to_owned()).or_default();
        let cutoff = now - chrono::TimeDelta::seconds(FAILURE_GATE_WINDOW.as_secs() as i64);
        while window.front().is_some_and(|ts| *ts < cutoff) {
            window.pop_front();
        }
        window.push_back(now);
        window.len() > FAILURE_GATE_MAX_PER_WINDOW
    }

    /// 判断端点是否已因失败超限而被直接拒绝（滑动窗口内失败数超过上限）。
    fn is_blocked(&self, endpoint: &str, now: DateTime<Utc>) -> bool {
        let cutoff = now - chrono::TimeDelta::seconds(FAILURE_GATE_WINDOW.as_secs() as i64);
        let guard = self
            .table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(endpoint).is_some_and(|window| {
            window.iter().filter(|ts| **ts >= cutoff).count() > FAILURE_GATE_MAX_PER_WINDOW
        })
    }

    /// 以限频窗口输出超限告警，避免高频重试刷屏。
    fn warn_blocked(&self, endpoint: &str) {
        let mut last = self
            .last_warned_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        if last.is_some_and(|ts| now.duration_since(*ts) < FAILURE_GATE_WARN_INTERVAL) {
            return;
        }
        *last = Some(now);
        warn!(
            endpoint = %endpoint,
            "中继认证失败频率超限，该端点窗口内直接被拒绝（fail-closed 限流）"
        );
    }
}

/// 表满时淘汰最早写入的失败条目（LRU 单条淘汰，与登录防爆破限流器策略一致）。
fn evict_oldest_failure_entry(table: &mut HashMap<String, VecDeque<DateTime<Utc>>>) {
    let oldest_key = table
        .iter()
        .filter(|(_, window)| !window.is_empty())
        .min_by_key(|(_, window)| window.front())
        .map(|(key, _)| key.clone());
    if let Some(key) = oldest_key {
        table.remove(&key);
    }
}

/// 中继访问控制网关：按 `RelayAuthMode` 对握手后已认证的端点执行二次准入判定。
pub struct RelayAccessControl {
    mode: RelayAuthMode,
    /// 主服务端设备目录数据源（`devices` 表）。
    local: Option<Arc<SqliteStore>>,
    /// 家宽中继实例镜像数据源（`relay_mirror_devices` 表）。
    mirror: Option<Arc<SqliteStore>>,
    /// `token` 模式的共享密钥（配置校验保证 token 模式下非空）。
    token: Option<Vec<u8>>,
    failures: Arc<FailureGate>,
}

impl std::fmt::Debug for RelayAccessControl {
    /// 仅输出认证模式，避免泄露密钥字节与数据库连接内部状态。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayAccessControl")
            .field("mode", &self.mode)
            .field("has_local_source", &self.local.is_some())
            .field("has_mirror_source", &self.mirror.is_some())
            .field("has_token", &self.token.is_some())
            .finish()
    }
}

impl RelayAccessControl {
    /// 构造默认放行网关（`RelayAuthMode::None`，行为与历史版本一致）。
    pub fn none() -> Self {
        Self {
            mode: RelayAuthMode::None,
            local: None,
            mirror: None,
            token: None,
            failures: Arc::new(FailureGate::new()),
        }
    }

    /// 构造设备目录准入网关。
    ///
    /// `use_mirror` 为 `true` 时查询本地镜像表（家宽中继实例场景），否则查询本实例
    /// `devices` 表（主服务端场景）。
    pub fn device(store: Arc<SqliteStore>, use_mirror: bool) -> Self {
        Self {
            mode: RelayAuthMode::Device,
            local: if use_mirror {
                None
            } else {
                Some(Arc::clone(&store))
            },
            mirror: if use_mirror { Some(store) } else { None },
            token: None,
            failures: Arc::new(FailureGate::new()),
        }
    }

    /// 构造共享密钥准入网关（`token` 模式）。
    pub fn token(secret: String) -> Self {
        Self {
            mode: RelayAuthMode::Token,
            local: None,
            mirror: None,
            token: Some(secret.into_bytes()),
            failures: Arc::new(FailureGate::new()),
        }
    }

    /// 返回网关当前生效的认证模式，供健康检查诊断与启动日志使用。
    pub fn mode(&self) -> RelayAuthMode {
        self.mode
    }

    /// 判定端点是否通过设备目录准入（数据源由构造器决定），任何故障均按拒绝处理。
    async fn device_admitted(&self, endpoint: &str) -> bool {
        if let Some(store) = &self.mirror {
            store
                .mirror_find_active(endpoint.to_owned())
                .await
                .is_ok_and(|active| active)
        } else if let Some(store) = &self.local {
            store
                .find_active_owner_by_endpoint_id(endpoint.to_owned())
                .await
                .is_ok_and(|found| found)
        } else {
            false
        }
    }
}

impl AccessControl for RelayAccessControl {
    /// 对握手后已认证的端点执行一次准入门控；失败路径带原因拒绝（fail-closed）。
    fn on_connect(&self, request: &ClientRequest) -> impl Future<Output = Access> + Send {
        let control = self.clone_arc();
        Box::pin(async move {
            let endpoint = request.endpoint_id().to_string();
            let now = Utc::now();
            match control.mode {
                RelayAuthMode::None => Access::Allow,
                RelayAuthMode::Token => {
                    // 与 device 模式一致：超限端点直接拒绝，不再消耗常数时间比较，防令牌爆破洪泛。
                    if control.failures.is_blocked(&endpoint, now) {
                        control.failures.warn_blocked(&endpoint);
                        return Access::Deny {
                            reason: Some("认证请求过于频繁，请稍后重试".to_owned()),
                        };
                    }
                    let expected = control.token.as_ref().expect("token 模式必须配置密钥");
                    let admitted = request
                        .auth_token()
                        .map(|provided| constant_time_eq(provided.as_bytes(), expected))
                        .unwrap_or(false);
                    if admitted {
                        Access::Allow
                    } else {
                        if control.failures.record_failure(&endpoint, now) {
                            control.failures.warn_blocked(&endpoint);
                        }
                        Access::Deny {
                            reason: Some("中继访问令牌无效".to_owned()),
                        }
                    }
                }
                RelayAuthMode::Device => {
                    if control.failures.is_blocked(&endpoint, now) {
                        control.failures.warn_blocked(&endpoint);
                        return Access::Deny {
                            reason: Some("认证请求过于频繁，请稍后重试".to_owned()),
                        };
                    }
                    if control.device_admitted(&endpoint).await {
                        Access::Allow
                    } else {
                        if control.failures.record_failure(&endpoint, now) {
                            control.failures.warn_blocked(&endpoint);
                        }
                        debug!(endpoint = %endpoint, "中继设备目录准入未命中，按 fail-closed 拒绝");
                        Access::Deny {
                            reason: Some("设备未登记或所属账号已禁用".to_owned()),
                        }
                    }
                }
            }
        })
    }
}

impl Clone for RelayAccessControl {
    fn clone(&self) -> Self {
        Self {
            mode: self.mode,
            local: self.local.clone(),
            mirror: self.mirror.clone(),
            token: self.token.clone(),
            failures: Arc::clone(&self.failures),
        }
    }
}

impl RelayAccessControl {
    /// 复制为 `Send` 的 `Arc` 句柄，供 `on_connect` 异步闭包跨 await 持有网关。
    fn clone_arc(&self) -> Arc<Self> {
        Arc::new(Self {
            mode: self.mode,
            local: self.local.clone(),
            mirror: self.mirror.clone(),
            token: self.token.clone(),
            failures: Arc::clone(&self.failures),
        })
    }
}
