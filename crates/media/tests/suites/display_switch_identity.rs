//! B3.1 `DeviceName` 强校验与 B3.2 `PendingSwitchRollbackCapturer` 回滚重选回归测试。
//!
//! @author kongweiguang

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU64},
    },
    time::{Duration, Instant},
};

use crossbeam_channel::bounded;
use nndesk_application::{
    AppError,
    ports::media::{
        CaptureOutcome, CapturedFrame, DisplayInfo, EncodedPacketMeta, EncoderConfig,
        ScreenCapturer, VideoEncoder,
    },
};
use nndesk_domain::{CursorCaptureMode, VideoCodecKind};
use tokio::sync::watch;

use super::{
    HostBudgetGate, HostLoopState, PendingSwitchRollbackCapturer,
    should_accept_confirmed_display_frame,
};
use crate::{
    input::CursorStateTracker,
    pipeline::{
        PendingDisplaySwitch,
        cursor_mailbox::{CursorMailbox, CursorModeControl},
        host_recovery::EncoderFailureTracker,
        still_keepalive::{SharedHostCounters, StillPacingTracker},
    },
};

struct RecordingCapturer {
    label: &'static str,
    selected: Arc<Mutex<Vec<u16>>>,
}

impl ScreenCapturer for RecordingCapturer {
    fn displays(&self) -> Result<Vec<DisplayInfo>, AppError> {
        Ok(vec![
            DisplayInfo {
                id: 0,
                name: r"\\.\DISPLAY1".to_owned(),
                is_primary: true,
                ..DisplayInfo::default()
            },
            DisplayInfo {
                id: 1,
                name: r"\\.\DISPLAY2".to_owned(),
                is_primary: false,
                ..DisplayInfo::default()
            },
        ])
    }

    fn select_display(&mut self, display_id: u16) -> Result<(), AppError> {
        self.selected
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(display_id);
        Ok(())
    }

    fn capture_next(&mut self, _timeout_ms: u32) -> Result<CaptureOutcome, AppError> {
        Ok(CaptureOutcome::Unchanged)
    }

    fn backend_label(&self) -> Option<&'static str> {
        Some(self.label)
    }
}

struct NoopEncoder;

impl VideoEncoder for NoopEncoder {
    fn kind(&self) -> VideoCodecKind {
        VideoCodecKind::H264
    }

    fn is_hardware(&self) -> bool {
        false
    }

    fn reconfigure(&mut self, _cfg: &EncoderConfig) -> Result<(), AppError> {
        Ok(())
    }

    fn request_keyframe(&mut self) {}

    fn encode(
        &mut self,
        _frame: &CapturedFrame,
        _out: &mut Vec<u8>,
    ) -> Result<EncodedPacketMeta, AppError> {
        Ok(EncodedPacketMeta {
            is_keyframe: true,
            encode_time_us: 1,
            is_hdr10: false,
            is_chroma_444: false,
        })
    }
}

type SwitchReplyRx = crossbeam_channel::Receiver<(u64, Result<u16, AppError>)>;

fn make_pending(
    target_display_id: u16,
    previous_display_id: u16,
    target_device_name: Option<&str>,
) -> (PendingDisplaySwitch, SwitchReplyRx) {
    let (reply_tx, reply_rx) = bounded(1);
    (
        PendingDisplaySwitch {
            command_id: 7,
            target_display_id,
            target_device_name: target_device_name.map(str::to_owned),
            reply: reply_tx,
            previous_display_id,
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled: Arc::new(AtomicBool::new(false)),
        },
        reply_rx,
    )
}

fn make_loop_state(
    capturer: Box<dyn ScreenCapturer>,
    label_slot: Arc<Mutex<Option<&'static str>>>,
    shared_active_display_id: Arc<AtomicU16>,
    active_display_id: u16,
    saved: PendingSwitchRollbackCapturer,
) -> HostLoopState {
    let (encoded_tx, _encoded_rx) = bounded(4);
    let (recovery_tx, _recovery_rx) = watch::channel(None);
    HostLoopState {
        startup_gate: None,
        startup_failures: 0,
        capturer,
        encoder: Box::new(NoopEncoder),
        recycle_pool: None,
        encoded_tx,
        counters: Arc::new(SharedHostCounters::new(1)),
        capture_backend_label: label_slot,
        active_display_id,
        shared_active_display_id,
        pending_display_switch: None,
        budget_gate: HostBudgetGate {
            paused: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
            min_active_seq: Arc::new(AtomicU64::new(0)),
        },
        frame_seq: 1,
        encoded_scratch: Vec::new(),
        cursor_tracker: CursorStateTracker::new(),
        cursor_mailbox: Arc::new(CursorMailbox::new()),
        cursor_mode: Arc::new(CursorModeControl::new(CursorCaptureMode::Excluded)),
        cursor_capture_epoch: 0,
        awaiting_cursor_epoch_frame: false,
        frame_interval: Duration::from_millis(16),
        captured_dimensions: None,
        last_pipeline_shape: None,
        still_frame: None,
        still_frame_cursor_epoch: 0,
        still_pacing: StillPacingTracker::new(Duration::from_millis(750), Instant::now()),
        pending_idr_reencode: false,
        idr_reencode_non_keyframe_attempts: 0,
        encoder_recovery: recovery_tx,
        encoder_failure_tracker: EncoderFailureTracker::new(),
        output_starved_since: None,
        accepted_without_output: 0,
        missing_display_retries: 0,
        missing_display_retry_since: None,
        missing_display_fallback_used: false,
        pending_switch_rollback_capturer: Some(saved),
        capture_lease_suspended: false,
    }
}

