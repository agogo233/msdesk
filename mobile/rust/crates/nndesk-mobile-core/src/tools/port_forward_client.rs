//! 移动端本地 TCP 端口映射客户端（`MobilePortForwardClient`）：
//! 「更多 -> 端口映射」移动端核心实现，复用 `PortForwardService` 与 Plane 3 `BulkChannelKind::PortForward`，
//! 提供特权/冲突端口智能检测与推荐、本地 `127.0.0.1` 监听转发、实时活跃连接回调与零残留 Socket 释放。
//!
//! @author kongweiguang

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use nndesk_application::tools::port_forward::PortForwardService;
use nndesk_domain::{PortForwardDirection, PortMappingRule, PortProtocol};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use crate::tools::port_forward_probe::{
    check_local_tcp_port_standalone, infer_local_http_url_hint,
};
use crate::{
    error::MobileError,
    runtime::MobileCoreRuntime,
    tools::{
        port_forward_probe::{
            RunningListenerHandle, TunnelRuntimeEntry, bind_tokio_local_listener,
            map_tunnel_snapshot, parse_rule_uuid, stop_listener_handle,
        },
        port_forward_worker::{AcceptLoopContext, TunnelLiveMetrics, spawn_tunnel_accept_loop},
    },
    types::{
        MobileLocalPortCheck, MobilePortForwardListener, MobilePortForwardTunnel,
        MobilePortTunnelState, MobileToolTarget,
    },
};

/// 移动端本地 TCP 端口映射客户端对象（UniFFI 导出）。
#[derive(uniffi::Object)]
pub struct MobilePortForwardClient {
    runtime: Arc<MobileCoreRuntime>,
    target: MobileToolTarget,
    listener: Arc<dyn MobilePortForwardListener>,
    service: Arc<PortForwardService>,
    entries: Mutex<BTreeMap<Uuid, TunnelRuntimeEntry>>,
    next_seq: AtomicU64,
    client_cancel: CancellationToken,
    closed: AtomicBool,
}

impl Drop for MobilePortForwardClient {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.client_cancel.cancel();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        for entry in guard.values_mut() {
            if let Some(running) = entry.running.take() {
                running.cancel.cancel();
                running.accept_task.abort();
            }
        }
    }
}

#[uniffi::export]
impl MobilePortForwardClient {
    /// 检测手机本机 `127.0.0.1:<preferred_port>` 是否可直接绑定，并在冲突或 `< 1024` 特权受限时返回推荐空闲端口。
    pub fn check_local_port(&self, preferred_port: i32) -> MobileLocalPortCheck {
        let reserved = self.reserved_local_ports();
        check_local_tcp_port_standalone(preferred_port, &reserved)
    }

    /// 根据远端目标端口智能推荐一个手机本机当前可用的本地监听端口（例如 `5173 -> 5173`，`22 -> 10022`）。
    pub fn suggest_local_port(&self, remote_port: i32) -> i32 {
        self.check_local_port(remote_port).suggested_port
    }

    /// 同步读取当前全部端口映射隧道列表与实时连接/流量指标快照。
    pub fn list_tunnels(&self) -> Vec<MobilePortForwardTunnel> {
        self.collect_tunnels_snapshot()
    }

    /// 添加并立即开启一条本地 TCP 转发规则（`local_port = 0` 时自动按 `remote_port` 智能分配空闲端口）。
    pub async fn add_tunnel(
        self: Arc<Self>,
        name: String,
        local_port: i32,
        remote_host: String,
        remote_port: i32,
    ) -> Result<MobilePortForwardTunnel, MobileError> {
        let client = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move {
                client
                    .add_tunnel_inner(name, local_port, remote_host, remote_port)
                    .await
            })
            .await
    }

    /// 动态启用或暂停指定端口映射规则；暂停时立即释放手机本地监听 Socket 并断开在途转发连接。
    pub async fn set_tunnel_enabled(
        self: Arc<Self>,
        rule_id: String,
        enabled: bool,
    ) -> Result<MobilePortForwardTunnel, MobileError> {
        let client = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move { client.set_tunnel_enabled_inner(&rule_id, enabled).await })
            .await
    }

    /// 移除指定端口映射规则并立即释放其本地监听 Socket（返回后同一本地端口可零延迟重新绑定）。
    pub async fn remove_tunnel(self: Arc<Self>, rule_id: String) -> Result<bool, MobileError> {
        let client = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move { client.remove_tunnel_inner(&rule_id).await })
            .await
    }

    /// 关闭端口映射客户端，立即停止全部本地监听 Socket 与活跃子流。
    pub async fn close_client(self: Arc<Self>) {
        let client = Arc::clone(&self);
        let _ = self
            .runtime
            .spawn_on_tokio(async move {
                client.close_all_inner().await;
                Ok::<_, MobileError>(())
            })
            .await;
    }
}

