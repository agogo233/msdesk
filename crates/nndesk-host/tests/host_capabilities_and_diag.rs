//! 无头被控端（`nndesk-host`）扩展能力声明、采集后端标签与零阻塞网络环境快照回归测试。
//!
//! @author kongweiguang

use nndesk_application::AuthMethod;
use nndesk_host::{
    fs_browser::list_directory_with_guard_blocking,
    host_file_security::build_headless_file_access_guard,
    host_net_diag::{
        HOST_EXT_FEATURE_BITS, build_host_peer_capabilities_ext,
        default_platform_capture_backend_label, interactive_app_desktop,
        peer_supports_live_preview, read_local_net_env_fast,
    },
};
use nndesk_infrastructure::FileAccessOperation;
use nndesk_protocol::{
    CodecCapabilities, FEAT_APPS_CATALOG_V2, FEAT_DIAG_PROBE, FEAT_HOST_HDR10_ENCODE,
    FEAT_HOST_HEVC_ENCODE, FEAT_HOST_VIDEO_CAPS, FEAT_HOST_YUV444_ENCODE, FEAT_MOBILE_VIEWPORT_FIT,
    FEAT_REMOTE_FILE_OFFER, FEAT_STANDALONE_APP, FEAT_STANDALONE_APP_CATALOG,
    FEAT_STANDALONE_INPUT_EPOCH, FEAT_STANDALONE_LIVE_PREVIEW, FEAT_WEBRTC_SIGNAL,
    FileBrowserFrame, HostVideoCapabilities, PeerCapabilitiesExtInfo,
};

/// 仅 Windows 交互桌面可宣告独立应用与目录能力，其余位必须完整；动态视频能力位必须真实反映宿主能力矩阵。
#[test]
fn headless_host_capabilities_ext_and_fast_net_env_are_consistent() {
    use nndesk_domain::VideoCodecKind;

    let backend = default_platform_capture_backend_label();
    assert!(!backend.is_empty());

    let dynamic_mask = FEAT_HOST_VIDEO_CAPS
        | FEAT_HOST_HEVC_ENCODE
        | FEAT_HOST_YUV444_ENCODE
        | FEAT_HOST_HDR10_ENCODE;
    let full_caps = CodecCapabilities {
        supported_codecs: vec![VideoCodecKind::H264, VideoCodecKind::Hevc],
        supports_yuv444: true,
        supports_hdr10: true,
        ..CodecCapabilities::default()
    };
    let h264_only_caps = CodecCapabilities {
        supported_codecs: vec![VideoCodecKind::H264],
        supports_yuv444: false,
        supports_hdr10: false,
        ..CodecCapabilities::default()
    };

    let hw_msg = build_host_peer_capabilities_ext(true, backend, &full_caps);
    let hw_info = PeerCapabilitiesExtInfo::from_message(&hw_msg).expect("PeerCapabilitiesExt");
    let interactive = cfg!(windows) && interactive_app_desktop();
    assert_eq!(hw_info.supports(FEAT_STANDALONE_APP), interactive);
    assert_eq!(hw_info.supports(FEAT_STANDALONE_APP_CATALOG), interactive);
    assert_eq!(hw_info.supports(FEAT_STANDALONE_LIVE_PREVIEW), interactive);
    assert_eq!(hw_info.supports(FEAT_STANDALONE_INPUT_EPOCH), interactive);
    assert_eq!(
        (hw_info.feature_bits & !dynamic_mask)
            | FEAT_STANDALONE_APP
            | FEAT_STANDALONE_APP_CATALOG
            | FEAT_STANDALONE_LIVE_PREVIEW
            | FEAT_STANDALONE_INPUT_EPOCH,
        HOST_EXT_FEATURE_BITS
    );
    assert_eq!(
        hw_info.host_video_capabilities(),
        Some(HostVideoCapabilities {
            supports_hevc: true,
            supports_yuv444: true,
            supports_hdr10: true,
        })
    );
    assert!(hw_info.supports(nndesk_protocol::FEAT_APP_ICONS));
    assert!(hw_info.hw_encode);
    assert_eq!(hw_info.capture_backend, backend);
    for bit in [
        FEAT_DIAG_PROBE,
        FEAT_REMOTE_FILE_OFFER,
        FEAT_MOBILE_VIEWPORT_FIT,
        FEAT_APPS_CATALOG_V2,
        FEAT_WEBRTC_SIGNAL,
    ] {
        assert!(hw_info.supports(bit));
    }

    // 当前处于软编回退（hw_encode=false）时，静态协议位不变，动态视频位仍如实反映宿主能力矩阵。
    let sw_fallback_full = build_host_peer_capabilities_ext(false, backend, &full_caps);
    let sw_full_info =
        PeerCapabilitiesExtInfo::from_message(&sw_fallback_full).expect("PeerCapabilitiesExt");
    assert_eq!(sw_full_info.feature_bits, hw_info.feature_bits);
    assert!(!sw_full_info.hw_encode);
    assert_eq!(
        sw_full_info.host_video_capabilities(),
        Some(HostVideoCapabilities {
            supports_hevc: true,
            supports_yuv444: true,
            supports_hdr10: true,
        })
    );

    let h264_msg = build_host_peer_capabilities_ext(false, backend, &h264_only_caps);
    let h264_info = PeerCapabilitiesExtInfo::from_message(&h264_msg).expect("PeerCapabilitiesExt");
    assert_eq!(
        h264_info.feature_bits & !dynamic_mask,
        hw_info.feature_bits & !dynamic_mask
    );
    assert_eq!(
        h264_info.host_video_capabilities(),
        Some(HostVideoCapabilities {
            supports_hevc: false,
            supports_yuv444: false,
            supports_hdr10: false,
        })
    );

    let env = read_local_net_env_fast();
    assert!(env.missing_permissions.is_empty());
}

