//! `AMediaFormat` 超低延迟参数规约、`SessionMediaEngine` 首帧 IDR 门控/前后台 Surface 自愈与纯 Rust Opus 双向音频测试。
//!
//! @author kongweiguang

use std::{
    f32::consts::PI,
    time::{Duration, Instant},
};

use nndesk_application::ports::transport::PeerConnectionStats;
use nndesk_domain::{TransportPathKind, VideoCodecKind};
use nndesk_media::{
    audio::{OPUS_FRAME_SAMPLES_PER_CHANNEL, OpusAudioDecoder, OpusAudioEncoder},
    codec::annex_b::ParameterSetCache,
};
use nndesk_mobile_core::{
    media::{
        SessionMediaEngine,
        android_codec::{
            AndroidDecoderFallbackLadder, AndroidVideoCodecCapabilities, DecoderFallbackTier,
            DecoderRecoveryStep, DecoderStallWatchdog, KEY_LOW_LATENCY, KEY_MAX_INPUT_SIZE,
            KEY_MTK_LOW_LATENCY, KEY_OPERATING_RATE, KEY_PRIORITY, KEY_QTI_LOW_LATENCY,
            KEY_RTC_LOW_LATENCY, LowLatencyMediaFormatSpec,
        },
        audio_engine::MobileAudioEngine,
    },
    session::pumps::{
        build_telemetry_snapshot, should_bypass_idr_throttle, try_acquire_frame_idr_dispatch,
        try_acquire_idr_dispatch,
    },
    types::MobileQualityPreset,
};
use nndesk_protocol::{DatagramPacket, FrameFlags, IdrReason, VideoFrameHeader, WireVideoCodec};

#[test]
fn low_latency_media_format_spec_is_standards_clean_and_minimal_tier_drops_all_extras() {
    let mut cache = ParameterSetCache::new();
    // 构造标准 H.264 SPS (nal_type=7) + PPS (nal_type=8)
    let fake_h264_params = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0xE9, // SPS
        0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80, // PPS
    ];
    cache.inspect_and_update(VideoCodecKind::H264, &fake_h264_params);

    let spec = LowLatencyMediaFormatSpec::build(VideoCodecKind::H264, 1920, 1080, &cache);
    assert_eq!(spec.mime, "video/avc");
    assert_eq!(spec.tier, DecoderFallbackTier::StandardLowLatency);
    assert!(spec.int32_entries.contains(&(KEY_LOW_LATENCY, 1)));
    assert!(
        spec.int32_entries
            .contains(&(KEY_MAX_INPUT_SIZE, 4 * 1024 * 1024))
    );
    // Tier 0 不再盲目注入跨厂商扩展键或 i32::MAX 工作频率。
    assert!(!spec.int32_entries.iter().any(|(k, _)| matches!(
        *k,
        KEY_PRIORITY
            | KEY_OPERATING_RATE
            | KEY_QTI_LOW_LATENCY
            | KEY_RTC_LOW_LATENCY
            | KEY_MTK_LOW_LATENCY
    )));
    assert!(
        spec.csd_0
            .as_deref()
            .unwrap()
            .starts_with(&[0, 0, 0, 1, 0x67])
    );
    assert!(
        spec.csd_1
            .as_deref()
            .unwrap()
            .starts_with(&[0, 0, 0, 1, 0x68])
    );

    let minimal = LowLatencyMediaFormatSpec::build_for_tier(
        VideoCodecKind::H264,
        1920,
        1080,
        &cache,
        DecoderFallbackTier::MinimalSafeConfig,
        Some("c2.qti.avc.decoder".to_owned()),
    );
    assert_eq!(
        minimal.int32_entries,
        vec![("width", 1920), ("height", 1080)]
    );
    assert_eq!(minimal.decoder_name.as_deref(), Some("c2.qti.avc.decoder"));
    assert!(minimal.csd_0.is_some() && minimal.csd_1.is_some());
}

fn sample_codec_capabilities() -> AndroidVideoCodecCapabilities {
    AndroidVideoCodecCapabilities {
        h264_supported: true,
        hevc_supported: true,
        max_width: 3840,
        max_height: 2160,
        max_fps: 60,
        h264_hardware_decoders: vec!["c2.qti.avc.decoder".to_owned()],
        h264_software_decoders: vec![
            "c2.android.avc.decoder".to_owned(),
            "OMX.google.h264.decoder".to_owned(),
        ],
        hevc_hardware_decoders: vec!["c2.qti.hevc.decoder".to_owned()],
        hevc_software_decoders: vec![
            "c2.android.hevc.decoder".to_owned(),
            "OMX.google.hevc.decoder".to_owned(),
        ],
    }
}