impl MobilePortForwardClient {
    /// 打开端口映射客户端并预先核验到目标电脑的活跃会话或免视频轻量连接可达。
    pub(crate) async fn open(
        runtime: Arc<MobileCoreRuntime>,
        target: MobileToolTarget,
        listener: Arc<dyn MobilePortForwardListener>,
    ) -> Result<Arc<Self>, MobileError> {
        let _ = runtime.resolve_tool_transport(&target).await?;
        let client = Arc::new(Self {
            runtime,
            target,
            listener,
            service: Arc::new(PortForwardService::new()),
            entries: Mutex::new(BTreeMap::new()),
            next_seq: AtomicU64::new(1),
            client_cancel: CancellationToken::new(),
            closed: AtomicBool::new(false),
        });
        client.notify_tunnels_updated();
        Ok(client)
    }

    async fn add_tunnel_inner(
        self: &Arc<Self>,
        raw_name: String,
        local_port: i32,
        raw_remote_host: String,
        remote_port: i32,
    ) -> Result<MobilePortForwardTunnel, MobileError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(MobileError::Cancelled {
                reason: "端口映射客户端已关闭".to_owned(),
            });
        }
        if !(1..=65535).contains(&remote_port) {
            return Err(MobileError::invalid_arg(
                "远端目标端口必须在 1..=65535 之间",
            ));
        }
        let target_port = remote_port as u16;
        let target_host = {
            let trimmed = raw_remote_host.trim();
            if trimmed.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                trimmed.to_owned()
            }
        };

        let effective_local_port = if local_port == 0 {
            self.suggest_local_port(remote_port) as u16
        } else if !(1024..=65535).contains(&local_port) {
            let check = self.check_local_port(local_port);
            return Err(MobileError::invalid_arg(check.reason.unwrap_or_else(
                || {
                    format!(
                        "本地端口 {local_port} 不可用，建议使用 {}",
                        check.suggested_port
                    )
                },
            )));
        } else {
            local_port as u16
        };

        let clean_name = {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                format!("转发 {target_host}:{target_port}")
            } else {
                trimmed.chars().take(64).collect()
            }
        };

        let rule_id = Uuid::new_v4();
        let rule = PortMappingRule {
            id: rule_id,
            name: clean_name,
            protocol: PortProtocol::Tcp,
            direction: PortForwardDirection::LocalToRemote,
            bind_host: "127.0.0.1".to_owned(),
            bind_port: effective_local_port,
            target_host,
            target_port,
            enabled: true,
        };
        if let Err(err) = self.service.upsert_rule(rule.clone()) {
            let check = self.check_local_port(i32::from(effective_local_port));
            return Err(MobileError::Conflict {
                reason: format!("{err}（建议使用空闲端口 {}）", check.suggested_port),
            });
        }

        let (tokio_listener, bound_port) = match bind_tokio_local_listener(
            self.runtime.tokio_rt.handle(),
            effective_local_port,
        ) {
            Ok(pair) => pair,
            Err(io_err) => {
                self.service.remove_rule(rule_id);
                let check = self.check_local_port(i32::from(effective_local_port));
                return Err(MobileError::Conflict {
                    reason: format!(
                        "手机本地端口 {effective_local_port} 已被占用（{io_err}），建议使用空闲端口 {}",
                        check.suggested_port
                    ),
                });
            }
        };

        let metrics = TunnelLiveMetrics::new();
        let running = self.spawn_running_handle(rule_id, tokio_listener, metrics.clone());
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            guard.insert(
                rule_id,
                TunnelRuntimeEntry {
                    created_seq: seq,
                    local_port: bound_port,
                    state: MobilePortTunnelState::Listening,
                    metrics,
                    running: Some(running),
                },
            );
        }
        self.notify_tunnels_updated();
        self.tunnel_snapshot_by_id(rule_id)
            .ok_or_else(|| MobileError::internal("读取新建端口映射规则快照失败"))
    }

    async fn set_tunnel_enabled_inner(
        self: &Arc<Self>,
        raw_id: &str,
        enabled: bool,
    ) -> Result<MobilePortForwardTunnel, MobileError> {
        let id = parse_rule_uuid(raw_id)?;
        let mut rule = self
            .service
            .list_rules()
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| MobileError::NotFound {
                reason: format!("未找到端口映射规则 {raw_id}"),
            })?;

        if !enabled {
            let old_running = {
                let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
                guard.get_mut(&id).and_then(|entry| {
                    entry.state = MobilePortTunnelState::Stopped;
                    entry.running.take()
                })
            };
            if let Some(handle) = old_running {
                stop_listener_handle(handle).await;
            }
            rule.enabled = false;
            self.service.upsert_rule(rule)?;
            self.notify_tunnels_updated();
            return self
                .tunnel_snapshot_by_id(id)
                .ok_or_else(|| MobileError::NotFound {
                    reason: format!("未找到端口映射规则 {raw_id}"),
                });
        }

        if rule.enabled
            && self
                .entries
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&id)
                .is_some_and(|e| e.running.is_some())
        {
            return self
                .tunnel_snapshot_by_id(id)
                .ok_or_else(|| MobileError::NotFound {
                    reason: format!("未找到端口映射规则 {raw_id}"),
                });
        }

        rule.enabled = true;
        self.service.upsert_rule(rule.clone())?;
        let (tokio_listener, bound_port) =
            match bind_tokio_local_listener(self.runtime.tokio_rt.handle(), rule.bind_port) {
                Ok(pair) => pair,
                Err(io_err) => {
                    let mut revert = rule.clone();
                    revert.enabled = false;
                    let _ = self.service.upsert_rule(revert);
                    let check = self.check_local_port(i32::from(rule.bind_port));
                    return Err(MobileError::Conflict {
                        reason: format!(
                            "重新启用失败：本地端口 {} 已被占用（{io_err}），推荐 {}",
                            rule.bind_port, check.suggested_port
                        ),
                    });
                }
            };

        let metrics = TunnelLiveMetrics::new();
        let running = self.spawn_running_handle(id, tokio_listener, metrics.clone());
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.get_mut(&id) {
                entry.local_port = bound_port;
                entry.state = MobilePortTunnelState::Listening;
                entry.metrics = metrics;
                entry.running = Some(running);
            }
        }
        self.notify_tunnels_updated();
        self.tunnel_snapshot_by_id(id)
            .ok_or_else(|| MobileError::internal("读取已启用端口映射规则快照失败"))
    }

    async fn remove_tunnel_inner(&self, raw_id: &str) -> Result<bool, MobileError> {
        let id = parse_rule_uuid(raw_id)?;
        let existed = self.service.remove_rule(id);
        let old_running = {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(&id).and_then(|mut e| e.running.take())
        };
        if let Some(handle) = old_running {
            stop_listener_handle(handle).await;
        }
        if existed {
            self.notify_tunnels_updated();
        }
        Ok(existed)
    }

    async fn close_all_inner(&self) {
        self.closed.store(true, Ordering::Release);
        self.client_cancel.cancel();
        let handles: Vec<RunningListenerHandle> = {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let out = guard
                .values_mut()
                .filter_map(|e| e.running.take())
                .collect();
            guard.clear();
            out
        };
        for rule in self.service.list_rules() {
            self.service.remove_rule(rule.id);
        }
        for handle in handles {
            stop_listener_handle(handle).await;
        }
    }

    fn spawn_running_handle(
        self: &Arc<Self>,
        rule_id: Uuid,
        listener: TcpListener,
        metrics: TunnelLiveMetrics,
    ) -> RunningListenerHandle {
        let rule_cancel = self.client_cancel.child_token();
        let weak_self: Weak<Self> = Arc::downgrade(self);
        let on_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(strong) = weak_self.upgrade()
                && !strong.closed.load(Ordering::Acquire)
            {
                strong.notify_tunnels_updated();
            }
        });
        let accept_task = spawn_tunnel_accept_loop(
            listener,
            AcceptLoopContext {
                runtime: Arc::clone(&self.runtime),
                target: self.target.clone(),
                service: Arc::clone(&self.service),
                rule_id,
                metrics,
                rule_cancel: rule_cancel.clone(),
                on_changed,
            },
        );
        RunningListenerHandle {
            cancel: rule_cancel,
            accept_task,
        }
    }

    fn reserved_local_ports(&self) -> BTreeSet<u16> {
        self.service
            .list_rules()
            .into_iter()
            .filter(|r| r.enabled)
            .map(|r| r.bind_port)
            .collect()
    }

    fn collect_tunnels_snapshot(&self) -> Vec<MobilePortForwardTunnel> {
        let rules = self.service.list_rules();
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut combined: Vec<(u64, MobilePortForwardTunnel)> = rules
            .into_iter()
            .map(|rule| {
                let id = rule.id;
                map_tunnel_snapshot(rule, guard.get(&id))
            })
            .collect();
        combined.sort_by_key(|(seq, _)| *seq);
        combined.into_iter().map(|(_, item)| item).collect()
    }

    fn tunnel_snapshot_by_id(&self, id: Uuid) -> Option<MobilePortForwardTunnel> {
        let target_id = id.to_string();
        self.collect_tunnels_snapshot()
            .into_iter()
            .find(|t| t.rule_id == target_id)
    }

    fn notify_tunnels_updated(&self) {
        let snapshot = self.collect_tunnels_snapshot();
        self.listener.on_tunnels_updated(snapshot);
    }
}
