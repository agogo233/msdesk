//! `nndesk-web` 协议编解码、票据解析、WebRTC 15 KiB 分片重组、64 KiB 流式 BLAKE3 与键码映射单测。
//!
//! @author kongweiguang

use nndesk_domain::{
    DeviceOs, EndpointIdentity, LinkDiagReport, LinkPathMode, LocalEnvStatus, NatTopologyKind,
};
use nndesk_protocol::{
    AuthMethod, BulkChannelKind, BulkFrame, ControlMessage, DatagramPacket, FileTransferFrame,
    FrameFlags, KeyState, MobileViewportFitParams, ModifierFlags, ReliableInputEvent,
    VideoFrameHeader, WebRtcChannelKind, WebRtcSignalKind, WireVideoCodec,
    compute_auth_proof_digest, decode_bulk_frame, encode_control_frame,
};
use nndesk_web::codec::{
    STREAMING_FILE_CHUNK_BYTES, StreamingBlake3, WebDcReassembler, decode_control_frame_tolerant,
    decode_webrtc_bulk_mux, default_browser_net_env, encode_control_message,
    encode_diag_probe_request, encode_file_chunk_bulk_frame, encode_file_complete_bulk_frame,
    encode_file_offer_bulk_frame, encode_mouse_move_datagram, encode_pong_frame,
    encode_webrtc_bulk_mux, evaluate_web_diagnosis, evaluate_web_local_diagnosis,
    parse_video_header, split_dc_chunks,
};
use nndesk_web::keymap_hid::{build_key_event, dom_code_to_hid};
use nndesk_web::session_auth::{TRUSTED_PEER_CREDENTIAL, WebConnectConfig};
use nndesk_web::ticket::{
    WebPeerAddress, WebShareTicket, generate_secret_key_hex, parse_assist_share_input,
    public_endpoint_id_from_secret,
};
use uuid::Uuid;

/// 验证浏览器 Ed25519 密钥生成与 `EndpointId` 派生稳定且无碰撞。
#[test]
fn ed25519_identity_generation_and_derivation() {
    let sk_a = generate_secret_key_hex();
    let sk_b = generate_secret_key_hex();
    assert_eq!(sk_a.len(), 64);
    assert_ne!(sk_a, sk_b);
    let pk_a1 = public_endpoint_id_from_secret(&sk_a).expect("derive pk a");
    let pk_a2 = public_endpoint_id_from_secret(&sk_a).expect("derive pk a again");
    assert_eq!(pk_a1, pk_a2);
    assert_eq!(pk_a1.len(), 64);
    assert!(EndpointIdentity::parse(&pk_a1).is_ok());
}

/// 验证 `nnd1:` 分享票据编解码以及带中文微信分享文案的智能口令提取。
#[test]
fn share_ticket_roundtrip_and_smart_pin_extract() {
    let sk = generate_secret_key_hex();
    let ep = public_endpoint_id_from_secret(&sk).expect("pk");
    let ticket = WebShareTicket {
        address: WebPeerAddress {
            endpoint_id: EndpointIdentity::parse(&ep).expect("valid ep"),
            direct_addrs: vec!["192.168.1.20:51820".to_owned()],
            relay_url: Some("https://desk.example.com/relay".to_owned()),
        },
        device_name: Some("开发机-Win11".to_owned()),
        os: Some(DeviceOs::Windows),
    };
    let encoded = ticket.encode().expect("encode ticket");
    assert!(encoded.starts_with("nnd1:"));

    let share_msg = format!("来帮我看看电脑：\n票据：{encoded}\n验证码：847 291（15 分钟有效）");
    let parsed = parse_assist_share_input(&share_msg);
    assert_eq!(parsed.target, encoded);
    assert_eq!(parsed.pin.as_deref(), Some("847291"));
    let decoded = parsed.ticket.expect("decoded ticket");
    assert_eq!(decoded, ticket);
}