/// 只有握手期确实宣告实时预览位的主控端才免于旧版降级重建，旧端或缺失能力按旧版处理。
#[test]
fn handshake_capabilities_select_legacy_recovery_without_misclassifying_new_viewers() {
    let live = PeerCapabilitiesExtInfo {
        feature_bits: FEAT_STANDALONE_APP | FEAT_STANDALONE_LIVE_PREVIEW,
        hw_encode: true,
        capture_backend: "DXGI".into(),
    };
    let legacy = PeerCapabilitiesExtInfo {
        feature_bits: FEAT_STANDALONE_APP,
        hw_encode: true,
        capture_backend: "DXGI".into(),
    };
    assert!(peer_supports_live_preview(Some(&live)));
    assert!(!peer_supports_live_preview(Some(&legacy)));
    assert!(!peer_supports_live_preview(None));
}

#[test]
fn headless_file_access_guard_protects_config_secrets_and_filters_fs_browser_listing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_root = temp.path().join("host-root");
    let downloads = config_root.join("downloads");
    std::fs::create_dir_all(&downloads).expect("create downloads");
    let vault_path = config_root.join("vault.toml");
    let key_path = config_root.join("local_vault.key");
    let settings_path = config_root.join("settings.toml");
    let safe_file = downloads.join("readme.txt");
    std::fs::write(&vault_path, b"vault").expect("vault");
    std::fs::write(&key_path, b"key").expect("key");
    std::fs::write(&settings_path, b"settings").expect("settings");
    std::fs::write(&safe_file, b"ok").expect("safe");

    let guard = build_headless_file_access_guard(
        Some(&config_root),
        &downloads,
        false,
        AuthMethod::TrustedPeerKey,
        true,
    );
    assert!(
        guard
            .authorize(&vault_path, FileAccessOperation::ReadDownload)
            .is_err()
    );
    assert!(
        guard
            .authorize(&key_path, FileAccessOperation::ReadDownload)
            .is_err()
    );
    assert!(
        guard
            .authorize(&settings_path, FileAccessOperation::WriteUpload)
            .is_err()
    );
    assert!(
        guard
            .authorize(&safe_file, FileAccessOperation::ReadDownload)
            .is_ok()
    );

    let listing =
        list_directory_with_guard_blocking(&config_root.to_string_lossy(), Some(guard.as_ref()));
    match listing {
        FileBrowserFrame::DirListing { entries, error, .. } => {
            assert!(error.is_none());
            let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
            assert!(names.contains(&"downloads"));
            assert!(!names.contains(&"vault.toml"));
            assert!(!names.contains(&"local_vault.key"));
            assert!(!names.contains(&"settings.toml"));
        }
        other => panic!("expected DirListing, got {other:?}"),
    }
}
/// 模拟锁屏仍可宣告协议，但实时权限检查必须拒绝握手。
#[test]
fn supported_protocol_does_not_authorize_locked_desktop() {
    use nndesk_host::host_net_diag::standalone_app_authorized_with;
    assert!(!standalone_app_authorized_with(true, || false));
    assert!(standalone_app_authorized_with(true, || true));
    assert!(!standalone_app_authorized_with(false, || panic!(
        "无协议能力时不能检查桌面"
    )));
}

