//! 浏览器 QUIC Plane 2 `VideoEpochGate` 路由代次前导过滤与半环回绕回归测试。
//!
//! @author kongweiguang

use std::num::NonZeroU16;

use nndesk_protocol::frame::{VIDEO_FRAME_HEADER_SIZE, video_epoch_prefix, video_wire_epoch};
use nndesk_protocol::{FrameFlags, VideoFrameHeader};
use nndesk_web::video_epoch_gate::{VideoEpochGate, VideoStreamPrefixOutcome};

/// 普通帧头直接穿透，不影响未携带代次前导的初始流。
#[test]
fn plain_video_header_passes_through_without_advancing_epoch() {
    let mut gate = VideoEpochGate::new();
    let header = VideoFrameHeader {
        frame_seq: 1,
        capture_timestamp_us: 1000,
        display_id: 0,
        codec: 1,
        flags: FrameFlags::KEY_FRAME,
        encode_time_us: 500,
        payload_len: 16,
    };
    let mut encoded = [0u8; VIDEO_FRAME_HEADER_SIZE];
    header.encode_into(&mut encoded).expect("valid header");
    assert_eq!(
        gate.on_stream_first_block(&encoded),
        VideoStreamPrefixOutcome::NotEpochPrefix
    );
    assert_eq!(gate.current(), 0);
    assert!(gate.is_current(0));
}

/// 前导推进代次后立即淘汰迟到旧流，同时允许同代次多条流共存并拒绝无效前导。
#[test]
fn epoch_prefix_advances_generation_drops_stale_streams_and_rejects_corrupted_prefix() {
    let mut gate = VideoEpochGate::new();

    // 路径切换：现代映射初始代际 0 对应线缆 1，首次切换为线缆 2 -> 内部 1。
    let p2 = video_epoch_prefix(NonZeroU16::new(2).unwrap());
    assert_eq!(
        gate.on_stream_first_block(&p2),
        VideoStreamPrefixOutcome::AcceptedEpoch(1)
    );
    assert_eq!(gate.current(), 1);
    assert!(!gate.is_current(0));
    assert!(gate.is_current(1));

    // 同代次另一条流重复携带前导 2 必须正常放行。
    assert_eq!(
        gate.on_stream_first_block(&p2),
        VideoStreamPrefixOutcome::AcceptedEpoch(1)
    );
    assert_eq!(gate.current(), 1);

    // 迟到的旧流携带前导 1 必须判为过期并整条丢弃。
    let p1 = video_epoch_prefix(NonZeroU16::new(1).unwrap());
    assert_eq!(
        gate.on_stream_first_block(&p1),
        VideoStreamPrefixOutcome::DropStaleEpoch
    );
    assert_eq!(gate.current(), 1);

    // 篡改尾字节或线缆代次为 0 均不得识别为有效前导。
    let mut corrupted = p2;
    corrupted[VIDEO_FRAME_HEADER_SIZE - 1] = 0x00;
    assert_eq!(
        gate.on_stream_first_block(&corrupted),
        VideoStreamPrefixOutcome::NotEpochPrefix
    );
    let mut zero_epoch = [0xff; VIDEO_FRAME_HEADER_SIZE];
    zero_epoch[..12].copy_from_slice(b"NNDeskEpoch1");
    zero_epoch[12..14].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(
        gate.on_stream_first_block(&zero_epoch),
        VideoStreamPrefixOutcome::NotEpochPrefix
    );
}

/// 跨 `u16::MAX -> 1` 回绕时保持单调递增不误判过期。
#[test]
fn epoch_gate_handles_u16_max_to_one_wraparound() {
    let mut gate = VideoEpochGate::new();
    // 逐步推进至内部代际 65534（线缆 65535）。
    for step in [20_000u16, 40_000, 65_535] {
        let prefix = video_epoch_prefix(NonZeroU16::new(step).unwrap());
        assert!(matches!(
            gate.on_stream_first_block(&prefix),
            VideoStreamPrefixOutcome::AcceptedEpoch(_)
        ));
    }
    assert_eq!(gate.current(), 65_534);
    assert_eq!(video_wire_epoch(gate.current()), u16::MAX);

    let wrap = video_epoch_prefix(NonZeroU16::new(1).unwrap());
    assert_eq!(
        gate.on_stream_first_block(&wrap),
        VideoStreamPrefixOutcome::AcceptedEpoch(65_535)
    );
    assert!(!gate.is_current(65_534));
    assert!(gate.is_current(65_535));
}
