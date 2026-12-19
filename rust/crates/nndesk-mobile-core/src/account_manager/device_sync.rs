//! `MobileAccountManager` 受控主机同步、过滤入库与加密 Vault 凭据持久化辅助实现（从 `account_manager.rs` 拆出以保持单文件 <= 490 行）。
//!
//! @author kongweiguang

mod persistence;

use chrono::Utc;
use nndesk_application::ports::transport::PeerAddress;
use nndesk_domain::{
    Device, DeviceDiscoverySource, DeviceOs, DeviceStatus, EndpointIdentity, MacAddress,
    WakeOnLanConfig,
};

use super::{
    MOBILE_ACCOUNT_VAULT_KEY, MobileAccountManager, StoredMobileAccount,
    discovered_matches_session, same_server_url,
};
use crate::{
    error::MobileError,
    server_client::{
        ControllerRegisterOutcome, MobileServerClient, RegisterControllerRequest, ServerAuthDto,
        ServerDeviceDto, ServerHealthDto, parse_pem_certs_to_der,
    },
    types::default_mobile_device_name,
};

#[derive(Clone, Debug)]
struct StagedDeviceWrite {
    device: Device,
    previous: Option<Device>,
}

type StagedHealthMetadata = (
    Option<String>,
    Option<u16>,
    Option<[u16; 2]>,
    Option<String>,
);