#[test]
fn android_decoder_fallback_ladder_progresses_four_tiers_and_locks_h264() {
    let caps = sample_codec_capabilities();
    let mut ladder = AndroidDecoderFallbackLadder::new();
    ladder.set_stream_codec(VideoCodecKind::Hevc);
    assert_eq!(ladder.tier(), DecoderFallbackTier::StandardLowLatency);
    assert_eq!(
        ladder.decoder_name(&caps).as_deref(),
        Some("c2.qti.hevc.decoder")
    );

    // Tier 0 -> Tier 1：同一编码器切到严格最小安全配置。
    match ladder.next_recovery_step(&caps) {
        DecoderRecoveryStep::Reconfigure {
            tier,
            codec,
            decoder_name,
            request_idr,
            request_profile_update,
        } => {
            assert_eq!(tier, DecoderFallbackTier::MinimalSafeConfig);
            assert_eq!(codec, VideoCodecKind::Hevc);
            assert_eq!(decoder_name.as_deref(), Some("c2.qti.hevc.decoder"));
            assert!(request_idr && !request_profile_update);
        }
        other => panic!("expected minimal reconfigure, got {other:?}"),
    }
    // Tier 1 -> Tier 2：按名称显式打开软件解码器。
    match ladder.next_recovery_step(&caps) {
        DecoderRecoveryStep::Reconfigure {
            tier, decoder_name, ..
        } => {
            assert_eq!(tier, DecoderFallbackTier::ExplicitSoftwareCodec);
            assert_eq!(decoder_name.as_deref(), Some("c2.android.hevc.decoder"));
        }
        other => panic!("expected explicit software, got {other:?}"),
    }
    // Tier 2：依次尝试下一个软件候选。
    match ladder.next_recovery_step(&caps) {
        DecoderRecoveryStep::Reconfigure {
            tier, decoder_name, ..
        } => {
            assert_eq!(tier, DecoderFallbackTier::ExplicitSoftwareCodec);
            assert_eq!(decoder_name.as_deref(), Some("OMX.google.hevc.decoder"));
        }
        other => panic!("expected second software candidate, got {other:?}"),
    }
    // Tier 2 耗尽 -> Tier 3：先进入待协商态，成功提交前仍保留活动 HEVC。
    match ladder.next_recovery_step(&caps) {
        DecoderRecoveryStep::DowngradeToH264 {
            request_profile_update,
            request_idr,
        } => {
            assert!(request_profile_update && request_idr);
        }
        other => panic!("expected downgrade to h264, got {other:?}"),
    }
    assert!(!ladder.is_hevc_locked_out());
    assert_eq!(ladder.active_codec(), VideoCodecKind::Hevc);
    assert_eq!(ladder.tier(), DecoderFallbackTier::CodecDowngradeToH264);
    assert_eq!(ladder.telemetry_stage(), 3);

    // Profile 更新成功才提交锁定；随后质量档位/流切换不得解除 H.264。
    ladder.lock_out_hevc();
    assert!(ladder.is_hevc_locked_out());
    assert_eq!(ladder.active_codec(), VideoCodecKind::H264);
    ladder.set_stream_codec(VideoCodecKind::Hevc);
    assert!(ladder.is_hevc_locked_out());
    assert_eq!(ladder.active_codec(), VideoCodecKind::H264);
    assert_eq!(ladder.tier(), DecoderFallbackTier::StandardLowLatency);

    // H.264 Tier 0 -> Tier 1 -> Tier 2 -> Exhausted。
    assert!(matches!(
        ladder.next_recovery_step(&caps),
        DecoderRecoveryStep::Reconfigure {
            tier: DecoderFallbackTier::MinimalSafeConfig,
            ..
        }
    ));
    assert!(
        matches!(ladder.next_recovery_step(&caps), DecoderRecoveryStep::Reconfigure { tier: DecoderFallbackTier::ExplicitSoftwareCodec, decoder_name: Some(ref n), .. } if n == "c2.android.avc.decoder")
    );
    assert!(
        matches!(ladder.next_recovery_step(&caps), DecoderRecoveryStep::Reconfigure { tier: DecoderFallbackTier::ExplicitSoftwareCodec, decoder_name: Some(ref n), .. } if n == "OMX.google.h264.decoder")
    );
    assert_eq!(
        ladder.next_recovery_step(&caps),
        DecoderRecoveryStep::Exhausted
    );
    assert!(ladder.is_exhausted());
    assert_eq!(ladder.telemetry_stage(), 4);
}

#[test]
fn failed_h264_downgrade_rolls_back_to_hevc_and_pauses_automatic_thrash() {
    let caps = sample_codec_capabilities();
    let mut ladder = AndroidDecoderFallbackLadder::new();
    ladder.set_stream_codec(VideoCodecKind::Hevc);
    for _ in 0..4 {
        let _ = ladder.next_recovery_step(&caps);
    }
    assert_eq!(ladder.tier(), DecoderFallbackTier::CodecDowngradeToH264);
    ladder.rollback_h264_downgrade();
    assert!(!ladder.is_hevc_locked_out());
    assert_eq!(ladder.active_codec(), VideoCodecKind::Hevc);
    assert!(ladder.is_recovery_paused());
    assert_eq!(
        ladder.next_recovery_step(&caps),
        DecoderRecoveryStep::Exhausted
    );
    assert_eq!(ladder.active_codec(), VideoCodecKind::Hevc);

    // 失败后的迟到 H.264 协商也不能绕过暂停态提前替换活动 HEVC。
    ladder.set_stream_codec(VideoCodecKind::H264);
    assert_eq!(ladder.active_codec(), VideoCodecKind::Hevc);
    assert!(ladder.is_recovery_paused());

    // 显式兼容重试是解除暂停的唯一自动恢复入口（Surface 重挂另有独立入口）。
    let _ = ladder.force_compatibility_step(&caps);
    assert!(ladder.is_hevc_locked_out());
    assert!(!ladder.is_recovery_paused());
    assert_eq!(ladder.active_codec(), VideoCodecKind::H264);
}

#[test]
fn android_decoder_force_compatibility_jumps_to_explicit_h264_software() {
    let caps = sample_codec_capabilities();
    let mut ladder = AndroidDecoderFallbackLadder::new();
    ladder.set_stream_codec(VideoCodecKind::Hevc);
    match ladder.force_compatibility_step(&caps) {
        DecoderRecoveryStep::Reconfigure {
            tier,
            codec,
            decoder_name,
            request_profile_update,
            ..
        } => {
            assert_eq!(tier, DecoderFallbackTier::ExplicitSoftwareCodec);
            assert_eq!(codec, VideoCodecKind::H264);
            assert_eq!(decoder_name.as_deref(), Some("c2.android.avc.decoder"));
            assert!(request_profile_update);
        }
        other => panic!("expected explicit h264 software step, got {other:?}"),
    }
    assert!(ladder.is_hevc_locked_out());
}