/// B3.1 回归：Windows 上双方 `DeviceName` 均非空时必须严格匹配，
/// 即使 `captured_display_id != previous_display_id` 也不得放行冲突设备名；
/// 合法重编号导致 ID 变化但 `DeviceName` 匹配时必须放行。
#[test]
fn confirmed_display_frame_requires_matching_windows_device_name() {
    let (pending, _rx) = make_pending(1, 0, Some(r"\\.\DISPLAY2"));
    // 冲突设备名：即便 captured_display_id (1) != previous_display_id (0) 也必须拒绝
    assert!(
        !should_accept_confirmed_display_frame(&pending, 1, Some(r"\\.\DISPLAY1")),
        "冲突 DeviceName 必须拒绝确认"
    );
    // 合法重编号：即便 captured_display_id (0) == previous_display_id (0)，DeviceName 匹配必须放行
    assert!(
        should_accept_confirmed_display_frame(&pending, 0, Some(r"\\.\display2")),
        "DeviceName 大小写不敏感匹配应允许重编号确认"
    );
    // 任一设备名缺失/空白时退回原有 ID 比对语义
    assert!(should_accept_confirmed_display_frame(&pending, 1, None));
    assert!(should_accept_confirmed_display_frame(
        &pending,
        1,
        Some("   ")
    ));
    assert!(!should_accept_confirmed_display_frame(&pending, 0, None));

    let (pending_no_name, _rx2) = make_pending(1, 0, None);
    assert!(should_accept_confirmed_display_frame(
        &pending_no_name,
        1,
        Some(r"\\.\DISPLAY1")
    ));
}

/// B3.2 回归：`recover_capture_failure_to_gdi` 在原 DXGI 已切到 B 后才切到 GDI，
/// 回滚时除恢复原采集器对象与标签外，必须显式调用 `select_display(previous_display_id)`。
#[test]
fn rollback_reselects_previous_display_when_saved_capturer_requires_it() {
    let dxgi_selections = Arc::new(Mutex::new(Vec::new()));
    let gdi_selections = Arc::new(Mutex::new(Vec::new()));
    let label_slot = Arc::new(Mutex::new(Some("GDI")));
    let shared_active = Arc::new(AtomicU16::new(0));
    let saved = PendingSwitchRollbackCapturer {
        capturer: Box::new(RecordingCapturer {
            label: "DXGI",
            selected: Arc::clone(&dxgi_selections),
        }),
        backend_label: Some("DXGI"),
        needs_reselect_previous: true,
    };
    let mut state = make_loop_state(
        Box::new(RecordingCapturer {
            label: "GDI",
            selected: Arc::clone(&gdi_selections),
        }),
        Arc::clone(&label_slot),
        Arc::clone(&shared_active),
        0,
        saved,
    );
    let (pending, reply_rx) = make_pending(1, 0, Some(r"\\.\DISPLAY2"));
    state.rollback_display_switch(pending, true);

    assert_eq!(state.capturer.backend_label(), Some("DXGI"));
    assert_eq!(
        *label_slot.lock().unwrap_or_else(|p| p.into_inner()),
        Some("DXGI")
    );
    assert_eq!(
        *dxgi_selections.lock().unwrap_or_else(|p| p.into_inner()),
        vec![0],
        "needs_reselect_previous=true 时回滚必须显式在原采集器上重选 previous_display_id=0"
    );
    assert!(
        gdi_selections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
    );
    assert_eq!(state.active_display_id, 0);
    assert_eq!(shared_active.load(std::sync::atomic::Ordering::Acquire), 0);
    let reply = reply_rx.try_recv().expect("timeout error reply");
    assert_eq!(reply.0, 7);
    assert!(matches!(reply.1, Err(AppError::Timeout(_))));
}

/// B3.2 对比回归：当 `needs_reselect_previous=false` 时回滚仅恢复原采集器，不产生多余 `select_display`。
#[test]
fn rollback_skips_reselect_when_saved_capturer_remained_on_previous() {
    let dxgi_selections = Arc::new(Mutex::new(Vec::new()));
    let label_slot = Arc::new(Mutex::new(Some("GDI")));
    let shared_active = Arc::new(AtomicU16::new(0));
    let saved = PendingSwitchRollbackCapturer {
        capturer: Box::new(RecordingCapturer {
            label: "DXGI",
            selected: Arc::clone(&dxgi_selections),
        }),
        backend_label: Some("DXGI"),
        needs_reselect_previous: false,
    };
    let mut state = make_loop_state(
        Box::new(RecordingCapturer {
            label: "GDI",
            selected: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::clone(&label_slot),
        Arc::clone(&shared_active),
        0,
        saved,
    );
    let (pending, _reply_rx) = make_pending(1, 0, Some(r"\\.\DISPLAY2"));
    state.rollback_display_switch(pending, true);

    assert_eq!(state.capturer.backend_label(), Some("DXGI"));
    assert!(
        dxgi_selections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty(),
        "needs_reselect_previous=false 时不应重复调用 select_display"
    );
}
