//! `nndesk-web` 协议编解码、票据解析、WebRTC 15 KiB 分片重组、64 KiB 流式 BLAKE3 与键码映射单测。
//!
//! @author kongweiguang

use nndesk_domain::{
    CursorCaptureMode, CursorMode, CursorPresentation, DeviceOs, EndpointIdentity, LinkDiagReport,
    LinkPathMode, LocalEnvStatus, NatTopologyKind, TransferId,
};
use nndesk_protocol::{
    AuthMethod, AuthProof, BulkChannelKind, BulkFrame, ControlMessage, CursorBitmap,
    CursorPresentationUpdate, CursorShapeUpdate, CursorStateUpdate, CursorStreamScope,
    DatagramPacket, FEAT_CURSOR_PRESENTATION, FEAT_TRANSFER_RESOLVED_PATH, FileTransferFrame,
    FrameFlags, KeyState, MAX_APP_PATH_BYTES, MobileViewportFitParams, ModifierFlags,
    PeerCapabilitiesExtInfo, ReliableInputEvent, VideoFrameHeader, WebRtcChannelKind,
    WebRtcSignalKind, WireVideoCodec, compute_auth_proof_digest, decode_bulk_frame,
    encode_control_frame,
};
use nndesk_web::codec::{
    STREAMING_FILE_CHUNK_BYTES, StreamingBlake3, WebDcReassembler, decode_control_frame_tolerant,
    decode_webrtc_bulk_mux, default_browser_net_env, encode_control_message,
    encode_diag_probe_request, encode_file_chunk_bulk_frame, encode_file_complete_bulk_frame,
    encode_file_offer_bulk_frame, encode_file_transfer_ctrl_frame, encode_mouse_move_datagram,
    encode_pong_frame, encode_webrtc_bulk_mux, evaluate_web_diagnosis,
    evaluate_web_local_diagnosis, parse_video_header, split_dc_chunks,
};
use nndesk_web::file_transfer_compat::sanitize_resolved_path;
use nndesk_web::keymap_hid::{build_key_event, dom_code_to_hid};
use nndesk_web::session_auth::{
    CREDENTIAL_AUTH_FAILED_REASON, TRUSTED_PEER_CREDENTIAL, WebAuthRetryState, WebConnectConfig,
    WebCursorControlEvent, cursor_control_message_to_json, cursor_negotiation_for_peer,
    normalize_cursor_control_message,
};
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

/// 构造鉴权回归配置；endpoint 在纯握手逻辑中不参与验证，仅填写稳定的占位值。
fn web_config(credential: &str, auth_method: &str) -> WebConnectConfig {
    serde_json::from_value(serde_json::json!({
        "endpoint_id": "a".repeat(64),
        "credential": credential,
        "auth_method": auth_method,
    }))
    .expect("parse web config")
}

/// 提取认证证明，让测试直接断言线缆方法、摘要和主机验证结果。
fn into_auth_proof(message: ControlMessage) -> AuthProof {
    let ControlMessage::AuthResponse(proof) = message else {
        panic!("expected AuthResponse");
    };
    proof
}