#[test]
fn zero_output_stall_watchdog_escalates_on_input_window_and_idr_deadline() {
    let t0 = Instant::now();
    let mut watchdog = DecoderStallWatchdog::new();
    watchdog.on_surface_attached();
    watchdog.record_valid_input_queued(t0, true);
    assert!(!watchdog.rendered_any_frame());
    assert!(!watchdog.should_escalate(t0 + Duration::from_millis(1_499)));
    assert!(watchdog.should_escalate(t0 + Duration::from_millis(2_500)));
    assert!(watchdog.should_warn(t0 + Duration::from_millis(6_000)));

    // 累计送入 >= 8 帧且经过 1500ms 也必须触发升级，即使尚未达到 2500ms 兜底。
    let mut second = DecoderStallWatchdog::new();
    second.on_surface_attached();
    for i in 0..8 {
        second.record_valid_input_queued(t0 + Duration::from_millis(i * 10), i == 0);
    }
    assert_eq!(second.queued_inputs_since_render(), 8);
    assert!(second.should_escalate(t0 + Duration::from_millis(1_500)));

    // 即使始终没有 genuine IDR，8 个有效输入累计 1500ms 也不能永久等待。
    let mut no_idr = DecoderStallWatchdog::new();
    no_idr.on_surface_attached();
    for i in 0..8 {
        no_idr.record_valid_input_queued(t0 + Duration::from_millis(i * 10), false);
    }
    assert!(!no_idr.should_escalate(t0 + Duration::from_millis(1_499)));
    assert!(no_idr.should_escalate(t0 + Duration::from_millis(1_500)));

    // 任一帧真实渲染后立即解除卡死判定，并记录最近渲染时间。
    second.record_rendered_frame(t0 + Duration::from_millis(1_600));
    assert!(second.rendered_any_frame());
    assert_eq!(second.rendered_frames_since_attach(), 1);
    assert_eq!(second.queued_inputs_since_render(), 0);
    assert!(!second.should_escalate(t0 + Duration::from_millis(10_000)));
    assert_eq!(
        second.last_rendered_at(),
        Some(t0 + Duration::from_millis(1_600))
    );

    // 自动降级重建不能把 6s 持续黑屏告警重新清零。
    let mut persistent = DecoderStallWatchdog::new();
    persistent.on_surface_attached();
    persistent.record_valid_input_queued(t0, true);
    persistent.reset_for_new_decoder();
    persistent.record_valid_input_queued(t0 + Duration::from_millis(2_500), true);
    assert!(persistent.should_warn(t0 + Duration::from_millis(6_000)));
    persistent.record_rendered_frame(t0 + Duration::from_millis(6_001));
    assert!(!persistent.should_warn(t0 + Duration::from_millis(10_000)));

    // 首帧成功后的新一轮零输出也必须能升级，不能因 rendered_any_frame 永久屏蔽。
    let mut after_render = DecoderStallWatchdog::new();
    after_render.on_surface_attached();
    after_render.record_valid_input_queued(t0, true);
    after_render.record_rendered_frame(t0 + Duration::from_millis(100));
    after_render.record_valid_input_queued(t0 + Duration::from_millis(200), true);
    assert!(after_render.should_escalate(t0 + Duration::from_millis(2_700)));
}

#[test]
fn attach_deadline_and_bootstrap_failures_drive_watchdog_without_valid_idr() {
    let t0 = Instant::now();
    let mut watchdog = DecoderStallWatchdog::new();
    watchdog.on_surface_attached_at(t0);
    assert!(!watchdog.should_warn(t0 + Duration::from_millis(5_999)));
    assert!(watchdog.should_warn(t0 + Duration::from_millis(6_000)));

    let mut failures = DecoderStallWatchdog::new();
    failures.on_surface_attached_at(t0);
    for i in 0..8 {
        failures.record_input_failure(t0 + Duration::from_millis(i * 10), false);
    }
    assert_eq!(failures.queued_inputs_since_render(), 8);
    assert!(failures.should_escalate(t0 + Duration::from_millis(1_500)));
}

#[test]
fn exhausted_decoder_is_terminal_until_surface_reattach() {
    let caps = sample_codec_capabilities();
    let mut ladder = AndroidDecoderFallbackLadder::new();
    ladder.set_stream_codec(VideoCodecKind::H264);
    for _ in 0..4 {
        let _ = ladder.next_recovery_step(&caps);
    }
    assert!(ladder.is_exhausted());
    let tier = ladder.tier();
    ladder.set_stream_codec(VideoCodecKind::H264);
    assert!(ladder.is_exhausted());
    assert_eq!(ladder.tier(), tier);
    assert_eq!(
        ladder.next_recovery_step(&caps),
        DecoderRecoveryStep::Exhausted
    );

    ladder.on_surface_reattach();
    assert!(!ladder.is_exhausted());
    assert_eq!(ladder.tier(), DecoderFallbackTier::StandardLowLatency);
}

#[test]
fn explicit_h264_lockout_restarts_even_after_previous_ladder_was_exhausted() {
    let caps = sample_codec_capabilities();
    let mut ladder = AndroidDecoderFallbackLadder::new();
    ladder.set_stream_codec(VideoCodecKind::H264);
    for _ in 0..8 {
        let _ = ladder.next_recovery_step(&caps);
    }
    assert!(ladder.is_exhausted());
    ladder.lock_out_hevc();
    assert!(!ladder.is_exhausted());
    assert_eq!(ladder.tier(), DecoderFallbackTier::StandardLowLatency);
    assert_eq!(ladder.active_codec(), VideoCodecKind::H264);
    assert!(ladder.is_hevc_locked_out());
}