impl MobileAccountManager {
    /// 手动刷新本机主控绑定与账号名下电脑列表；同样先完成持久化再提交内存快照。
    pub async fn sync_devices_internal(
        &self,
        device_name: &str,
        local_addr: &PeerAddress,
    ) -> Result<(), MobileError> {
        let stored = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .session
                .clone()
                .ok_or_else(|| MobileError::AuthFailed {
                    reason: "尚未登录自建服务器账号".to_owned(),
                })?
        };
        self.sync_devices_with_account(stored, device_name, local_addr)
            .await
    }

    /// 登录/注册的暂存凭据只有在这里完成注册、主机同步和 Vault 写入后才可提交。
    pub(crate) async fn sync_staged_devices_internal(
        &self,
        stored: StoredMobileAccount,
        device_name: &str,
        local_addr: &PeerAddress,
    ) -> Result<(), MobileError> {
        self.sync_devices_with_account(stored, device_name, local_addr)
            .await
    }

    async fn sync_devices_with_account(
        &self,
        stored: StoredMobileAccount,
        device_name: &str,
        local_addr: &PeerAddress,
    ) -> Result<(), MobileError> {
        let _sync_guard = self.sync_lock.lock().await;
        // 认证阶段的健康元数据只存在于 staged account，不能提前污染当前会话。
        let client = self.client_for_stored_account(&stored);
        let outcome = client
            .register_controller_device(
                &stored.server_url,
                &stored.token,
                &RegisterControllerRequest {
                    endpoint_id: self.local_endpoint.as_str().to_owned(),
                    name: if device_name.trim().is_empty() {
                        default_mobile_device_name(&self.client_os).to_owned()
                    } else {
                        device_name.trim().to_owned()
                    },
                    os: self.client_os.clone(),
                    role: "controller".to_owned(),
                    relay_url: self.registration_relay_url(&stored, local_addr),
                    direct_addrs: local_addr.direct_addrs.clone(),
                },
            )
            .await?;

        let env = client
            .list_host_devices(&stored.server_url, &stored.token)
            .await?;

        let mut synced_hosts = Vec::new();
        for dto in env.devices {
            if self.should_exclude_from_host_list(&dto) {
                continue;
            }
            if let Ok(ep) = EndpointIdentity::parse(&dto.endpoint_id) {
                synced_hosts.push((ep, dto));
            }
        }

        // 先在内存中完成所有读取、校验和旧快照采集；任何 staging 失败都尚未写 SQLite。
        let mut staged_devices = Vec::with_capacity(synced_hosts.len());
        for (ep, dto) in &synced_hosts {
            staged_devices.push(self.stage_synced_host_device(ep, dto).await?);
        }

        let legacy_mode = outcome == ControllerRegisterOutcome::LegacyServerFallback;
        if legacy_mode {
            self.diagnostics.record(
                "account",
                "自建服务端拒绝移动端 controller 注册，已降级为兼容旧服只读列表模式（请升级 nndesk-server 至 v0.1.1+ 开启同账号免密直连）",
            );
        }

        let now_secs = Utc::now().timestamp();
        let synced_count = synced_hosts.len();
        let mut peer_hints = std::collections::HashMap::new();
        let mut trusted_host_endpoints = std::collections::HashSet::new();
        let mut persisted_trusted = Vec::new();
        for (ep, dto) in &synced_hosts {
            let ep_str = ep.as_str().to_owned();
            if !legacy_mode {
                trusted_host_endpoints.insert(ep_str.clone());
                persisted_trusted.push(ep_str.clone());
            }
            peer_hints.insert(
                ep_str,
                PeerAddress {
                    endpoint_id: ep.clone(),
                    direct_addrs: dto.direct_addrs.clone(),
                    relay_url: dto.relay_url.clone().or_else(|| stored.relay_url.clone()),
                },
            );
        }

        let mut updated = stored.clone();
        updated.legacy_server_mode = legacy_mode;
        updated.synced_host_count = synced_count;
        updated.last_synced_unix_secs = Some(now_secs);
        updated.trusted_host_endpoints = persisted_trusted;

        // 设备与 Vault 组成一个带补偿回滚的提交边界；全部成功后才提交内存状态。
        self.persist_staged_sync(&staged_devices, &updated).await?;

        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.session = Some(updated.clone());
        guard.discovered_server_url = Some(updated.server_url.clone());
        guard.discovered_relay_url = updated.relay_url.clone();
        guard.discovered_quic_port = updated.relay_quic_port;
        guard.discovered_stun_ports = updated.relay_stun_ports;
        guard.discovered_cert_pem = updated.relay_quic_cert_pem.clone();
        guard.legacy_server_mode = updated.legacy_server_mode;
        guard.synced_host_count = updated.synced_host_count;
        guard.last_synced_unix_secs = updated.last_synced_unix_secs;
        guard.peer_hints = peer_hints;
        guard.trusted_host_endpoints = trusted_host_endpoints;
        Ok(())
    }

    /// 只暂存鉴权凭据和健康元数据；不修改 guard.session、discovered_*，也不提前写 Vault。
    pub(super) async fn stage_authenticated_account(
        &self,
        clean_url: &str,
        auth: ServerAuthDto,
    ) -> Result<StoredMobileAccount, MobileError> {
        let client = self.client_for_current_certs();
        // 健康结果只进入本地 staged 元数据；失败时也不能借用另一台服务器的 discovered_*。
        let metadata = match client.health(clean_url).await {
            Ok((health, _)) => (
                health.relay_url,
                health.relay_quic_port,
                health.relay_stun_ports,
                health.relay_quic_cert_pem,
            ),
            Err(_) => self.staged_health_fallback(clean_url),
        };
        let (relay_url, relay_quic_port, relay_stun_ports, relay_quic_cert_pem) = metadata;
        Ok(StoredMobileAccount {
            server_url: clean_url.to_owned(),
            username: auth.user.username,
            token: auth.token,
            relay_url,
            relay_quic_port,
            relay_stun_ports,
            relay_quic_cert_pem,
            legacy_server_mode: false,
            synced_host_count: 0,
            last_synced_unix_secs: None,
            trusted_host_endpoints: Vec::new(),
        })
    }

    /// 健康接口不可用时，仅允许同服会话或同服 probe 的旧元数据作为回退。
    fn staged_health_fallback(&self, clean_url: &str) -> StagedHealthMetadata {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match &guard.session {
            Some(session) if same_server_url(&session.server_url, clean_url) => (
                session.relay_url.clone(),
                session.relay_quic_port,
                session.relay_stun_ports,
                session.relay_quic_cert_pem.clone(),
            ),
            Some(_) => (None, None, None, None),
            None if guard
                .discovered_server_url
                .as_deref()
                .is_some_and(|url| same_server_url(url, clean_url)) =>
            {
                (
                    guard.discovered_relay_url.clone(),
                    guard.discovered_quic_port,
                    guard.discovered_stun_ports,
                    guard.discovered_cert_pem.clone(),
                )
            }
            None => (None, None, None, None),
        }
    }

    /// 清空本地内存账号状态与加密 Vault 凭据，并同步归零旧版服务端降级标记及发现的自建中继/QAD 证书元数据。
    /// 同时清除 STUN 端口，避免下个账号沿用上个账号的探测地址。
    pub(super) async fn clear_local_session(&self) -> Result<(), MobileError> {
        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.session = None;
            guard.discovered_server_url = None;
            guard.discovered_relay_url = None;
            guard.discovered_quic_port = None;
            guard.discovered_stun_ports = None;
            guard.discovered_cert_pem = None;
            guard.synced_host_count = 0;
            guard.last_synced_unix_secs = None;
            guard.legacy_server_mode = false;
            guard.peer_hints.clear();
            guard.trusted_host_endpoints.clear();
        }
        self.vault.delete_secret(MOBILE_ACCOUNT_VAULT_KEY).await?;
        Ok(())
    }

    fn should_exclude_from_host_list(&self, dto: &ServerDeviceDto) -> bool {
        if dto
            .endpoint_id
            .eq_ignore_ascii_case(self.local_endpoint.as_str())
        {
            return true;
        }
        if matches!(
            dto.role.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some("controller")
        ) {
            return true;
        }
        matches!(
            dto.os.trim().to_ascii_lowercase().as_str(),
            "android" | "ios"
        )
    }

    /// 在内存中构造设备聚合，并保留用于补偿回滚的旧快照；此处不写 SQLite。
    async fn stage_synced_host_device(
        &self,
        ep: &EndpointIdentity,
        dto: &ServerDeviceDto,
    ) -> Result<StagedDeviceWrite, MobileError> {
        let now = Utc::now();
        let os = match dto.os.trim().to_ascii_lowercase().as_str() {
            "windows" => DeviceOs::Windows,
            "macos" | "mac" => DeviceOs::MacOs,
            "linux" => DeviceOs::Linux,
            _ => DeviceOs::Unknown,
        };
        let previous = self.device_repo.find_by_endpoint(ep).await?;
        let mut device = match previous.clone() {
            Some(existing) => existing,
            None => Device::new(dto.name.clone(), ep.clone(), os, now)?,
        };
        if !dto.name.trim().is_empty() {
            let _ = device.rename(dto.name.clone(), now);
        }
        device.os = os;
        device.favorite = dto.favorite || device.favorite;
        device.discovery_source = DeviceDiscoverySource::Saved;
        device.status = if dto.online {
            DeviceStatus::Online
        } else {
            DeviceStatus::Offline
        };
        device.lan_addresses = dto.direct_addrs.clone();
        if dto.online {
            device.last_seen_at = Some(now);
        }
        if let Some(raw_mac) = dto.wol_mac.as_deref()
            && let Ok(mac) = MacAddress::parse(raw_mac)
        {
            let mut wol = WakeOnLanConfig::new(mac);
            if let Some(bcast) = dto
                .wol_broadcast
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                wol.broadcast_addr = bcast.trim().to_owned();
            }
            let _ = device.set_wol(Some(wol), now);
        }
        Ok(StagedDeviceWrite { device, previous })
    }

    /// 更新健康探测结果；跨服 probe 只返回健康数据，绝不覆盖当前会话的 discovered_* 或 Vault。
    pub(super) async fn record_health_metadata_and_persist(
        &self,
        health: &ServerHealthDto,
        expected_server_url: Option<&str>,
    ) {
        let updated_to_persist = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let may_commit = match (expected_server_url, guard.session.as_ref()) {
                (Some(expected), Some(session)) => same_server_url(&session.server_url, expected),
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => true,
            };
            if !may_commit {
                return;
            }
            guard.discovered_server_url = expected_server_url.map(str::to_owned);
            guard.discovered_relay_url = health.relay_url.clone();
            guard.discovered_quic_port = health.relay_quic_port;
            guard.discovered_stun_ports = health.relay_stun_ports;
            guard.discovered_cert_pem = health.relay_quic_cert_pem.clone();

            if let Some(sess) = guard.session.as_mut()
                && expected_server_url.is_none_or(|url| same_server_url(url, &sess.server_url))
                && (sess.relay_url != health.relay_url
                    || sess.relay_quic_port != health.relay_quic_port
                    || sess.relay_stun_ports != health.relay_stun_ports
                    || sess.relay_quic_cert_pem != health.relay_quic_cert_pem)
            {
                sess.relay_url = health.relay_url.clone();
                sess.relay_quic_port = health.relay_quic_port;
                sess.relay_stun_ports = health.relay_stun_ports;
                sess.relay_quic_cert_pem = health.relay_quic_cert_pem.clone();
                Some(sess.clone())
            } else {
                None
            }
        };

        if let Some(updated) = updated_to_persist
            && let Ok(encoded) = serde_json::to_vec(&updated)
            && let Err(err) = self
                .vault
                .store_secret(MOBILE_ACCOUNT_VAULT_KEY, &encoded)
                .await
        {
            self.diagnostics
                .record("account", format!("持久化刷新后的 QAD 证书提示失败：{err}"));
        }
    }

    pub(super) fn client_for_current_certs(&self) -> MobileServerClient {
        let pem = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match &guard.session {
                Some(session) if discovered_matches_session(&guard, session) => session
                    .relay_quic_cert_pem
                    .clone()
                    .or_else(|| guard.discovered_cert_pem.clone()),
                Some(session) => session.relay_quic_cert_pem.clone(),
                None => guard.discovered_cert_pem.clone(),
            }
        };
        self.client_for_cert_pem(pem.as_deref())
    }

    /// 注册中继只使用 staged 值或同服本地地址，避免把会话 A 的中继注册到服务器 B。
    fn registration_relay_url(
        &self,
        stored: &StoredMobileAccount,
        local_addr: &PeerAddress,
    ) -> Option<String> {
        if let Some(relay_url) = &stored.relay_url {
            return Some(relay_url.clone());
        }
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let may_use_local = match &guard.session {
            Some(session) => same_server_url(&session.server_url, &stored.server_url),
            None => guard
                .discovered_server_url
                .as_deref()
                .is_none_or(|url| same_server_url(url, &stored.server_url)),
        };
        if may_use_local {
            local_addr.relay_url.clone()
        } else {
            None
        }
    }

    /// 同步使用 staged account 的证书；只有同服且 staged 没有证书时才回退到 discovered 元数据。
    fn client_for_stored_account(&self, stored: &StoredMobileAccount) -> MobileServerClient {
        let pem = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if stored.relay_quic_cert_pem.is_some() {
                stored.relay_quic_cert_pem.clone()
            } else {
                let discovered_matches = match &guard.session {
                    Some(session) => {
                        same_server_url(&session.server_url, &stored.server_url)
                            && discovered_matches_session(&guard, session)
                    }
                    None => guard
                        .discovered_server_url
                        .as_deref()
                        .is_some_and(|url| same_server_url(url, &stored.server_url)),
                };
                if discovered_matches {
                    guard.discovered_cert_pem.clone()
                } else {
                    stored.relay_quic_cert_pem.clone()
                }
            }
        };
        self.client_for_cert_pem(pem.as_deref())
    }

    fn client_for_cert_pem(&self, pem: Option<&str>) -> MobileServerClient {
        let extra_der = parse_pem_certs_to_der(pem);
        MobileServerClient::new(&extra_der).unwrap_or_else(|_| self.api.clone())
    }
}

#[cfg(test)]
mod tests;
