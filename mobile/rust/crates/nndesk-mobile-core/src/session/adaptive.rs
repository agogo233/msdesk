//! 「自适应手机比例虚拟屏」状态机与会话侧执行动作：
//! - `AdaptiveDisplayState` 为纯状态机（可宿主单测），统一管理开关、待挂载、虚拟屏 ID、原物理屏与重连重挂；
//! - 会话侧负责把状态机给出的 `AdaptiveTopologyAction` 落实为切屏（先 `notify_display_switching`）或重新挂载。
//!
//! @author kongweiguang

use nndesk_application::AUTO_VIRTUAL_DISPLAY_SLOT;
use nndesk_domain::VirtualDisplayMode;
use nndesk_protocol::DisplayDescriptor;

use crate::{
    error::MobileError,
    session::{MobileRemoteSession, controls::compute_adaptive_mobile_virtual_resolution},
};

/// 一次自适应虚拟屏挂载请求的参数（重连后重挂沿用）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdaptiveDisplayRequest {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
}

/// 收到显示器拓扑后应执行的动作。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdaptiveTopologyAction {
    None,
    /// 切换观看到该虚拟屏（调用方必须先 `notify_display_switching`）。
    SwitchTo(u16),
    /// 虚拟屏在重连/服务接管后已消失，按原参数重新挂载。
    Reattach(AdaptiveDisplayRequest),
}

/// 自适应虚拟屏纯状态机。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AdaptiveDisplayState {
    pub enabled: bool,
    pub virtual_display_id: Option<u16>,
    pub pending_attach: bool,
    pub resync_pending: bool,
    pub request: Option<AdaptiveDisplayRequest>,
    pub previous_physical_display_id: Option<u16>,
    /// 发起挂载时已存在的虚拟屏 ID，用于在多块虚拟屏中精确识别新建的那块。
    pub known_virtual_ids: Vec<u16>,
}

impl AdaptiveDisplayState {
    /// 以连接时的活跃显示器初始化（只记录原物理屏，不开启自适应）。
    pub fn with_previous_display(previous: Option<u16>) -> Self {
        Self {
            previous_physical_display_id: previous,
            ..Self::default()
        }
    }

    /// 开始一次挂载请求：记录参数、原物理屏与已存在虚拟屏，等待拓扑回报新屏。
    pub fn begin_request(
        &mut self,
        request: AdaptiveDisplayRequest,
        current_active: Option<u16>,
        displays: &[DisplayDescriptor],
    ) {
        self.enabled = true;
        self.pending_attach = true;
        self.resync_pending = false;
        self.request = Some(request);
        if self.previous_physical_display_id.is_none() {
            self.previous_physical_display_id = current_active;
        }
        self.known_virtual_ids = displays
            .iter()
            .filter(|d| d.is_virtual)
            .map(|d| d.id)
            .collect();
    }

    /// 处理显示器拓扑更新，返回需要执行的动作。
    ///
    /// 设计原因：挂载等待期优先选“发起请求后新出现”的虚拟屏，避免多块虚拟屏时误切到手动建的那块；
    /// 重连后若原虚拟屏仍在则重新切过去同步视口，消失则按原参数重挂；稳态下虚拟屏被远端拔掉时清空 ID。
    pub fn on_topology(&mut self, displays: &[DisplayDescriptor]) -> AdaptiveTopologyAction {
        if !self.enabled {
            return AdaptiveTopologyAction::None;
        }
        let virtual_ids: Vec<u16> = displays
            .iter()
            .filter(|d| d.is_virtual)
            .map(|d| d.id)
            .collect();
        if self.pending_attach {
            let fresh = virtual_ids
                .iter()
                .rev()
                .find(|id| !self.known_virtual_ids.contains(id))
                .or_else(|| virtual_ids.last())
                .copied();
            if let Some(found) = fresh {
                self.virtual_display_id = Some(found);
                self.pending_attach = false;
                self.resync_pending = false;
                return AdaptiveTopologyAction::SwitchTo(found);
            }
            return AdaptiveTopologyAction::None;
        }
        if self.resync_pending {
            self.resync_pending = false;
            if let Some(vid) = self.virtual_display_id
                && virtual_ids.contains(&vid)
            {
                return AdaptiveTopologyAction::SwitchTo(vid);
            }
            self.virtual_display_id = None;
            return match self.request {
                Some(req) => {
                    self.pending_attach = true;
                    self.known_virtual_ids = virtual_ids;
                    AdaptiveTopologyAction::Reattach(req)
                }
                None => {
                    self.enabled = false;
                    AdaptiveTopologyAction::None
                }
            };
        }
        match self.virtual_display_id {
            Some(vid) if !virtual_ids.contains(&vid) => self.virtual_display_id = None,
            None => self.virtual_display_id = virtual_ids.last().copied(),
            Some(_) => {}
        }
        AdaptiveTopologyAction::None
    }