#[test]
fn strict_bootstrap_requires_complete_parameter_sets_and_real_idr_nal() {
    let engine = SessionMediaEngine::new();
    engine.update_stream_params(VideoCodecKind::H264, 1920, 1080);
    engine.simulate_attach_surface_for_host();
    let _ = engine.take_pending_idr();

    // 1. 仅声明 KEY_FRAME flag 但负载实际为 P 帧（nal_type=1）时不得启动/放行。
    let p_nal = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x22, 0x11];
    let fake_key = VideoFrameHeader::new(
        1,
        1_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        p_nal.len() as u32,
    );
    let out = engine.push_video_frame(&fake_key, &p_nal);
    assert!(!out.decoded_or_accepted);
    assert!(out.need_idr.is_some());

    // 2. 真实 IDR NAL 但缺少 SPS/PPS 时仍不得放行。
    let bare_idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84];
    let bare_header = VideoFrameHeader::new(
        2,
        16_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        bare_idr.len() as u32,
    );
    let out = engine.push_video_frame(&bare_header, &bare_idr);
    assert!(!out.decoded_or_accepted);
    assert!(out.need_idr.is_some());

    // 3. 完整 SPS+PPS+真实 IDR 才可通过 strict bootstrap。
    let idr_nal = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C,
        0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84,
    ];
    let idr_header = VideoFrameHeader::new(
        3,
        32_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty(),
        idr_nal.len() as u32,
    );
    let out = engine.push_video_frame(&idr_header, &idr_nal);
    assert!(out.decoded_or_accepted);
}

#[test]
fn compatibility_retry_invalidates_old_csd_and_requires_a_fresh_complete_idr() {
    let engine = SessionMediaEngine::new();
    engine.update_stream_params(VideoCodecKind::H264, 1920, 1080);
    engine.simulate_attach_surface_for_host();
    let complete_idr = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C,
        0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84,
    ];
    let first = VideoFrameHeader::new(
        1,
        1_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        complete_idr.len() as u32,
    );
    assert!(
        engine
            .push_video_frame(&first, &complete_idr)
            .decoded_or_accepted
    );

    engine.force_software_h264_recovery();
    let bare_idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84];
    let second = VideoFrameHeader::new(
        2,
        2_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        bare_idr.len() as u32,
    );
    let rejected = engine.push_video_frame(&second, &bare_idr);
    assert!(
        !rejected.decoded_or_accepted,
        "old CSD must not authenticate a post-recovery bare IDR"
    );
    assert_eq!(rejected.need_idr, Some(IdrReason::DecoderReset));
}

#[test]
fn surface_generation_guard_ignores_stale_detach_after_reattach() {
    let engine = SessionMediaEngine::new();
    engine.simulate_attach_surface_for_host();
    let first_generation = engine.sink_generation();
    assert!(first_generation > 0);
    engine.simulate_attach_surface_for_host();
    let second_generation = engine.sink_generation();
    assert!(second_generation > first_generation);

    // 旧 SurfaceView 迟到的 surfaceDestroyed 绝不能拆掉新挂载的 Surface。
    assert!(!engine.detach_surface_for_generation(Some(first_generation)));
    assert!(engine.is_surface_attached());
    // 当前代次才允许解绑。
    assert!(engine.detach_surface_for_generation(Some(second_generation)));
    assert!(!engine.is_surface_attached());
}

#[test]
fn hevc_lockout_survives_quality_preset_and_stream_param_changes() {
    let engine = SessionMediaEngine::new();
    engine.lock_out_hevc();
    assert!(engine.is_hevc_locked_out());
    // 宿主仍协商 HEVC 时也必须钳制为 H.264，且 Surface 重绑不解除锁定。
    engine.update_stream_params(VideoCodecKind::Hevc, 1920, 1080);
    assert_eq!(engine.video_telemetry_meta().2, Some(VideoCodecKind::H264));
    engine.simulate_attach_surface_for_host();
    engine.detach_surface();
    engine.simulate_attach_surface_for_host();
    assert!(engine.is_hevc_locked_out());
    let profile = MobileQualityPreset::Auto.into_stream_profile_with_preferred_codec(
        60,
        true,
        true,
        VideoCodecKind::H264,
    );
    assert_eq!(profile.preferred_codec, VideoCodecKind::H264);
    assert_eq!(profile.chroma, nndesk_domain::ChromaSubsampling::Yuv420);
    assert_eq!(profile.color_depth, nndesk_domain::ColorDepth::Bit8);

    engine.force_software_h264_recovery();
    let (stage, _, _) = engine.video_recovery_status(Instant::now());
    assert_eq!(
        stage, 2,
        "force compatibility must expose explicit software stage"
    );
}

fn advance_playout_until_plc(audio: &MobileAudioEngine) {
    for _ in 0..16 {
        audio.advance_playout_cursor_for_test(OPUS_FRAME_SAMPLES_PER_CHANNEL);
        audio.synchronize_playout_worker();
        if audio.playback_stats_for_test().2 > 0 {
            return;
        }
    }
    panic!("PLC did not fire after bounded playout-deadline advances");
}

#[test]
fn single_missing_opus_packet_triggers_timely_plc_without_waiting_for_17_packets() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();
    let encode_seq = |stereo_enc: &mut OpusAudioEncoder, opus_pkt: &mut Vec<u8>, seq: u32| {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, opus_pkt)
            .expect("encode");
    };

    // 先建立稳定播放态并排空播放环。
    for seq in 1..=4u32 {
        encode_seq(&mut stereo_enc, &mut opus_pkt, seq);
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }
    let mut drain = vec![0i16; 4_800];
    let _ = audio.pull_playback_pcm16(&mut drain);

    // 缺失 seq=5，只推入一个后续包 seq=6；到达本身不触发 PLC，播放 deadline 到期后有界补帧。
    encode_seq(&mut stereo_enc, &mut opus_pkt, 6);
    audio.push_opus_packet(6, 2, 10, &opus_pkt);
    advance_playout_until_plc(&audio);
    let mut out = vec![0i16; 960];
    let _ = audio.pull_playback_pcm16(&mut out);
    let peak = out.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(
        peak > 200,
        "single missing packet must trigger timely PLC/playout, peak={peak}"
    );
}

