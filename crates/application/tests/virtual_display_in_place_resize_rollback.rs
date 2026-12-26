//! 应用层虚拟屏原地改分辨率错误传播与 `PendingDisplayAttach` 超时回滚回归测试（覆盖 B4 + B7）。

#[allow(dead_code)]
#[path = "support/reconnect_harness.rs"]
mod reconnect_harness;
#[allow(dead_code)]
#[path = "support/mod.rs"]
mod support;

use std::sync::{Arc, Mutex};

use chrono::Utc;
use nndesk_application::{
    AppError, CodecCapabilities, ControlMessage, DefaultHostAuthVerifier, DisplayDescriptor,
    HostSessionConfig, HostSessionOrchestrator, SessionVirtualDisplaySlots,
    host::host_orchestrator::PendingDisplayAttach,
    ports::media::{VirtualDisplayHandle, VirtualDisplayPort, VirtualDisplaySpec},
};
use nndesk_domain::{AccessPolicy, DeviceOs, StreamProfile, VirtualDisplayMode};

use crate::{
    reconnect_harness::{
        NoopInjector, connect_pair_with_host_transport, endpoint_id, physical_display,
    },
    support::MemoryPeerTransport,
};

#[derive(Default)]
struct MockResizePortState {
    next_id: u16,
    resize_result: Option<Result<Option<VirtualDisplayHandle>, AppError>>,
    resize_calls: Vec<(String, u32, u32, u16)>,
    detach_calls: Vec<String>,
}

struct MockResizePort {
    state: Mutex<MockResizePortState>,
}

impl MockResizePort {
    fn new() -> Self {
        Self {
            state: Mutex::new(MockResizePortState {
                next_id: 1,
                ..Default::default()
            }),
        }
    }
}

impl VirtualDisplayPort for MockResizePort {
    fn create_or_activate(
        &self,
        spec: VirtualDisplaySpec,
    ) -> Result<VirtualDisplayHandle, AppError> {
        let mut g = self.state.lock().expect("mock port lock");
        let id = g.next_id;
        g.next_id += 1;
        Ok(VirtualDisplayHandle {
            display_id: id,
            token: format!("slot={};device=\\\\.\\DISPLAY84", spec.slot),
            mode: spec.mode,
            slot: spec.slot,
        })
    }

    fn restore_physical_topology(&self, handle: &VirtualDisplayHandle) -> Result<(), AppError> {
        self.state
            .lock()
            .expect("mock port lock")
            .detach_calls
            .push(handle.token.clone());
        Ok(())
    }