    /// 被控端拒绝挂载虚拟屏时回滚；返回是否确实发生了回滚（仅在等待挂载期间生效）。
    pub fn on_attach_rejected(&mut self) -> bool {
        if !self.pending_attach {
            return false;
        }
        self.enabled = false;
        self.pending_attach = false;
        self.resync_pending = false;
        self.request = None;
        self.known_virtual_ids.clear();
        true
    }

    /// 重连或服务接管成功后调用：旧连接上的在途挂载已作废，下次拓扑结算时统一重新切换或重挂自适应视口。
    pub fn arm_resync(&mut self) {
        if self.enabled {
            self.pending_attach = false;
            self.resync_pending = true;
        }
    }

    /// 关闭自适应，返回 `(待拔除虚拟屏, 待切回原物理屏)`。
    pub fn disable(&mut self) -> (Option<u16>, Option<u16>) {
        self.enabled = false;
        self.pending_attach = false;
        self.resync_pending = false;
        self.request = None;
        self.known_virtual_ids.clear();
        (
            self.virtual_display_id.take(),
            self.previous_physical_display_id.take(),
        )
    }

    /// 手动移除的虚拟屏恰好是自适应屏时同步关闭自适应状态。
    pub fn forget_if_matches(&mut self, display_id: u16) {
        if self.virtual_display_id == Some(display_id) {
            self.enabled = false;
            self.virtual_display_id = None;
            self.resync_pending = false;
            self.request = None;
        }
    }
}

impl MobileRemoteSession {
    /// 一键开关自适应虚拟屏的内部实现。
    pub(crate) async fn apply_adaptive_display_inner(
        &self,
        enabled: bool,
        phone_width_px: i32,
        phone_height_px: i32,
        refresh_hz: i32,
    ) -> Result<(), MobileError> {
        if enabled {
            let (width, height) =
                compute_adaptive_mobile_virtual_resolution(phone_width_px, phone_height_px);
            let request = AdaptiveDisplayRequest {
                width,
                height,
                refresh_hz: refresh_hz.clamp(30, 120) as u32,
            };
            let snap = self.orchestrator.snapshot();
            self.with_adaptive(|state| {
                state.begin_request(request, snap.active_display_id, &snap.displays);
            });
            if let Err(err) = self.send_adaptive_attach(request).await {
                self.with_adaptive(|state| state.on_attach_rejected());
                self.emit_snapshot_changed();
                return Err(err);
            }
        } else {
            let (maybe_vid, maybe_prev) = self.with_adaptive(AdaptiveDisplayState::disable);
            if let Some(prev) = maybe_prev {
                self.media_engine.notify_display_switching();
                let _ = self.orchestrator.switch_display(prev).await;
            }
            if let Some(vid) = maybe_vid {
                let _ = self.orchestrator.detach_virtual_display(vid).await;
            }
        }
        self.emit_snapshot_changed();
        Ok(())
    }

    /// 执行状态机给出的拓扑动作；切屏前必须先让解码器进入等待新流 IDR 状态。
    pub(crate) async fn run_adaptive_topology_action(&self, action: AdaptiveTopologyAction) {
        match action {
            AdaptiveTopologyAction::None => {}
            AdaptiveTopologyAction::SwitchTo(vid) => {
                self.media_engine.notify_display_switching();
                let _ = self.orchestrator.switch_display(vid).await;
            }
            AdaptiveTopologyAction::Reattach(request) => {
                if self.send_adaptive_attach(request).await.is_err() {
                    self.with_adaptive(|state| state.on_attach_rejected());
                }
            }
        }
    }

    /// 重连或服务接管成功后：先用重连快照里的拓扑立即同步，拓扑尚未到达时留给控制泵处理。
    pub(crate) async fn resync_adaptive_after_reconnect(&self, displays: &[DisplayDescriptor]) {
        let action = self.with_adaptive(|state| {
            state.arm_resync();
            if state.resync_pending && !displays.is_empty() {
                state.on_topology(displays)
            } else {
                AdaptiveTopologyAction::None
            }
        });
        self.run_adaptive_topology_action(action).await;
    }

    /// 在镜像状态锁内操作自适应状态机（闭包内禁止跨 await 与回调宿主）。
    pub(crate) fn with_adaptive<R>(&self, f: impl FnOnce(&mut AdaptiveDisplayState) -> R) -> R {
        let mut guard = self.mirror.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut guard.adaptive)
    }

    /// 以自动槽位发送挂载请求，允许与手动新建的虚拟屏并存。
    async fn send_adaptive_attach(
        &self,
        request: AdaptiveDisplayRequest,
    ) -> Result<(), MobileError> {
        self.orchestrator
            .attach_virtual_display(
                AUTO_VIRTUAL_DISPLAY_SLOT,
                request.width,
                request.height,
                request.refresh_hz,
                VirtualDisplayMode::Extend,
            )
            .await?;
        Ok(())
    }
}