#[test]
fn reordered_6_then_5_waits_for_playout_deadline_and_never_discards_packet_5() {
    let audio = MobileAudioEngine::new();
    let mut encoder = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut payload = Vec::new();
    let base_us = 1_000_000u64;
    let encode = |encoder: &mut OpusAudioEncoder, payload: &mut Vec<u8>, seq: u32| {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase =
                2.0 * std::f32::consts::PI * (220.0 + seq as f32 * 110.0) * i as f32 / 48_000.0;
            let sample = phase.sin() * 0.4;
            pcm.push(sample);
            pcm.push(sample);
        }
        encoder.encode_10ms_frame(&pcm, payload).expect("encode");
    };

    for seq in 1..=4u32 {
        encode(&mut encoder, &mut payload, seq);
        audio.push_opus_packet_at(seq, 2, 10, &payload, base_us + u64::from(seq - 1) * 10_000);
    }
    audio.synchronize_playout_worker();
    let mut drain_l = vec![0.0; 4 * OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let mut drain_r = vec![0.0; 4 * OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let _ = audio.pull_playback_f32_planar(&mut drain_l, &mut drain_r);

    // seq=6 先到，但 seq=5 的播放截止时间尚未到：不得因生产者序号跳变提前 PLC 或丢包。
    audio.set_playout_cursor_for_test(base_us + 40_000);
    encode(&mut encoder, &mut payload, 6);
    audio.push_opus_packet_at(6, 2, 10, &payload, base_us + 40_000);
    audio.synchronize_playout_worker();
    assert_eq!(
        audio.playback_stats_for_test().2,
        0,
        "PLC must be deadline-driven"
    );
    let mut early_l = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let mut early_r = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    assert_eq!(
        audio.pull_playback_f32_planar(&mut early_l, &mut early_r),
        0
    );

    // 在截止时间前补到 seq=5；6->5 乱序必须被接收，而不是被标记为 late drop。
    audio.set_playout_cursor_for_test(base_us + 40_000);
    encode(&mut encoder, &mut payload, 5);
    audio.push_opus_packet_at(5, 2, 10, &payload, base_us + 41_000);
    audio.synchronize_playout_worker();
    let (received, late_dropped, plc_frames) = audio.playback_stats_for_test();
    assert_eq!(received, 6);
    assert_eq!(late_dropped, 0, "packet 5 was incorrectly discarded");
    assert_eq!(plc_frames, 0, "packet 5 arrived before its deadline");
    let mut recovered_l = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let mut recovered_r = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    assert!(audio.pull_playback_f32_planar(&mut recovered_l, &mut recovered_r) > 0);
}

#[test]
fn normal_packet_after_plc_is_not_mistaken_for_zero_fill() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();
    let encode_seq = |encoder: &mut OpusAudioEncoder, payload: &mut Vec<u8>, seq: u32| {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        encoder.encode_10ms_frame(&pcm, payload).expect("encode");
    };

    for seq in 1..=4u32 {
        encode_seq(&mut stereo_enc, &mut opus_pkt, seq);
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }
    let mut drain = vec![0i16; 4 * OPUS_FRAME_SAMPLES_PER_CHANNEL * 2];
    assert_eq!(
        audio.pull_playback_pcm16(&mut drain),
        4 * OPUS_FRAME_SAMPLES_PER_CHANNEL
    );

    // seq=5 丢失，seq=6 到达；只在播放 deadline 到期后先产生一帧 PLC。
    encode_seq(&mut stereo_enc, &mut opus_pkt, 6);
    audio.push_opus_packet(6, 2, 10, &opus_pkt);
    advance_playout_until_plc(&audio);
    let mut plc_l = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let mut plc_r = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    assert_eq!(
        audio.pull_playback_f32_planar(&mut plc_l, &mut plc_r),
        OPUS_FRAME_SAMPLES_PER_CHANNEL,
        "the gap should first release exactly one PLC frame"
    );

    // 下一帧是正常 seq=6，不是 PLC。旧实现因 before/after PCM 水位都为 0
    // 会把它误判为 pop_samples 补零而整帧丢弃；返回长度必须保留真实解码帧。
    audio.synchronize_playout_worker();
    let mut normal_l = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let mut normal_r = vec![0.0; OPUS_FRAME_SAMPLES_PER_CHANNEL];
    let popped = audio.pull_playback_f32_planar(&mut normal_l, &mut normal_r);
    assert_eq!(
        popped, OPUS_FRAME_SAMPLES_PER_CHANNEL,
        "normal packet following PLC must not be dropped as zero-fill"
    );
    assert!(normal_l.iter().any(|sample| sample.abs() > 0.01));
}

#[test]
fn large_underrun_pull_does_not_push_zero_fill_into_playback_ring() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();
    for seq in 1..=4u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }
    let mut drain = vec![0i16; 4 * OPUS_FRAME_SAMPLES_PER_CHANNEL * 2];
    let _ = audio.pull_playback_pcm16(&mut drain);
    advance_playout_until_plc(&audio);

    // 一次请求远大于共享缓冲最多 3 帧 PLC。只有真实 PCM/PLC 可进入播放环，
    // 剩余部分必须由外层 5ms 淡出填充，不能被 pop_samples 的补零撑满。
    let target_frames = 4_800;
    let mut left = vec![0.0; target_frames];
    let mut right = vec![0.0; target_frames];
    let popped = audio.pull_playback_f32_planar(&mut left, &mut right);
    assert!(popped > 0, "expected bounded PLC before underrun");
    assert!(
        popped <= 3 * OPUS_FRAME_SAMPLES_PER_CHANNEL,
        "zero-filled pop_samples tail was pushed as valid audio: popped={popped}"
    );
    assert!(
        left[popped + PLAYBACK_FADE_TEST_FRAMES..]
            .iter()
            .all(|sample| sample.abs() < 1e-6),
        "outer underrun fade must finish after the valid PLC prefix"
    );
}