    fn restore_all(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn resize_virtual_display(
        &self,
        handle: &VirtualDisplayHandle,
        width: u32,
        height: u32,
        refresh_hz: u16,
    ) -> Result<Option<VirtualDisplayHandle>, AppError> {
        let mut g = self.state.lock().expect("mock port lock");
        g.resize_calls
            .push((handle.token.clone(), width, height, refresh_hz));
        match g.resize_result.take() {
            Some(res) => res,
            None => Ok(Some(handle.clone())),
        }
    }
}

/// 回归验证（B4）：原地改分辨率返回 `Err` 时必须直接传播错误，绝不得静默转为破坏性 detach+recreate。
#[test]
fn resize_error_propagates_without_detaching_existing_super_screen() {
    let port = MockResizePort::new();
    let mut slots = SessionVirtualDisplaySlots::default();

    let initial = slots
        .attach_virtual_display(&port, 1, VirtualDisplaySpec::super_screen(1920, 1080, 60))
        .expect("initial attach");
    assert!(slots.is_super_screen_active());

    port.state.lock().expect("mock port lock").resize_result = Some(Err(AppError::Internal(
        "模拟 ChangeDisplaySettingsExW 失败".to_owned(),
    )));

    let err = slots
        .attach_virtual_display(&port, 1, VirtualDisplaySpec::super_screen(2560, 1440, 60))
        .expect_err("resize Err must propagate");
    assert!(err.to_string().contains("ChangeDisplaySettingsExW"));

    // 现有独占屏绝对不能被卸载，且槽位里仍保留原句柄。
    assert!(
        port.state
            .lock()
            .expect("mock port lock")
            .detach_calls
            .is_empty()
    );
    assert_eq!(slots.active_handles(), vec![initial]);
}

/// 回归验证（B7）：原地改分辨率（含经校验的 PnP 改名）轮询超时触发 `PendingDisplayAttach::rollback` 时：
/// 1. 绝不调用 `detach_virtual_display` 拆掉已有正常虚拟屏；
/// 2. 尽力将虚拟屏切回操作前的旧分辨率，并恢复会话 `active_display_id` 与协商参数。
#[tokio::test]
async fn pending_display_attach_rollback_preserves_screen_on_in_place_resize_timeout()
-> Result<(), AppError> {
    let port = Arc::new(MockResizePort::new());
    let mut caps = CodecCapabilities::baseline();
    caps.supports_virtual_display = true;
    caps.max_width = 3840;
    caps.max_height = 2400;
    caps.max_fps = 144;
    let host = Arc::new(
        HostSessionOrchestrator::new(
            AccessPolicy::default(),
            HostSessionConfig {
                host_name: "desk-host".to_owned(),
                host_os: DeviceOs::Windows,
                capabilities: caps.clone(),
                displays: vec![physical_display(0, true)],
                default_profile: StreamProfile::balanced(),
            },
            Arc::new(DefaultHostAuthVerifier),
            Some(Arc::clone(&port) as Arc<dyn VirtualDisplayPort>),
        )?
        .with_interactive_desktop(|| true),
    );

    let pin = host
        .rotate_temporary_pin([2, 7, 1, 8, 2, 8, 1, 8], Utc::now(), 600, false)
        .expect("pin");
    let viewer_id = endpoint_id("resize_rollback_viewer");
    let host_id = endpoint_id("desk_host");
    let (viewer_transport, host_transport) =
        MemoryPeerTransport::pair(viewer_id.clone(), host_id.clone());
    let (_viewer, record_res) = connect_pair_with_host_transport(
        &host,
        viewer_id,
        host_id,
        Box::new(viewer_transport),
        Box::new(host_transport),
        pin.code(),
        caps,
    )
    .await;
    let record = record_res?;
    let sid = record.session_id;
    let mut injector = NoopInjector;

    // 1. 先挂载初始独占屏（DISPLAY84）并提交到拓扑，使其成为已确认在线虚拟屏（1920x1080@60）。
    host.handle_control_message(
        sid,
        &ControlMessage::AttachVirtualDisplay {
            slot: 0,
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            mode: VirtualDisplayMode::SuperScreenExclusive,
        },
        &mut injector,
    )?;
    let (base_gen, initial_handle) = host
        .active_display_attachment(sid)
        .expect("initial attachment");
    let mut live = host.displays();
    live.push(DisplayDescriptor {
        id: initial_handle.display_id,
        name: r"\\.\DISPLAY84".to_owned(),
        model_name: Some("MttVDD".to_owned()),
        width: 1920,
        height: 1080,
        refresh_hz: 60,
        x: 1920,
        y: 0,
        is_primary: false,
        is_virtual: true,
        scale_percent: 100,
        dpi_scale_percent: 100,
    });
    host.try_commit_control_displays(
        sid,
        base_gen,
        live,
        Some((&initial_handle, initial_handle.display_id)),
    )
    .expect("commit initial virtual display");
    let negotiated_before = host
        .active_sessions()
        .into_iter()
        .find(|r| r.session_id == sid)
        .expect("session before resize")
        .negotiated;

    // 2. 发起原地改分辨率（2560x1440@60）并模拟经校验的 PnP 改名（DISPLAY84 -> DISPLAY86），但轮询超时未确认。
    port.state.lock().expect("mock port lock").resize_result =
        Some(Ok(Some(VirtualDisplayHandle {
            display_id: initial_handle.display_id,
            token: r"slot=0;device=\\.\DISPLAY86".to_owned(),
            mode: VirtualDisplayMode::SuperScreenExclusive,
            slot: 0,
        })));
    let mut attempt = PendingDisplayAttach::begin(&host, sid);
    host.handle_control_message(
        sid,
        &ControlMessage::AttachVirtualDisplay {
            slot: 0,
            width: 2560,
            height: 1440,
            refresh_hz: 60,
            mode: VirtualDisplayMode::SuperScreenExclusive,
        },
        &mut injector,
    )?;
    attempt.observe_attached(&host, sid);
    assert!(attempt.is_in_place_resize());

    // 3. 超时回滚：绝不拆屏、尽力切回旧分辨率 1920x1080@60、恢复会话协商参数。
    attempt.rollback(&host, sid)?;

    let g = port.state.lock().expect("mock port lock");
    assert!(
        g.detach_calls.is_empty(),
        "原地改分辨率超时回滚不得拆屏，但调用了 detach: {:?}",
        g.detach_calls
    );
    assert_eq!(
        g.resize_calls.last(),
        Some(&(r"slot=0;device=\\.\DISPLAY86".to_owned(), 1920, 1080, 60))
    );
    drop(g);

    let handles = host.session_virtual_displays(sid);
    assert_eq!(handles.len(), 1);
    assert_eq!(
        handles[0].display_id, initial_handle.display_id,
        "回滚后槽位句柄 display_id 必须还原，不得滞留为高位保留占位号"
    );
    assert!(
        host.active_display_attachment(sid).is_some(),
        "回滚后 active_display_id 与 display_slots 必须保持一致"
    );
    assert_eq!(
        host.active_sessions()
            .into_iter()
            .find(|r| r.session_id == sid)
            .expect("session after rollback")
            .negotiated,
        negotiated_before
    );
    Ok(())
}