/// 回归测试（B4）：单会话能力发布任务必须严格串行且合并中间更新；
/// 当旧更新 A（HEVC 开启）在途阻塞期间新更新 B（仅 H.264）到达时，不得并发发送，
/// 且释放 A 后线上最终抵达的能力必须始终收敛为 B，发送失败时也不得提前提交 `advertised_bits`。
#[tokio::test]
async fn video_capabilities_publisher_serializes_coalesces_and_retries_on_failure() {
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use nndesk_domain::VideoCodecKind;
    use nndesk_host::session_pumps::run_video_capabilities_publisher;
    use nndesk_protocol::encode_host_video_capability_bits;
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    let hevc_caps = CodecCapabilities {
        supported_codecs: vec![VideoCodecKind::H264, VideoCodecKind::Hevc],
        supports_yuv444: true,
        supports_hdr10: true,
        ..CodecCapabilities::default()
    };
    let h264_caps = CodecCapabilities {
        supported_codecs: vec![VideoCodecKind::H264],
        supports_yuv444: false,
        supports_hdr10: false,
        ..CodecCapabilities::default()
    };

    let live_caps = Arc::new(Mutex::new(h264_caps.clone()));
    let advertised = Arc::new(AtomicU64::new(encode_host_video_capability_bits(
        &h264_caps,
    )));
    let notify = Arc::new(Notify::new());
    let cancel = CancellationToken::new();

    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(Mutex::new(Vec::<HostVideoCapabilities>::new()));
    let first_started = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let send_count = Arc::new(AtomicUsize::new(0));
    let fail_next = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let live_reader = Arc::clone(&live_caps);
    let in_flight_s = Arc::clone(&in_flight);
    let max_in_flight_s = Arc::clone(&max_in_flight);
    let delivered_s = Arc::clone(&delivered);
    let first_started_s = Arc::clone(&first_started);
    let release_first_s = Arc::clone(&release_first);
    let send_count_s = Arc::clone(&send_count);
    let fail_next_s = Arc::clone(&fail_next);

    let publisher = tokio::spawn(run_video_capabilities_publisher(
        Arc::clone(&notify),
        Arc::clone(&advertised),
        cancel.clone(),
        move || live_reader.lock().expect("live caps").clone(),
        move |caps| {
            let in_flight = Arc::clone(&in_flight_s);
            let max_in_flight = Arc::clone(&max_in_flight_s);
            let delivered = Arc::clone(&delivered_s);
            let first_started = Arc::clone(&first_started_s);
            let release_first = Arc::clone(&release_first_s);
            let send_count = Arc::clone(&send_count_s);
            let fail_next = Arc::clone(&fail_next_s);
            async move {
                let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(current, Ordering::SeqCst);
                let idx = send_count.fetch_add(1, Ordering::SeqCst);
                if idx == 0 {
                    first_started.notify_one();
                    release_first.notified().await;
                }
                let ok = !fail_next.swap(false, Ordering::SeqCst);
                if ok {
                    let msg = build_host_peer_capabilities_ext(false, "DXGI", &caps);
                    let info =
                        PeerCapabilitiesExtInfo::from_message(&msg).expect("PeerCapabilitiesExt");
                    delivered
                        .lock()
                        .expect("delivered")
                        .push(info.host_video_capabilities().expect("video caps"));
                }
                in_flight.fetch_sub(1, Ordering::SeqCst);
                ok
            }
        },
    ));

    // 触发 A（HEVC 开启）并等待其进入在途阻塞。
    *live_caps.lock().expect("live caps") = hevc_caps.clone();
    notify.notify_one();
    tokio::time::timeout(Duration::from_secs(2), first_started.notified())
        .await
        .expect("A send started");

    // 在 A 尚未返回期间切换为 B（仅 H.264）并再次通知；发布任务不得并发发送 B。
    *live_caps.lock().expect("live caps") = h264_caps.clone();
    notify.notify_one();
    tokio::task::yield_now().await;
    assert_eq!(in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);

    // 释放 A 后，发布任务必须顺序补发 B 并使最终状态严格收敛为 B。
    release_first.notify_one();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if delivered.lock().expect("delivered").len() == 2 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "wait for B send");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(
        *delivered.lock().expect("delivered"),
        vec![
            HostVideoCapabilities {
                supports_hevc: true,
                supports_yuv444: true,
                supports_hdr10: true,
            },
            HostVideoCapabilities {
                supports_hevc: false,
                supports_yuv444: false,
                supports_hdr10: false,
            },
        ]
    );
    assert_eq!(
        advertised.load(Ordering::Acquire),
        encode_host_video_capability_bits(&h264_caps)
    );

    // 验证发送失败时不提交 advertised_bits，后续唤醒会重试成功。
    fail_next.store(true, Ordering::SeqCst);
    *live_caps.lock().expect("live caps") = hevc_caps.clone();
    notify.notify_one();
    let fail_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while send_count.load(Ordering::SeqCst) < 3 {
        assert!(
            tokio::time::Instant::now() < fail_deadline,
            "wait for failed attempt"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        advertised.load(Ordering::Acquire),
        encode_host_video_capability_bits(&h264_caps)
    );
    assert_eq!(delivered.lock().expect("delivered").len(), 2);

    notify.notify_one();
    let retry_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while delivered.lock().expect("delivered").len() < 3 {
        assert!(
            tokio::time::Instant::now() < retry_deadline,
            "wait for retry send"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        advertised.load(Ordering::Acquire),
        encode_host_video_capability_bits(&hevc_caps)
    );

    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), publisher)
        .await
        .expect("publisher stopped")
        .expect("publisher join ok");
}