#[test]
fn planar_and_pcm16_underflow_fade_smoothly_instead_of_hard_zero_step() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();
    for seq in 1..=4u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }

    // 平面 f32 路径：连续请求 10ms 块直到环形缓冲真正欠载；
    // 欠载首块必须从上一块最后样本按 239/240 线性淡出并在 240 帧（5ms）后精确归零。
    let mut chunk_left = vec![0f32; 480];
    let mut chunk_right = vec![0f32; 480];
    let mut prev_last = 0.0_f32;
    let mut underrun = None;
    for _ in 0..32 {
        let popped = audio.pull_playback_f32_planar(&mut chunk_left, &mut chunk_right);
        if popped == 0 {
            underrun = Some(chunk_left.clone());
            break;
        }
        prev_last = chunk_left[popped - 1];
    }
    let fade = underrun.expect("planar pull must eventually hit an underrun");
    assert!(
        prev_last.abs() > 0.01,
        "expected audible last sample before underrun, got {prev_last}"
    );
    let ratio = fade[0].abs() / prev_last.abs();
    assert!(
        (ratio - 239.0 / 240.0).abs() < 1e-4,
        "expected 5ms linear fade ratio, got {ratio}"
    );
    assert!(
        fade[PLAYBACK_FADE_TEST_FRAMES..]
            .iter()
            .all(|v| v.abs() < 1e-6)
    );

    // PCM16 路径：连续拉取直到出现从上一有效样本平滑淡出并归零的欠载块。
    let pcm_audio = MobileAudioEngine::new();
    let mut stereo_enc16 = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt16 = Vec::new();
    for seq in 1..=4u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc16
            .encode_10ms_frame(&pcm, &mut opus_pkt16)
            .expect("encode");
        pcm_audio.push_opus_packet(seq, 2, 10, &opus_pkt16);
    }
    let mut pcm_out = vec![0i16; 480 * 2];
    let mut prev_pcm_last = 0i16;
    let mut pcm_underrun = None;
    for _ in 0..32 {
        let _ = pcm_audio.pull_playback_pcm16(&mut pcm_out);
        if pcm_out[479 * 2] == 0 && pcm_out[479 * 2 + 1] == 0 && pcm_out[0] != 0 {
            pcm_underrun = Some(pcm_out.clone());
            break;
        }
        prev_pcm_last = pcm_out[479 * 2];
    }
    let pcm_fade = pcm_underrun.expect("pcm16 pull must eventually hit an underrun fade block");
    assert!(
        prev_pcm_last.unsigned_abs() > 200,
        "expected audible pcm boundary, got {prev_pcm_last}"
    );
    let pcm_ratio = f32::from(pcm_fade[0].abs()) / f32::from(prev_pcm_last.unsigned_abs() as i16);
    assert!(
        (pcm_ratio - 239.0 / 240.0).abs() < 0.02,
        "expected pcm16 5ms fade ratio, got {pcm_ratio}"
    );
    assert!(
        pcm_fade[PLAYBACK_FADE_TEST_FRAMES * 2..]
            .iter()
            .all(|s| *s == 0)
    );
}

const PLAYBACK_FADE_TEST_FRAMES: usize = 240;

#[test]
fn media_engine_gates_p_frames_until_idr_and_recovers_after_surface_reattach() {
    let engine = SessionMediaEngine::new();
    engine.update_stream_params(VideoCodecKind::H264, 1920, 1080);
    engine.simulate_attach_surface_for_host();
    assert!(engine.is_surface_attached());

    // 1. 首帧到达非关键 P 帧时，必须拒绝花屏解码并立即返回请求 IDR
    let p_header = VideoFrameHeader::new(1, 1_000, 0, WireVideoCodec::H264, FrameFlags::empty(), 8);
    let p_nal = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x22, 0x11];
    let p_out = engine.push_video_frame(&p_header, &p_nal);
    assert!(!p_out.decoded_or_accepted);
    assert!(p_out.need_idr.is_some());

    // 2. IDR 关键帧到达后立即放行，后续 STILL_KEEPALIVE 保活帧正常接纳
    let idr_header = VideoFrameHeader::new(
        2,
        16_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        17,
    );
    let idr_nal = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C,
        0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84,
    ];
    let idr_out = engine.push_video_frame(&idr_header, &idr_nal);
    assert!(idr_out.decoded_or_accepted);

    let keepalive_header = VideoFrameHeader::new(
        3,
        766_000,
        0,
        WireVideoCodec::H264,
        FrameFlags::empty().with(FrameFlags::STILL_KEEPALIVE),
        p_nal.len() as u32,
    );
    let keepalive_out = engine.push_video_frame(&keepalive_header, &p_nal);
    assert!(keepalive_out.decoded_or_accepted);

    // 3. 退后台 detach_surface 后再重回前台 attach_surface，必须自动请求 DecoderReset IDR
    engine.detach_surface();
    assert!(!engine.is_surface_attached());
    let bg_out = engine.push_video_frame(&keepalive_header, &p_nal);
    assert!(!bg_out.decoded_or_accepted);

    engine.simulate_attach_surface_for_host();
    assert_eq!(engine.take_pending_idr(), Some(IdrReason::DecoderReset));
    let before_re_idr = engine.push_video_frame(&keepalive_header, &p_nal);
    assert!(!before_re_idr.decoded_or_accepted);
    assert_eq!(before_re_idr.need_idr, Some(IdrReason::InitialSync));

    let recovered = engine.push_video_frame(&idr_header, &idr_nal);
    assert!(recovered.decoded_or_accepted);
}