/// 按 `DefaultHostAuthVerifier` 的摘要规则模拟主机，以分离的 PIN 和固定密码验证回退。
fn host_accepts_proof(
    server_nonce: &[u8; 32],
    proof: &AuthProof,
    temporary_pin: &[u8],
    unattended_password: &[u8],
) -> bool {
    let credential = match proof.method {
        AuthMethod::TemporaryPin => temporary_pin,
        AuthMethod::UnattendedPassword => unattended_password,
        AuthMethod::TrustedPeerKey => return false,
    };
    let expected = compute_auth_proof_digest(server_nonce, &proof.client_nonce, credential);
    expected.as_slice() == proof.proof_bytes.as_slice()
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

/// 6 位无人值守密码在双方法主机上仅回退一次，在仅密码主机上则立即使用正确方法。
#[test]
fn six_digit_unattended_password_succeeds_with_single_fallback() {
    let cfg = web_config("654321", "");
    let mut auth_state = WebAuthRetryState::new(cfg.clone());
    let both = [AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword];
    let server_nonce = [0x42u8; 32];
    let client_nonce = [0x24u8; 16];

    let first = into_auth_proof(
        auth_state
            .config()
            .build_auth_response(&server_nonce, &both, client_nonce)
            .expect("first auth response"),
    );
    assert_eq!(first.method, AuthMethod::TemporaryPin);
    assert!(!host_accepts_proof(
        &server_nonce,
        &first,
        b"123456",
        b"654321"
    ));

    let fallback = auth_state.fallback_auth_method_after_failure(
        &both,
        first.method,
        Some(CREDENTIAL_AUTH_FAILED_REASON),
    );
    assert_eq!(fallback, Some(AuthMethod::UnattendedPassword));
    assert!(auth_state.retry_with_fallback(fallback));

    // 重试使用全新 challenge/client nonce，并把方法显式钉为 unattended，禁止继续级联。
    let retry_server_nonce = [0x43u8; 32];
    let retry_client_nonce = [0x25u8; 16];
    let retry = into_auth_proof(
        auth_state
            .config()
            .build_auth_response(&retry_server_nonce, &both, retry_client_nonce)
            .expect("fallback auth response"),
    );
    assert_eq!(retry.method, AuthMethod::UnattendedPassword);
    assert!(host_accepts_proof(
        &retry_server_nonce,
        &retry,
        b"123456",
        b"654321"
    ));
    assert_eq!(
        auth_state.fallback_auth_method_after_failure(
            &both,
            retry.method,
            Some(CREDENTIAL_AUTH_FAILED_REASON),
        ),
        None
    );
    assert!(!auth_state.retry_with_fallback(Some(AuthMethod::UnattendedPassword)));

    let immediate = into_auth_proof(
        cfg.build_auth_response(
            &server_nonce,
            &[AuthMethod::UnattendedPassword],
            client_nonce,
        )
        .expect("unattended-only auth response"),
    );
    assert_eq!(immediate.method, AuthMethod::UnattendedPassword);
    assert!(host_accepts_proof(
        &server_nonce,
        &immediate,
        b"123456",
        b"654321"
    ));
}

/// 分享票据的显式 PIN 以及锁定、取消、主机拒绝等非凭据错误都不得触发换方式重试。
#[test]
fn explicit_pin_and_non_credential_failures_never_fallback() {
    let both = [AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword];
    let server_nonce = [0x42u8; 32];
    let client_nonce = [0x24u8; 16];
    let explicit_pin = WebAuthRetryState::new(web_config("654321", "pin"));
    let proof = into_auth_proof(
        explicit_pin
            .config()
            .build_auth_response(&server_nonce, &both, client_nonce)
            .expect("explicit pin response"),
    );
    assert_eq!(proof.method, AuthMethod::TemporaryPin);
    assert!(!host_accepts_proof(
        &server_nonce,
        &proof,
        b"123456",
        b"654321"
    ));
    let explicit_fallback = explicit_pin.fallback_auth_method_after_failure(
        &both,
        proof.method,
        Some(CREDENTIAL_AUTH_FAILED_REASON),
    );
    assert_eq!(explicit_fallback, None);
    assert!(!explicit_pin.clone().retry_with_fallback(explicit_fallback));
    assert!(
        !explicit_pin
            .clone()
            .retry_with_fallback(Some(AuthMethod::UnattendedPassword))
    );

    let automatic = WebAuthRetryState::new(web_config("654321", ""));
    for reason in [
        Some("认证尝试过多，已锁定 5 秒"),
        Some("操作已取消"),
        Some("被控端用户拒绝接入"),
        Some("被控端已关闭他人远程协助"),
        Some("未知拒绝原因"),
        None,
    ] {
        assert_eq!(
            automatic.fallback_auth_method_after_failure(&both, AuthMethod::TemporaryPin, reason),
            None,
            "reason must not retry: {reason:?}"
        );
    }
}

/// 错误的 6 位凭据最多产生 TemporaryPin + UnattendedPassword 两次证明，绝不无限重试。
#[test]
fn wrong_six_digit_credential_stops_after_one_fallback() {
    let both = [AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword];
    let mut auth_state = WebAuthRetryState::new(web_config("000000", ""));
    let mut attempts = Vec::new();

    loop {
        assert!(attempts.len() < 2, "fallback exceeded one retry");
        let attempt_index = attempts.len() as u8;
        let server_nonce = [0x50u8 + attempt_index; 32];
        let client_nonce = [0x60u8 + attempt_index; 16];
        let proof = into_auth_proof(
            auth_state
                .config()
                .build_auth_response(&server_nonce, &both, client_nonce)
                .expect("auth response"),
        );
        attempts.push(proof.method);
        if host_accepts_proof(&server_nonce, &proof, b"123456", b"654321") {
            break;
        }
        let fallback = auth_state.fallback_auth_method_after_failure(
            &both,
            proof.method,
            Some(CREDENTIAL_AUTH_FAILED_REASON),
        );
        if !auth_state.retry_with_fallback(fallback) {
            break;
        }
        assert_eq!(attempts.len(), 1, "only the first failure may retry");
    }

    assert_eq!(
        attempts,
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword]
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

/// 验证现代光标呈现/状态线缆往返，以及 JS 事件中的内嵌、流代次、可见性与位图热点。
#[test]
fn cursor_modern_events_roundtrip_and_normalize() {
    let stream = CursorStreamScope::Display {
        display_id: 3,
        binding_generation: 9,
    };
    let presentation = ControlMessage::CursorPresentationChanged(CursorPresentationUpdate {
        stream: stream.clone(),
        epoch: 11,
        requested_mode: CursorMode::RemoteRendered,
        capture_mode: CursorCaptureMode::Embedded,
        effective_mode: CursorPresentation::EmbeddedVideo,
        effective_from_frame_seq: 1000,
        fallback_reason: None,
    });
    let presentation_wire = encode_control_message(&presentation).expect("encode presentation");
    assert_eq!(
        decode_control_frame_tolerant(&presentation_wire).expect("decode presentation"),
        Some(presentation.clone())
    );
    let Some(WebCursorControlEvent::CursorPresentationChanged(event)) =
        normalize_cursor_control_message(&presentation)
    else {
        panic!("expected normalized CursorPresentationChanged");
    };
    assert!(event.embedded);
    assert_eq!(event.display_id, Some(3));
    assert_eq!(event.binding_generation, 9);
    assert_eq!(event.effective_from_frame_seq, 1000);

    let state = ControlMessage::CursorState(CursorStateUpdate {
        stream,
        epoch: 11,
        sequence: 8,
        visible: false,
        x_norm: 1234,
        y_norm: 65535,
        shape_id: 99,
        shape: Some(CursorBitmap {
            width: 2,
            height: 1,
            hotspot_x: 1,
            hotspot_y: 0,
            rgba_pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
        }),
    });
    let state_wire = encode_control_message(&state).expect("encode state");
    assert_eq!(
        decode_control_frame_tolerant(&state_wire).expect("decode state"),
        Some(state.clone())
    );
    let Some(WebCursorControlEvent::CursorState(event)) = normalize_cursor_control_message(&state)
    else {
        panic!("expected normalized CursorState");
    };
    assert!(!event.visible);
    assert_eq!(event.display_id, Some(3));
    assert_eq!(event.shape_id, 99);
    let shape = event.shape.expect("cursor bitmap");
    assert_eq!((shape.width, shape.height), (2, 1));
    assert_eq!((shape.hotspot_x, shape.hotspot_y), (1, 0));
    assert_eq!(shape.rgba_pixels.len(), 8);
}

/// 验证 Web 显式宣告现代光标能力，且仅旧主机按后端标签保守推断采集形态。
#[test]
fn cursor_feature_bit_and_legacy_backend_inference() {
    let cfg: WebConnectConfig = serde_json::from_str(
        r#"{"endpoint_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    )
    .expect("parse cfg");
    let ControlMessage::PeerCapabilitiesExt { feature_bits, .. } =
        cfg.build_peer_capabilities_ext()
    else {
        panic!("expected PeerCapabilitiesExt");
    };
    assert_ne!(feature_bits & FEAT_CURSOR_PRESENTATION, 0);

    for (label, expected) in [
        ("SCK", Some(CursorCaptureMode::Embedded)),
        ("PipeWire", Some(CursorCaptureMode::Embedded)),
        ("DXGI", Some(CursorCaptureMode::Separate)),
        ("GDI", Some(CursorCaptureMode::Excluded)),
        ("unknown", None),
    ] {
        let info = PeerCapabilitiesExtInfo {
            feature_bits: 0,
            hw_encode: false,
            capture_backend: label.to_owned(),
        };
        assert_eq!(cursor_negotiation_for_peer(Some(&info)), (false, expected));
        let Some(WebCursorControlEvent::PeerCapabilitiesExt(event)) =
            normalize_cursor_control_message(&info.to_message())
        else {
            panic!("expected normalized PeerCapabilitiesExt");
        };
        assert_eq!(event.capture_backend_label, label);
        assert!(!event.cursor_presentation_supported);
        assert_eq!(event.legacy_capture_mode, expected);
    }

    let modern_sck = PeerCapabilitiesExtInfo {
        feature_bits: FEAT_CURSOR_PRESENTATION,
        hw_encode: false,
        capture_backend: "SCK".to_owned(),
    };
    assert_eq!(cursor_negotiation_for_peer(Some(&modern_sck)), (true, None));

    let legacy_shape = ControlMessage::CursorShape(CursorShapeUpdate {
        shape_id: 7,
        visible: false,
        width: 0,
        height: 0,
        hotspot_x: 0,
        hotspot_y: 0,
        rgba_pixels: Vec::new(),
    });
    assert!(matches!(
        normalize_cursor_control_message(&legacy_shape),
        Some(WebCursorControlEvent::CursorShape(_))
    ));
}

/// 主机端模拟 Iroh 的控制泵与 WebRTC 的 `wasm_decode_control_frame`：二者都经过同一个转换入口。
fn decode_iroh_cursor_json(framed: &[u8]) -> serde_json::Value {
    let msg = decode_control_frame_tolerant(framed)
        .expect("decode Iroh cursor frame")
        .expect("known cursor message");
    cursor_control_message_to_json(&msg)
        .expect("convert Iroh cursor message")
        .expect("normalized cursor event")
}

/// WebRTC 与 Iroh 共用 tolerant decoder 和 `control_message_to_js` 的纯 JSON 投影。
fn decode_webrtc_cursor_json(framed: &[u8]) -> serde_json::Value {
    let msg = decode_control_frame_tolerant(framed)
        .expect("decode WebRTC cursor frame")
        .expect("known cursor message");
    cursor_control_message_to_json(&msg)
        .expect("convert WebRTC cursor message")
        .expect("normalized cursor event")
}

/// 64 位 FNV 形状哈希和 u64::MAX 在两条传输路径及旧版 Shape 中都不得被 Number 截断。
#[test]
fn cursor_u64_ids_are_lossless_on_iroh_and_webrtc_paths() {
    for shape_id in [u64::MAX, 0xcbf29ce484222325u64] {
        let state = ControlMessage::CursorState(CursorStateUpdate {
            stream: CursorStreamScope::Display {
                display_id: 3,
                binding_generation: u64::MAX,
            },
            epoch: u64::MAX,
            sequence: u64::MAX,
            visible: true,
            x_norm: 1234,
            y_norm: 5678,
            shape_id,
            shape: Some(CursorBitmap {
                width: 1,
                height: 1,
                hotspot_x: 0,
                hotspot_y: 0,
                rgba_pixels: vec![255; 4],
            }),
        });
        let framed = encode_control_message(&state).expect("encode cursor state");
        let iroh = decode_iroh_cursor_json(&framed);
        let webrtc = decode_webrtc_cursor_json(&framed);
        let expected_id = shape_id.to_string();
        let expected_max = u64::MAX.to_string();
        for value in [&iroh, &webrtc] {
            let event = &value["CursorState"];
            assert_eq!(event["shape_id"].as_str(), Some(expected_id.as_str()));
            assert_eq!(event["epoch"].as_str(), Some(expected_max.as_str()));
            assert_eq!(event["sequence"].as_str(), Some(expected_max.as_str()));
            assert_eq!(
                event["binding_generation"].as_str(),
                Some(expected_max.as_str())
            );
            assert_eq!(
                event["stream"]["Display"]["binding_generation"].as_str(),
                Some(expected_max.as_str())
            );
        }

        let legacy = ControlMessage::CursorShape(CursorShapeUpdate {
            shape_id,
            visible: true,
            width: 1,
            height: 1,
            hotspot_x: 0,
            hotspot_y: 0,
            rgba_pixels: vec![255; 4],
        });
        let legacy_framed = encode_control_message(&legacy).expect("encode legacy shape");
        for value in [
            decode_iroh_cursor_json(&legacy_framed),
            decode_webrtc_cursor_json(&legacy_framed),
        ] {
            assert_eq!(
                value["CursorShape"]["shape_id"].as_str(),
                Some(expected_id.as_str())
            );
        }
    }
}

/// 呈现帧边界和视频帧头中的 u64 也使用十进制字符串，供 BigInt 比较而非浮点中转。
#[test]
fn cursor_transition_and_video_header_u64_fields_are_decimal_strings() {
    let presentation = ControlMessage::CursorPresentationChanged(CursorPresentationUpdate {
        stream: CursorStreamScope::Display {
            display_id: 3,
            binding_generation: u64::MAX,
        },
        epoch: u64::MAX,
        requested_mode: CursorMode::RemoteRendered,
        capture_mode: CursorCaptureMode::Excluded,
        effective_mode: CursorPresentation::NativeLocal,
        effective_from_frame_seq: u64::MAX,
        fallback_reason: None,
    });
    let framed = encode_control_message(&presentation).expect("encode presentation");
    for value in [
        decode_iroh_cursor_json(&framed),
        decode_webrtc_cursor_json(&framed),
    ] {
        let event = &value["CursorPresentationChanged"];
        let expected = u64::MAX.to_string();
        assert_eq!(
            event["effective_from_frame_seq"].as_str(),
            Some(expected.as_str())
        );
        assert_eq!(event["epoch"].as_str(), Some(expected.as_str()));
        assert_eq!(
            event["stream"]["Display"]["binding_generation"].as_str(),
            Some(expected.as_str())
        );
    }

    let header = VideoFrameHeader::new(
        u64::MAX,
        u64::MAX,
        1,
        WireVideoCodec::H264,
        FrameFlags::empty(),
        0,
    );
    let parsed = parse_video_header(&header.to_bytes().expect("header bytes"))
        .expect("parse maximum sequence header");
    let value = serde_json::to_value(parsed).expect("serialize video header");
    let expected = u64::MAX.to_string();
    assert_eq!(value["frame_seq"].as_str(), Some(expected.as_str()));
    assert_eq!(
        value["capture_timestamp_us"].as_str(),
        Some(expected.as_str())
    );
}

/// 验证 `Accept` 与 `AcceptWithPath` 的 Bulk 编解码及 WebRTC mux 往返一致，
/// 同时确认 Web 当前保持防御性兼容、不主动宣告 `FEAT_TRANSFER_RESOLVED_PATH`。
#[test]
fn file_transfer_accept_and_accept_with_path_roundtrip_and_capability_gate() {
    let tid = TransferId(Uuid::new_v4());
    let frames = [
        FileTransferFrame::Accept {
            transfer_id: tid,
            resume_offset: 65_536,
        },
        FileTransferFrame::AcceptWithPath {
            transfer_id: tid,
            resume_offset: 131_072,
            resolved_path: r"C:\Users\测试\Desktop\report 2026.pdf".to_owned(),
        },
    ];

    for (idx, frame) in frames.into_iter().enumerate() {
        let wire = encode_file_transfer_ctrl_frame(frame.clone()).expect("encode accept frame");
        let expected_bulk = BulkFrame::FileTransfer(frame);
        let decoded = decode_bulk_frame(&wire).expect("decode accept frame");
        assert_eq!(decoded, expected_bulk);

        let stream_id = 5 + (idx as u32) * 2;
        let muxed = encode_webrtc_bulk_mux(BulkChannelKind::FileTransfer, stream_id, &decoded)
            .expect("encode accept mux");
        let (kind, decoded_stream_id, decoded_muxed) =
            decode_webrtc_bulk_mux(&muxed).expect("decode accept mux");
        assert_eq!(kind, BulkChannelKind::FileTransfer);
        assert_eq!(decoded_stream_id, stream_id);
        assert_eq!(decoded_muxed, expected_bulk);
    }

    let cfg: WebConnectConfig = serde_json::from_str(
        r#"{"endpoint_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    )
    .expect("parse cfg");
    let ControlMessage::PeerCapabilitiesExt { feature_bits, .. } =
        cfg.build_peer_capabilities_ext()
    else {
        panic!("expected PeerCapabilitiesExt");
    };
    assert_eq!(feature_bits & FEAT_TRANSFER_RESOLVED_PATH, 0);
}

/// 覆盖 `sanitize_resolved_path` 的跨平台路径形态、空白裁剪、控制字符拦截与 UTF-8 字节上限。
#[test]
fn sanitize_resolved_path_handles_cross_platform_boundaries_and_control_chars() {
    for (raw, expected) in [
        (
            r"C:\Users\demo\Downloads\file.bin",
            Some(r"C:\Users\demo\Downloads\file.bin"),
        ),
        (
            r"\\server\share\dir\file.bin",
            Some(r"\\server\share\dir\file.bin"),
        ),
        (
            "/tmp/nndesk/upload.tar.gz",
            Some("/tmp/nndesk/upload.tar.gz"),
        ),
        (
            "/Users/测试/桌面/报告 2026.pdf",
            Some("/Users/测试/桌面/报告 2026.pdf"),
        ),
        ("  /tmp/trimmed.bin  ", Some("/tmp/trimmed.bin")),
        ("\t/tmp/a\n", Some("/tmp/a")),
        ("", None),
        ("   ", None),
        ("\t\n\r", None),
        ("/tmp/a\0b", None),
        ("/tmp/a\nb", None),
        ("/tmp/a\rb", None),
        ("/tmp/a\tb", None),
        ("/tmp/a\x7fb", None),
    ] {
        assert_eq!(sanitize_resolved_path(raw), expected, "raw={raw:?}");
    }

    // 长度上限按 UTF-8 字节数计算（MAX_APP_PATH_BYTES = 4096），避免多字节路径绕过约束。
    let exact_ascii = "a".repeat(MAX_APP_PATH_BYTES);
    let over_ascii = "a".repeat(MAX_APP_PATH_BYTES + 1);
    assert_eq!(
        sanitize_resolved_path(&exact_ascii),
        Some(exact_ascii.as_str())
    );
    assert_eq!(sanitize_resolved_path(&over_ascii), None);

    let exact_utf8 = "😀".repeat(MAX_APP_PATH_BYTES / 4);
    let over_utf8 = "😀".repeat(MAX_APP_PATH_BYTES / 4 + 1);
    assert_eq!(exact_utf8.len(), MAX_APP_PATH_BYTES);
    assert_eq!(
        sanitize_resolved_path(&exact_utf8),
        Some(exact_utf8.as_str())
    );
    assert_eq!(sanitize_resolved_path(&over_utf8), None);
}
