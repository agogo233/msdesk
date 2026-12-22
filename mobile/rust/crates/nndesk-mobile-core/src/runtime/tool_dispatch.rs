//! `MobileCoreRuntime` 远端应用目录（V1/V2）、快速启动与 Plane 3 批量工具流连接路由（优先复用活跃会话，回退单飞轻量池并透明重连一次）。
//!
//! @author kongweiguang

use std::sync::{Arc, Weak};

use nndesk_application::{
    BulkChannelKind,
    ports::transport::{BulkStream, PeerAddress, PeerTransport},
};
use nndesk_transport::parse_share_ticket;

use crate::{
    error::MobileError,
    runtime::{
        MobileCoreRuntime,
        control_rpc::{
            ControlRpcHub, launch_remote_app_over_transport, query_remote_apps_over_transport,
            query_remote_apps_v2_over_transport,
        },
    },
    session::MobileRemoteSession,
    types::{MobileRemoteAppItem, MobileToolTarget, resolve_auth_wire_credential},
};

impl MobileCoreRuntime {
    /// 查询目标电脑已安装应用列表（V1）：优先复用活跃远控会话，否则走免视频 Plane 0 轻量连接。
    pub(crate) async fn list_remote_apps_inner(
        &self,
        target: &MobileToolTarget,
    ) -> Result<Vec<MobileRemoteAppItem>, MobileError> {
        if let Some(sess) = self.find_matching_live_session(target)
            && sess.active_transport().is_some()
        {
            return sess.list_remote_apps_inner().await;
        }
        let (peer, transport, rpc_hub) = self.connect_lightweight_with_rpc(target).await?;
        match query_remote_apps_over_transport(transport.as_ref(), &rpc_hub).await {
            Ok(apps) => Ok(apps),
            Err(_) => {
                self.lightweight_pool.evict(&peer.endpoint_id).await;
                let (_, fresh_transport, fresh_hub) =
                    self.connect_lightweight_with_rpc(target).await?;
                query_remote_apps_over_transport(fresh_transport.as_ref(), &fresh_hub).await
            }
        }
    }

    /// 查询目标电脑增强应用目录（V2，含运行态与窗口标题；对 `<= v0.1.10` 旧版被控端记忆 `ConfirmedLegacyV1` 并安全降级 V1）。
    pub(crate) async fn list_remote_apps_v2_inner(
        &self,
        target: &MobileToolTarget,
    ) -> Result<Vec<MobileRemoteAppItem>, MobileError> {
        if let Some(sess) = self.find_matching_live_session(target)
            && sess.active_transport().is_some()
        {
            return sess.list_remote_apps_v2_inner().await;
        }
        let (peer, transport, rpc_hub) = self.connect_lightweight_v3_aware_with_rpc(target).await?;
        match query_remote_apps_v2_over_transport(transport.as_ref(), &rpc_hub).await {
            Ok(apps) => Ok(apps),
            Err(_) => {
                self.lightweight_pool.evict(&peer.endpoint_id).await;
                let (_, fresh_transport, fresh_hub) =
                    self.connect_lightweight_v3_aware_with_rpc(target).await?;
                query_remote_apps_v2_over_transport(fresh_transport.as_ref(), &fresh_hub).await
            }
        }
    }

    /// 在目标电脑上一键拉起指定应用：优先复用拥有完整控制权的活跃远控会话，否则走免视频轻量连接。
    pub(crate) async fn launch_remote_app_inner(
        &self,
        target: &MobileToolTarget,
        app: MobileRemoteAppItem,
    ) -> Result<(), MobileError> {
        if let Some(sess) = self.find_matching_live_session(target)
            && sess.active_transport().is_some()
        {
            return sess.launch_remote_app_inner(app).await;
        }
        let (peer, transport, rpc_hub) = self.connect_lightweight_with_rpc(target).await?;
        match launch_remote_app_over_transport(transport.as_ref(), &rpc_hub, app.clone()).await {
            Ok(()) => Ok(()),
            Err(MobileError::PermissionDenied { reason }) => {
                Err(MobileError::PermissionDenied { reason })
            }
            Err(MobileError::InvalidArgument { reason }) => {
                Err(MobileError::InvalidArgument { reason })
            }
            Err(_) => {
                self.lightweight_pool.evict(&peer.endpoint_id).await;
                let (_, fresh_transport, fresh_hub) =
                    self.connect_lightweight_with_rpc(target).await?;
                launch_remote_app_over_transport(fresh_transport.as_ref(), &fresh_hub, app).await
            }
        }
    }