#[test]
fn pure_rust_opus_playback_jitter_ring_and_mic_uplink_roundtrip() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();

    // 推入 4 帧（40ms > 20ms 预缓冲门控）440Hz 双声道正弦波
    for seq in 1..=4u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.6;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }

    let mut out_i16 = vec![0i16; 960];
    let pulled = audio.pull_playback_pcm16(&mut out_i16);
    assert_eq!(pulled, 480);
    let peak = out_i16.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(
        peak > 2_000,
        "decoded Opus playback waveform must be audible, peak={peak}"
    );

    // 本地静音后拉取必须立即输出全 0 静音
    audio.set_local_muted(true);
    audio.pull_playback_pcm16(&mut out_i16);
    assert!(out_i16.iter().all(|&s| s == 0));

    // 麦克风上行单声道编码闭环验证
    audio.set_mic_enabled(true);
    let mic_in: Vec<i16> = (0..480)
        .map(|i| ((2.0 * PI * 300.0 * (i as f32) / 48_000.0).sin() * 12_000.0) as i16)
        .collect();
    assert!(audio.push_mic_pcm16(&mic_in));

    let pkt = audio.pop_outbound_mic_datagram().expect("mic datagram");
    match pkt {
        DatagramPacket::MicAudio {
            seq,
            channels,
            frame_ms,
            payload,
            ..
        } => {
            assert_eq!(seq, 1);
            assert_eq!(channels, 1);
            assert_eq!(frame_ms, 10);
            let mut dec = OpusAudioDecoder::new(1).expect("mono dec");
            let mut decoded = Vec::new();
            let n = dec.decode(&payload, &mut decoded).expect("decode mic");
            assert_eq!(n, 480);
        }
        other => panic!("expected MicAudio datagram, got {other:?}"),
    }
}

#[test]
fn idr_dispatch_bypasses_throttle_on_decoder_reset_and_preserves_pending_non_urgent_idr() {
    assert!(should_bypass_idr_throttle(IdrReason::DecoderReset));
    assert!(should_bypass_idr_throttle(IdrReason::DisplaySwitch));
    assert!(should_bypass_idr_throttle(IdrReason::ManualRefresh));
    assert!(!should_bypass_idr_throttle(IdrReason::InitialSync));
    assert!(!should_bypass_idr_throttle(IdrReason::PacketLoss));

    let t0 = Instant::now();
    let mut last_sent: Option<Instant> = None;

    // 1. 首次 InitialSync 允许立即发送并记录节流起点
    assert!(try_acquire_idr_dispatch(
        IdrReason::InitialSync,
        &mut last_sent,
        t0
    ));
    assert_eq!(last_sent, Some(t0));

    // 2. 10ms 后普通丢包恢复命中 350ms 节流时返回 false，且 restore_pending_idr 确保不丢失待发请求
    let engine = SessionMediaEngine::new();
    let _ = engine.take_pending_idr();
    assert!(!try_acquire_idr_dispatch(
        IdrReason::PacketLoss,
        &mut last_sent,
        t0 + Duration::from_millis(10)
    ));
    engine.restore_pending_idr(IdrReason::PacketLoss);
    assert_eq!(engine.peek_pending_idr(), Some(IdrReason::PacketLoss));

    // 3. 15ms 后前后台切换重绑 Surface 触发 DecoderReset，必须豁免 350ms 节流立即放行（0ms 恢复）
    engine.simulate_attach_surface_for_host();
    assert_eq!(engine.peek_pending_idr(), Some(IdrReason::DecoderReset));
    assert!(try_acquire_idr_dispatch(
        IdrReason::DecoderReset,
        &mut last_sent,
        t0 + Duration::from_millis(15)
    ));
    assert_eq!(engine.take_pending_idr(), Some(IdrReason::DecoderReset));
    assert_eq!(engine.peek_pending_idr(), None);
}

#[test]
fn frame_triggered_decoder_reset_is_rate_limited_but_attach_retry_stays_urgent() {
    let t0 = Instant::now();
    let mut last_sent = None;
    assert!(try_acquire_frame_idr_dispatch(
        IdrReason::DecoderReset,
        &mut last_sent,
        t0
    ));
    assert!(!try_acquire_frame_idr_dispatch(
        IdrReason::DecoderReset,
        &mut last_sent,
        t0 + Duration::from_millis(100)
    ));
    assert!(try_acquire_frame_idr_dispatch(
        IdrReason::DecoderReset,
        &mut last_sent,
        t0 + Duration::from_millis(350)
    ));
    assert!(try_acquire_idr_dispatch(
        IdrReason::DecoderReset,
        &mut last_sent,
        t0 + Duration::from_millis(360)
    ));
}

#[test]
fn mono_opus_playback_pulls_tail_and_plc_via_pcm16_upmix() {
    let audio = MobileAudioEngine::new();
    let mut mono_enc = OpusAudioEncoder::new_microphone_mono().expect("mono enc");
    let mut opus_pkt = Vec::new();

    // 推入 4 帧（40ms，满足共享抖动缓冲 40ms 初始目标水位）440Hz 单声道 Opus；
    // 拉空后继续请求额外帧以触发 jitter_mono 的 PLC 上混补偿。
    for seq in 1..=4u32 {
        let pcm: Vec<f32> = (0..OPUS_FRAME_SAMPLES_PER_CHANNEL)
            .map(|i| {
                let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
                phase.sin() * 0.65
            })
            .collect();
        mono_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode mono");
        audio.push_opus_packet(seq, 1, 10, &opus_pkt);
    }

    // 一次性请求 6 帧（60ms = 2880 帧 = 5760 个双声道交错 i16 样本）：前 4 帧来自环形缓冲，后 2 帧触发单声道 PLC 补偿且左右声道对称
    let mut out_i16 = vec![0i16; 5_760];
    let pulled = audio.pull_playback_pcm16(&mut out_i16);
    assert_eq!(pulled, 2_880);
    let plc_tail = &out_i16[4 * 960..];
    let plc_peak = plc_tail.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(
        plc_peak > 200,
        "mono PLC tail must produce smooth non-zero concealment samples, peak={plc_peak}"
    );
    for &[left, right] in plc_tail.as_chunks::<2>().0 {
        assert_eq!(left, right, "mono PLC upmix must keep L/R symmetric");
    }
}