/// 验证 `nndesk/1` 鉴权配置自动推断（PIN / 无人值守 / 同账号免密 `TrustedPeerKey`）与挑战摘要一致。
#[test]
fn handshake_auth_modes_and_challenge_digest() {
    let server_nonce = [0x42u8; 32];
    let client_nonce = [0x24u8; 16];

    // 1. 同账号免密信任直连（无密码自动推导 TrustedPeerKey）
    let trusted_cfg: WebConnectConfig = serde_json::from_str(
        r#"{"endpoint_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    )
    .expect("parse cfg");
    let resp = trusted_cfg
        .build_auth_response(&server_nonce, &[AuthMethod::TrustedPeerKey], client_nonce)
        .expect("trusted auth");
    let ControlMessage::AuthResponse(proof) = resp else {
        panic!("expected AuthResponse");
    };
    assert_eq!(proof.method, AuthMethod::TrustedPeerKey);
    assert_eq!(
        proof.proof_bytes,
        compute_auth_proof_digest(&server_nonce, &client_nonce, TRUSTED_PEER_CREDENTIAL)
    );

    // 2. 协助票据 6 位 PIN
    let pin_cfg: WebConnectConfig = serde_json::from_str(
        r#"{"endpoint_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","credential":"847291"}"#,
    )
    .expect("parse pin cfg");
    let resp = pin_cfg
        .build_auth_response(&server_nonce, &[AuthMethod::TemporaryPin], client_nonce)
        .expect("pin auth");
    let ControlMessage::AuthResponse(proof) = resp else {
        panic!("expected AuthResponse");
    };
    assert_eq!(proof.method, AuthMethod::TemporaryPin);
    assert_eq!(
        proof.proof_bytes,
        compute_auth_proof_digest(&server_nonce, &client_nonce, b"847291")
    );
}

/// 验证 Plane 0 扩展消息（`WebRtcSignal` / `DiagProbeRequest` / `MobileViewportFitRequest` / `ListAppsCatalogV2`）
/// 与容错解码（未知枚举标签返回 `Ok(None)` 不断连）。
#[test]
fn control_extensions_and_tolerant_unknown_enum() {
    let signal = ControlMessage::WebRtcSignal {
        kind: WebRtcSignalKind::Offer,
        payload: "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\n".to_owned(),
        mid: Some("0".to_owned()),
        mline_index: Some(0),
    };
    let framed = encode_control_message(&signal).expect("encode signal");
    let decoded = decode_control_frame_tolerant(&framed).expect("decode signal");
    assert_eq!(decoded, Some(signal));

    let probe_framed = encode_diag_probe_request(77, 123_456, 4096, 2048).expect("encode probe");
    let Some(ControlMessage::DiagProbeRequest {
        probe_id,
        uplink_payload,
        echo_bytes,
        ..
    }) = decode_control_frame_tolerant(&probe_framed).expect("decode probe")
    else {
        panic!("expected DiagProbeRequest");
    };
    assert_eq!(probe_id, 77);
    assert_eq!(uplink_payload.len(), 4096);
    assert_eq!(echo_bytes, 2048);

    let pong_framed = encode_pong_frame(99, 555_000, 556_200).expect("encode pong");
    assert_eq!(
        decode_control_frame_tolerant(&pong_framed).expect("decode pong"),
        Some(ControlMessage::Pong {
            seq: 99,
            client_ts_us: 555_000,
            host_rx_us: 556_200,
        })
    );

    let fit = MobileViewportFitParams {
        enabled: true,
        canvas_width_pt: 390,
        canvas_height_pt: 844,
        device_pixel_ratio_x100: 300,
        is_tablet: false,
        font_zoom_delta: 1,
        force_restore_all: false,
    }
    .to_message();
    let fit_bytes = encode_control_frame(&fit).expect("encode fit");
    assert_eq!(
        decode_control_frame_tolerant(&fit_bytes).expect("decode fit"),
        Some(fit)
    );

    // 构造一个未来版本的未知 ControlMessage 枚举变体（varint 250 = 0xFA 0x01）
    let future_payload = [0xFAu8, 0x01, 0x00, 0x01];
    let mut future_frame = Vec::with_capacity(4 + future_payload.len());
    future_frame.extend_from_slice(&(future_payload.len() as u32).to_be_bytes());
    future_frame.extend_from_slice(&future_payload);
    assert_eq!(
        decode_control_frame_tolerant(&future_frame).expect("unknown enum must be skipped"),
        None
    );
}

/// 验证 Plane 1 Datagram、Plane 2 28B 视频帧头、以及 WebRTC 9B 头 15 KiB 分片/乱序重组/丢片计数。
#[test]
fn media_headers_datagram_and_webrtc_15kib_chunking() {
    let dg = encode_mouse_move_datagram(9, 1, 0.5, 0.25).expect("mouse dg");
    assert_eq!(dg.len(), 11);
    assert!(matches!(
        DatagramPacket::decode(&dg).expect("decode dg"),
        DatagramPacket::MouseMove {
            seq: 9,
            display_id: 1,
            ..
        }
    ));

    let hdr = VideoFrameHeader::new(
        100,
        999_000,
        2,
        WireVideoCodec::Hevc,
        FrameFlags::empty().with(FrameFlags::KEY_FRAME),
        40_000,
    )
    .with_encode_time_us(2_350);
    let raw_hdr = hdr.to_bytes().expect("hdr bytes");
    let parsed = parse_video_header(&raw_hdr).expect("parse hdr");
    assert_eq!(parsed.frame_seq, 100);
    assert_eq!(parsed.display_id, 2);
    assert_eq!(parsed.codec, WireVideoCodec::Hevc as u8);
    assert_eq!(parsed.encode_time_us, 2_350);
    assert_eq!(parsed.header_len, 28);

    // 40 KiB 视频帧应切为 3 片且每片 <= 15 KiB
    let mut big_video = raw_hdr.to_vec();
    big_video.extend(vec![0xABu8; 40_000]);
    let chunks = split_dc_chunks(WebRtcChannelKind::Video as u8, 11, &big_video).expect("split");
    assert_eq!(chunks.len(), 3);
    assert!(chunks.iter().all(|c| c.len() <= 15 * 1024));

    let mut reasm = WebDcReassembler::new();
    // 故意乱序喂入第 2、0、1 片
    assert!(
        reasm
            .push_chunk(&chunks[2])
            .expect("p2")
            .completed
            .is_none()
    );
    assert!(
        reasm
            .push_chunk(&chunks[0])
            .expect("p0")
            .completed
            .is_none()
    );
    let step1 = reasm.push_chunk(&chunks[1]).expect("p1");
    assert_eq!(step1.dropped_delta, 0);
    let (kind, assembled) = step1.completed.expect("reassembled");
    assert_eq!(kind, WebRtcChannelKind::Video as u8);
    assert_eq!(assembled, big_video);

    // 模拟丢片：只喂入 msg 12 的第 0 片，再完整收到 msg 13，应淘汰残缺 msg 12 并上报 dropped_delta = 1
    let chunks_12 = split_dc_chunks(WebRtcChannelKind::Video as u8, 12, &big_video).expect("s12");
    assert!(
        reasm
            .push_chunk(&chunks_12[0])
            .expect("12.0")
            .completed
            .is_none()
    );
    let single_13 =
        split_dc_chunks(WebRtcChannelKind::Video as u8, 13, b"small-frame").expect("s13");
    let step13 = reasm.push_chunk(&single_13[0]).expect("13.0");
    assert!(step13.completed.is_some());
    assert_eq!(step13.dropped_delta, 1);
}

/// 验证 64 KiB 分块流式上传（Offer/Chunk/Complete）增量 BLAKE3 与 WebRTC `nndesk-bulk` 多路复用封包。
#[test]
fn streaming_64kib_file_transfer_and_bulk_mux() {
    let tid = Uuid::new_v4().to_string();
    let total_len = STREAMING_FILE_CHUNK_BYTES * 2 + 1234;
    let file_bytes: Vec<u8> = (0..total_len).map(|i| ((i * 31) & 0xff) as u8).collect();

    // Offer 携带空哈希（全零占位），流式边读边算 BLAKE3
    let offer_bytes = encode_file_offer_bulk_frame(
        &tid,
        "demo.bin".to_owned(),
        "/@drop/0/32768/32768".to_owned(),
        total_len as u64,
        STREAMING_FILE_CHUNK_BYTES as u32,
        "",
    )
    .expect("offer");
    let BulkFrame::FileTransfer(FileTransferFrame::Offer { blake3_hash, .. }) =
        decode_bulk_frame(&offer_bytes).expect("decode offer")
    else {
        panic!("expected Offer");
    };
    assert_eq!(blake3_hash, [0u8; 32]);

    let mut hasher = StreamingBlake3::new();
    for (idx, chunk) in file_bytes.chunks(STREAMING_FILE_CHUNK_BYTES).enumerate() {
        let offset = (idx * STREAMING_FILE_CHUNK_BYTES) as u64;
        hasher.update(chunk);
        let framed = encode_file_chunk_bulk_frame(&tid, offset, chunk).expect("chunk");
        let bulk = decode_bulk_frame(&framed).expect("decode chunk");
        // 验证经 WebRTC `nndesk-bulk` 复用前缀往返（奇数 stream_id = 3）
        let muxed = encode_webrtc_bulk_mux(BulkChannelKind::FileTransfer, 3, &bulk).expect("mux");
        let (kind, stream_id, decoded_bulk) = decode_webrtc_bulk_mux(&muxed).expect("unmux");
        assert_eq!(kind, BulkChannelKind::FileTransfer);
        assert_eq!(stream_id, 3);
        assert_eq!(decoded_bulk, bulk);
    }

    let expected_hex = hex::encode(blake3::hash(&file_bytes).as_bytes());
    assert_eq!(hasher.total_bytes(), total_len as u64);
    assert_eq!(hasher.finalize_hex(), expected_hex);

    let complete_bytes =
        encode_file_complete_bulk_frame(&tid, &hasher.finalize_hex()).expect("complete");
    let BulkFrame::FileTransfer(FileTransferFrame::Complete { blake3_hash, .. }) =
        decode_bulk_frame(&complete_bytes).expect("decode complete")
    else {
        panic!("expected Complete");
    };
    assert_eq!(hex::encode(blake3_hash), expected_hex);
}

/// 验证 W3C 键盘映射、跨系统 Ctrl/Cmd 互换以及领域诊断引擎集成。
#[test]
fn keymap_and_diagnosis_bundle() {
    assert_eq!(dom_code_to_hid("KeyC"), Some(0x06));
    assert_eq!(dom_code_to_hid("ControlLeft"), Some(0xE0));
    assert_eq!(dom_code_to_hid("MetaLeft"), Some(0xE3));

    // Windows 浏览器控 macOS 主机：左 Ctrl 自动映射为 macOS Command (MetaLeft = 0xE3)
    let ev = build_key_event(
        "ControlLeft",
        true,
        ModifierFlags::CTRL,
        DeviceOs::Windows,
        DeviceOs::MacOs,
        true,
    )
    .expect("key event");
    let ReliableInputEvent::Key {
        hid_usage,
        state,
        modifiers,
        ..
    } = ev
    else {
        panic!("expected Key");
    };
    assert_eq!(hid_usage, Some(0xE3));
    assert_eq!(state, KeyState::Pressed);
    assert!(modifiers.contains(ModifierFlags::META));

    // 验证链路诊断与代理规则生成
    let mut remote_env = default_browser_net_env();
    remote_env.tun_interface = Some("Mihomo".to_owned());
    remote_env.nat_kind = NatTopologyKind::Symmetric;
    let report = LinkDiagReport {
        path_mode: LinkPathMode::Relay,
        rtt_avg_ms: 48,
        rtt_min_ms: 40,
        rtt_max_ms: 60,
        jitter_ms: 5,
        uplink_mbps: 12.0,
        downlink_mbps: 25.0,
        loss_percent: 0.0,
        local_env: default_browser_net_env(),
        remote_env,
        same_lan_mdns_missed: false,
    };
    let bundle = evaluate_web_diagnosis(&report, &["https://desk.example.com".to_owned()]);
    assert!(bundle.clash_rules.contains("desk.example.com"));
    assert!(bundle.clash_rules.contains("stun.miwifi.com"));
    assert!(!bundle.diagnosis.headline.is_empty());

    // 验证单机预检真值（未建连浏览器绝不伪造“运营商大内网 / 被控端缺少公网 IPv6”）
    let local_unprobed = evaluate_web_local_diagnosis(
        &default_browser_net_env(),
        false,
        &["https://desk.example.com".to_owned()],
    );
    assert_eq!(local_unprobed.diagnosis.status, LocalEnvStatus::Unprobed);
    assert!(
        local_unprobed
            .ai_prompt_chat
            .contains("尚未连接远端被控设备")
    );
    assert!(
        !local_unprobed
            .ai_prompt_chat
            .contains("被控端缺少公网 IPv6")
    );
}