    /// 驱逐目标节点的失效轻量缓存连接并重新解析/建立最新可用 `PeerTransport`。
    pub(crate) async fn refresh_tool_transport(
        &self,
        target: &MobileToolTarget,
    ) -> Result<Arc<dyn PeerTransport>, MobileError> {
        if let Ok(parsed) = parse_share_ticket(&target.ticket_or_endpoint) {
            self.lightweight_pool
                .evict(&parsed.address.endpoint_id)
                .await;
        }
        self.resolve_tool_transport(target).await
    }

    /// 打开指定子通道的 Plane 3 `BulkStream`，若缓存轻量连接已断开则自动重连一次。
    pub(crate) async fn open_tool_bulk_stream(
        &self,
        target: &MobileToolTarget,
        kind: BulkChannelKind,
    ) -> Result<Box<dyn BulkStream>, MobileError> {
        let transport = self.resolve_tool_transport(target).await?;
        match transport.open_bulk_stream(kind).await {
            Ok(stream) => Ok(stream),
            Err(_) => {
                let fresh = self.refresh_tool_transport(target).await?;
                Ok(fresh.open_bulk_stream(kind).await?)
            }
        }
    }

    pub(crate) fn find_matching_live_session(
        &self,
        target: &MobileToolTarget,
    ) -> Option<Arc<MobileRemoteSession>> {
        if let Some(handle) = target.active_session_handle
            && let Some(sess) = self
                .active_sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&handle)
                .and_then(Weak::upgrade)
        {
            return Some(sess);
        }
        let target_ep = parse_share_ticket(&target.ticket_or_endpoint)
            .ok()?
            .address
            .endpoint_id;
        self.live_sessions()
            .into_iter()
            .find(|sess| sess.target_endpoint() == target_ep)
    }

    pub(crate) async fn connect_lightweight_with_rpc(
        &self,
        target: &MobileToolTarget,
    ) -> Result<(PeerAddress, Arc<dyn PeerTransport>, Arc<ControlRpcHub>), MobileError> {
        let peer = self
            .resolve_peer_address(
                &target.ticket_or_endpoint,
                &target.direct_addrs,
                target.relay_url.as_deref(),
            )
            .await?;
        let (transport, rpc_hub) = self
            .lightweight_pool
            .get_or_connect_with_rpc(
                &self.transport_hub,
                self.tokio_rt.handle(),
                peer.clone(),
                target.auth_kind.into(),
                resolve_auth_wire_credential(target.auth_kind, &target.credential),
                self.current_device_name(),
            )
            .await?;
        Ok((peer, transport, rpc_hub))
    }

    /// 获取或建立已完成 v3 `PeerCapabilitiesExt` 单次按需协商（或确认降级 `ConfirmedLegacyV1`）的免视频轻量连接。
    pub(crate) async fn connect_lightweight_v3_aware_with_rpc(
        &self,
        target: &MobileToolTarget,
    ) -> Result<(PeerAddress, Arc<dyn PeerTransport>, Arc<ControlRpcHub>), MobileError> {
        let peer = self
            .resolve_peer_address(
                &target.ticket_or_endpoint,
                &target.direct_addrs,
                target.relay_url.as_deref(),
            )
            .await?;
        let (transport, rpc_hub) = self
            .lightweight_pool
            .get_or_connect_v3_aware_via_endpoint(
                self.transport_hub.as_ref(),
                self.tokio_rt.handle(),
                peer.clone(),
                target.auth_kind.into(),
                resolve_auth_wire_credential(target.auth_kind, &target.credential),
                self.current_device_name(),
            )
            .await?;
        Ok((peer, transport, rpc_hub))
    }
}