#[test]
fn muted_audio_engine_short_circuits_opus_decode_and_recovers_after_seq_jump() {
    let audio = MobileAudioEngine::new();
    let mut stereo_enc = OpusAudioEncoder::new_system_stereo().expect("stereo enc");
    let mut opus_pkt = Vec::new();
    let mut left = vec![1.0_f32; 960];
    let mut right = vec![1.0_f32; 960];

    // 0. 未静音态先积压 4 帧有效 PCM 到播放环，随后静音再立刻解除静音：
    //    `set_local_muted(true)` 必须同步清空 `playback_ring`，解除静音后不得爆出静音前陈旧残音
    for seq in 1..=4u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.65;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode pre-mute frame");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }
    audio.set_local_muted(true);
    audio.set_local_muted(false);
    let popped_stale = audio.pull_playback_f32_planar(&mut left, &mut right);
    assert_eq!(
        popped_stale, 0,
        "set_local_muted(true) must drain pre-mute PCM from playback_ring so unmuting never plays a stale burst"
    );
    assert!(left.iter().all(|&s| s == 0.0));
    assert!(right.iter().all(|&s| s == 0.0));

    // 1. 静音态推入多包有效 Opus 帧：必须直接短路跳过解码，无锁播放环保持 0 帧输出
    audio.set_local_muted(true);
    for seq in 10..=15u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.65;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode muted frame");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }

    left.fill(1.0);
    right.fill(1.0);
    let popped_while_muted = audio.pull_playback_f32_planar(&mut left, &mut right);
    assert_eq!(
        popped_while_muted, 0,
        "muted push_opus_packet must short-circuit without pushing decoded frames into ring"
    );
    assert!(left.iter().all(|&s| s == 0.0));
    assert!(right.iter().all(|&s| s == 0.0));

    // 2. 解除静音后即便序号跨越大段静音期（如 seq=5000..=5004），也必须立即锚定并恢复清晰波形
    audio.set_local_muted(false);
    for seq in 5_000..=5_004u32 {
        let mut pcm = Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2);
        for i in 0..OPUS_FRAME_SAMPLES_PER_CHANNEL {
            let phase = 2.0 * PI * 440.0 * ((seq as usize * 480 + i) as f32) / 48_000.0;
            let sample = phase.sin() * 0.65;
            pcm.push(sample);
            pcm.push(sample);
        }
        stereo_enc
            .encode_10ms_frame(&pcm, &mut opus_pkt)
            .expect("encode resumed frame");
        audio.push_opus_packet(seq, 2, 10, &opus_pkt);
    }

    let popped_after_unmute = audio.pull_playback_f32_planar(&mut left, &mut right);
    assert!(
        popped_after_unmute >= 480,
        "unmuted playback must resume immediately after seq jump, got {popped_after_unmute}"
    );
    let peak = left[..popped_after_unmute]
        .iter()
        .map(|v| v.abs())
        .fold(0.0_f32, f32::max);
    assert!(peak > 0.2, "unmuted waveform must be audible, peak={peak}");
}

/// 在未启动升级时改变 RTT，验证遥测不会据此猜测连接路径。
#[test]
fn telemetry_snapshot_preserves_honest_connecting_path_kind_even_with_nonzero_rtt() {
    let connecting_stats = PeerConnectionStats {
        path_kind: TransportPathKind::Connecting,
        p2p_upgrade_phase: Default::default(),
        p2p_diagnostics: String::new(),
        rtt_ms: 0,
        packet_loss_pct: 0.0,
        tx_bitrate_kbps: 0,
        rx_bitrate_kbps: 0,
        remote_addr: None,
    };
    let snap = build_telemetry_snapshot(
        &connecting_stats,
        18,
        2_000,
        1_500,
        60.0,
        4_500,
        (1920, 1080, Some(VideoCodecKind::Hevc), true),
    );
    assert_eq!(
        snap.path_kind,
        TransportPathKind::Connecting,
        "must not fabricate DirectLan when transport reports Connecting with non-zero RTT"
    );
    assert_eq!(snap.rtt_ms, 18);
    assert_eq!(snap.remote_addr, None);
    assert_eq!(snap.local_addr, None);

    let relay_stats = PeerConnectionStats {
        path_kind: TransportPathKind::Relay,
        p2p_upgrade_phase: Default::default(),
        p2p_diagnostics: String::new(),
        rtt_ms: 42,
        packet_loss_pct: 0.5,
        tx_bitrate_kbps: 0,
        rx_bitrate_kbps: 0,
        remote_addr: Some("relay.example.com".to_owned()),
    };
    let relay_snap = build_telemetry_snapshot(
        &relay_stats,
        0,
        3_000,
        2_000,
        30.0,
        2_000,
        (1920, 1080, Some(VideoCodecKind::H264), true),
    );
    assert_eq!(relay_snap.path_kind, TransportPathKind::Relay);
    assert_eq!(relay_snap.rtt_ms, 42);
    assert_eq!(relay_snap.remote_addr.as_deref(), Some("relay.example.com"));
}
