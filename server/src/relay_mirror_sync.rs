//! 家宽中继设备镜像同步任务：周期性从主服务端拉取全量设备快照，原子替换本实例镜像表。
//!
//! 设计说明：
//! - 启动即执行首轮同步，随后按固定间隔周期执行；
//! - 任何一轮失败（网络、鉴权、解析）都保留旧镜像继续服务（fail-safe），并以 5 分钟限频告警提示运维；
//! - 成功替换后设备目录变更最多一个周期生效，新设备在同步窗口内被认证网关 fail-closed 拒绝，
//!   客户端登录后的自愈重连会在窗口结束后自动恢复。
//!
//! @author kongweiguang

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use chrono::Utc;
use tokio::{
    sync::oneshot,
    task::JoinHandle,
    time::{MissedTickBehavior, interval},
};
use tracing::{info, warn};

use crate::{
    error::ServerError,
    http::relay_announce::RelayDeviceSnapshotResponse,
    storage::{SqliteStore, RelayMirrorEntry},
};

/// 同步失败的限频告警窗口（5 分钟），避免主服务端长时间不可用时日志刷屏。
const SYNC_WARN_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// 快照拉取的 HTTP 客户端超时上限。
const SYNC_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// 进程级共享的快照拉取客户端：复用连接池；显式禁用系统代理，
/// 避免内网镜像地址被 `HTTP_PROXY` 环境变量劫持到外部。
fn snapshot_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(SYNC_HTTP_TIMEOUT)
            .no_proxy()
            .build()
            .expect("构建镜像同步 HTTP 客户端不应失败")
    })
}

/// 同步失败限频告警状态（仅记录最近一次告警时间，避免热路径上的日志洪泛）。
#[derive(Debug, Default)]
pub struct SyncWarningGate {
    last_warned_at: Mutex<Option<Instant>>,
}

impl SyncWarningGate {
    /// 判断当前是否应输出失败告警：距上次告警超过限频窗口时返回 `true` 并刷新时间戳。
    pub fn should_warn(&self) -> bool {
        let mut guard = self
            .last_warned_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match *guard {
            Some(last) if last.elapsed() < SYNC_WARN_INTERVAL => false,
            _ => {
                *guard = Some(Instant::now());
                true
            }
        }
    }
}

/// 执行单轮镜像同步：拉取主服务端设备快照并整表替换本地镜像，返回写入行数。
///
/// 独立为可测函数，便于集成测试用本地服务端实例驱动同步路径。
pub async fn sync_once(
    store: &SqliteStore,
    base_url: &str,
    admin_token: &str,
) -> Result<u64, ServerError> {
    let url = format!(
        "{}/api/v1/relay/devices-snapshot",
        base_url.trim_end_matches('/')
    );
    let response = snapshot_client()
        .get(&url)
        .header("Authorization", format!("Bearer {admin_token}"))
        .send()
        .await
        .map_err(|err| ServerError::Internal(format!("拉取设备快照请求失败 `{url}`：{err}")))?;
    if !response.status().is_success() {
        return Err(ServerError::Internal(format!(
            "拉取设备快照返回异常状态码 {}",
            response.status()
        )));
    }
    let payload: RelayDeviceSnapshotResponse = response
        .json()
        .await
        .map_err(|err| ServerError::Internal(format!("解析设备快照响应失败：{err}")))?;
    // 上游数据异常（重复端点）时保留首条标记，避免整表替换事务因主键冲突回滚。
    let mut by_endpoint = std::collections::BTreeMap::new();
    for entry in payload.devices {
        let mirror = RelayMirrorEntry {
            endpoint_id: entry.endpoint_id.clone(),
            disabled: entry.disabled,
        };
        by_endpoint.entry(entry.endpoint_id).or_insert(mirror);
    }
    let entries: Vec<RelayMirrorEntry> = by_endpoint.into_values().collect();
    let written = store
        .replace_relay_mirror(entries, Utc::now())
        .await?;
    Ok(written)
}

/// 启动周期镜像同步任务：启动即同步，随后按 `interval` 周期执行；单轮失败保留旧镜像并限频告警。
pub fn spawn_mirror_sync_task(
    store: SqliteStore,
    base_url: String,
    admin_token: String,
    interval: Duration,
    shutdown_rx: oneshot::Receiver<()>,
) -> JoinHandle<()> {
    let gate = SyncWarningGate::default();
    tokio::spawn(async move {
        // 首轮不等待间隔，保证实例启动后立即具备镜像准入能力。
        match sync_once(&store, &base_url, &admin_token).await {
            Ok(written) => info!(
                written_devices = written,
                "设备镜像首轮同步成功，已整表替换本地镜像"
            ),
            Err(err) => {
                if gate.should_warn() {
                    warn!(
                        error = %err,
                        "设备镜像首轮同步失败，镜像暂为空（fail-closed 拒绝全部端点）；\
                         请检查主服务端可达性与 --relay-admin-token"
                    );
                }
            }
        }

        let mut ticks = interval(interval);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // 跳过首次立即可用的 tick（首轮已同步）。
        ticks.tick().await;

        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                _ = ticks.tick() => {
                    match sync_once(&store, &base_url, &admin_token).await {
                        Ok(written) => {
                            info!(written_devices = written, "设备镜像周期同步成功，已整表替换本地镜像");
                        }
                        Err(err) => {
                            if gate.should_warn() {
                                warn!(
                                    error = %err,
                                    "设备镜像周期同步失败，保留旧镜像继续服务；\
                                     请检查主服务端可达性与 --relay-admin-token"
                                );
                            }
                        }
                    }
                }
            }
        }
    })
}
