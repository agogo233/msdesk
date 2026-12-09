//! 纯 Rust RFC 9001 QUIC 加密提供者单元测试：官方向量、Multipath `path_id` 与截断防 panic。
//!
//! @author kongweiguang

use nndesk_web::quic_crypto::{
    TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256, provider,
};
use rustls::Side;
use rustls::crypto::cipher::{AeadKey, Iv};
use rustls::quic::{Keys, Version};

/// 验证纯 Rust `provider()` 包含全部 3 种携带 RFC 9001 QUIC 算法的 TLS 1.3 套件。
#[test]
fn provider_exposes_all_three_tls13_quic_suites() {
    let p = provider();
    assert_eq!(p.cipher_suites.len(), 3);
    for suite in &p.cipher_suites {
        let rustls::SupportedCipherSuite::Tls13(s) = suite else {
            panic!("expected TLS 1.3 suite");
        };
        assert!(
            s.quic.is_some(),
            "suite {:?} missing quic algorithm",
            s.common.suite
        );
    }
}

/// 验证 QUIC v2 Initial 包 AES-128-GCM 官方向量（含头部保护与包保护往返解密）。
#[test]
fn rfc9001_initial_v2_aes128_vector() {
    let icid = [0x83, 0x94, 0xc8, 0xf0, 0x3e, 0x51, 0x57, 0x08];
    let server = Keys::initial(
        Version::V2,
        &TLS13_AES_128_GCM_SHA256,
        TLS13_AES_128_GCM_SHA256.quic.expect("aes128 quic"),
        &icid,
        Side::Server,
    );
    let mut server_payload = [
        0x02, 0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x40, 0x5a, 0x02, 0x00, 0x00, 0x56, 0x03, 0x03,
        0xee, 0xfc, 0xe7, 0xf7, 0xb3, 0x7b, 0xa1, 0xd1, 0x63, 0x2e, 0x96, 0x67, 0x78, 0x25, 0xdd,
        0xf7, 0x39, 0x88, 0xcf, 0xc7, 0x98, 0x25, 0xdf, 0x56, 0x6d, 0xc5, 0x43, 0x0b, 0x9a, 0x04,
        0x5a, 0x12, 0x00, 0x13, 0x01, 0x00, 0x00, 0x2e, 0x00, 0x33, 0x00, 0x24, 0x00, 0x1d, 0x00,
        0x20, 0x9d, 0x3c, 0x94, 0x0d, 0x89, 0x69, 0x0b, 0x84, 0xd0, 0x8a, 0x60, 0x99, 0x3c, 0x14,
        0x4e, 0xca, 0x68, 0x4d, 0x10, 0x81, 0x28, 0x7c, 0x83, 0x4d, 0x53, 0x11, 0xbc, 0xf3, 0x2b,
        0xb9, 0xda, 0x1a, 0x00, 0x2b, 0x00, 0x02, 0x03, 0x04,
    ];
    let mut server_header = [
        0xd1, 0x6b, 0x33, 0x43, 0xcf, 0x00, 0x08, 0xf0, 0x67, 0xa5, 0x50, 0x2a, 0x42, 0x62, 0xb5,
        0x00, 0x40, 0x75, 0x00, 0x01,
    ];
    let orig_payload = server_payload;
    let tag = server
        .local
        .packet
        .encrypt_in_place(1, &server_header, &mut server_payload)
        .expect("encrypt initial");
    let (first, rest) = server_header.split_at_mut(1);
    let rest_len = rest.len();
    server
        .local
        .header
        .encrypt_in_place(
            &server_payload[2..18],
            &mut first[0],
            &mut rest[rest_len - 2..],
        )
        .expect("hp encrypt");
    let mut server_packet = server_header.to_vec();
    server_packet.extend(server_payload);
    server_packet.extend(tag.as_ref());

    let expected_server_packet = [
        0xdc, 0x6b, 0x33, 0x43, 0xcf, 0x00, 0x08, 0xf0, 0x67, 0xa5, 0x50, 0x2a, 0x42, 0x62, 0xb5,
        0x00, 0x40, 0x75, 0xd9, 0x2f, 0xaa, 0xf1, 0x6f, 0x05, 0xd8, 0xa4, 0x39, 0x8c, 0x47, 0x08,
        0x96, 0x98, 0xba, 0xee, 0xa2, 0x6b, 0x91, 0xeb, 0x76, 0x1d, 0x9b, 0x89, 0x23, 0x7b, 0xbf,
        0x87, 0x26, 0x30, 0x17, 0x91, 0x53, 0x58, 0x23, 0x00, 0x35, 0xf7, 0xfd, 0x39, 0x45, 0xd8,
        0x89, 0x65, 0xcf, 0x17, 0xf9, 0xaf, 0x6e, 0x16, 0x88, 0x6c, 0x61, 0xbf, 0xc7, 0x03, 0x10,
        0x6f, 0xba, 0xf3, 0xcb, 0x4c, 0xfa, 0x52, 0x38, 0x2d, 0xd1, 0x6a, 0x39, 0x3e, 0x42, 0x75,
        0x75, 0x07, 0x69, 0x80, 0x75, 0xb2, 0xc9, 0x84, 0xc7, 0x07, 0xf0, 0xa0, 0x81, 0x2d, 0x8c,
        0xd5, 0xa6, 0x88, 0x1e, 0xaf, 0x21, 0xce, 0xda, 0x98, 0xf4, 0xbd, 0x23, 0xf6, 0xfe, 0x1a,
        0x3e, 0x2c, 0x43, 0xed, 0xd9, 0xce, 0x7c, 0xa8, 0x4b, 0xed, 0x85, 0x21, 0xe2, 0xe1, 0x40,
    ];
    assert_eq!(server_packet.as_slice(), expected_server_packet.as_slice());

    let client = Keys::initial(
        Version::V2,
        &TLS13_AES_128_GCM_SHA256,
        TLS13_AES_128_GCM_SHA256.quic.expect("aes128 quic"),
        &icid,
        Side::Client,
    );
    let (hdr, body) = server_packet.split_at_mut(server_header.len());
    let (first, rest) = hdr.split_at_mut(1);
    let rlen = rest.len();
    client
        .remote
        .header
        .decrypt_in_place(&body[2..18], &mut first[0], &mut rest[rlen - 2..])
        .expect("hp decrypt");
    let plain = client
        .remote
        .packet
        .decrypt_in_place(1, hdr, body)
        .expect("decrypt initial");
    assert_eq!(plain, &orig_payload[..]);
}

/// 验证 RFC 9001 Appendix A.5 ChaCha20-Poly1305 短包头向量及 `counter == u32::MAX` 边界无 panic。
#[test]
fn rfc9001_chacha20_short_packet_and_max_counter() {
    let alg = TLS13_CHACHA20_POLY1305_SHA256.quic.expect("chacha quic");
    let hp_key = alg.header_protection_key(AeadKey::from([
        0x25, 0xa2, 0x82, 0xb9, 0xe8, 0x2f, 0x06, 0xf2, 0x1f, 0x48, 0x89, 0x17, 0xa4, 0xfc, 0x8f,
        0x1b, 0x73, 0x57, 0x36, 0x85, 0x60, 0x85, 0x97, 0xd0, 0xef, 0xcb, 0x07, 0x6b, 0x0a, 0xb7,
        0xa7, 0xa4,
    ]));
    let packet = alg.packet_key(
        AeadKey::from([
            0xc6, 0xd9, 0x8f, 0xf3, 0x44, 0x1c, 0x3f, 0xe1, 0xb2, 0x18, 0x20, 0x94, 0xf6, 0x9c,
            0xaa, 0x2e, 0xd4, 0xb7, 0x16, 0xb6, 0x54, 0x88, 0x96, 0x0a, 0x7a, 0x98, 0x49, 0x79,
            0xfb, 0x23, 0xe1, 0xc8,
        ]),
        Iv::new([
            0xe0, 0x45, 0x9b, 0x34, 0x74, 0xbd, 0xd0, 0xe4, 0x4a, 0x41, 0xc1, 0x44,
        ]),
    );
    const PN: u64 = 654360564;
    const PLAIN: &[u8] = &[0x42, 0x00, 0xbf, 0xf4, 0x01];
    const EXPECTED: &[u8] = &[
        0x4c, 0xfe, 0x41, 0x89, 0x65, 0x5e, 0x5c, 0xd5, 0x5c, 0x41, 0xf6, 0x90, 0x80, 0x57, 0x5d,
        0x79, 0x99, 0xc2, 0x5a, 0x5b, 0xfb,
    ];

    let mut buf = PLAIN.to_vec();
    let (header, payload) = buf.split_at_mut(4);
    let tag = packet
        .encrypt_in_place(PN, header, payload)
        .expect("chacha enc");
    buf.extend_from_slice(tag.as_ref());

    let (header, sample) = buf.split_at_mut(5);
    let (first, rest) = header.split_at_mut(1);
    hp_key
        .encrypt_in_place(&sample[..16], &mut first[0], rest)
        .expect("chacha hp enc");
    assert_eq!(buf.as_slice(), EXPECTED);

    let (header, sample) = buf.split_at_mut(5);
    let (first, rest) = header.split_at_mut(1);
    hp_key
        .decrypt_in_place(&sample[..16], &mut first[0], rest)
        .expect("chacha hp dec");
    let (header, payload_tag) = buf.split_at_mut(4);
    let plain = packet
        .decrypt_in_place(PN, header, payload_tag)
        .expect("chacha dec");
    assert_eq!(plain, &PLAIN[4..]);

    // 边界用例：采样前 4 字节为 u32::MAX 时绝不溢出 panic
    let max_sample = [0xffu8; 16];
    let mut first = 0x42u8;
    let mut pn = [0x01u8, 0x02, 0x03];
    hp_key
        .encrypt_in_place(&max_sample, &mut first, &mut pn)
        .expect("max counter enc");
    hp_key
        .decrypt_in_place(&max_sample, &mut first, &mut pn)
        .expect("max counter dec");
    assert_eq!(first, 0x42);
    assert_eq!(pn, [0x01, 0x02, 0x03]);
}

/// 验证 AES-256-GCM 单路径与 QUIC Multipath `path_id` 往返加解密及错路径拒解。
#[test]
fn aes256_gcm_and_multipath_roundtrip() {
    let alg = TLS13_AES_256_GCM_SHA384.quic.expect("aes256 quic");
    let key_bytes = [0x5au8; 32];
    let iv = Iv::new([0xa5u8; 12]);
    let pkt = alg.packet_key(AeadKey::from(key_bytes), iv);
    let hp = alg.header_protection_key(AeadKey::from(key_bytes));

    for path_id in [0u32, 1, 2, 0xaead] {
        let mut buf = b"nnDesk Web QUIC Multipath test payload".to_vec();
        let orig = buf.clone();
        let tag = pkt
            .encrypt_in_place_for_path(path_id, 42, b"quic-hdr", &mut buf)
            .expect("multipath enc");
        buf.extend_from_slice(tag.as_ref());

        // 错 path_id 必须拒绝解密
        let mut wrong = buf.clone();
        assert!(
            pkt.decrypt_in_place_for_path(path_id.wrapping_add(1), 42, b"quic-hdr", &mut wrong)
                .is_err()
        );

        let plain = pkt
            .decrypt_in_place_for_path(path_id, 42, b"quic-hdr", &mut buf)
            .expect("multipath dec");
        assert_eq!(plain, orig.as_slice());
    }

    let sample = [0x11u8; 16];
    let mut first = 0xc3u8;
    let mut pn = [0x12, 0x34, 0x56, 0x78];
    hp.encrypt_in_place(&sample, &mut first, &mut pn)
        .expect("aes256 hp enc");
    hp.decrypt_in_place(&sample, &mut first, &mut pn)
        .expect("aes256 hp dec");
    assert_eq!(first, 0xc3);
    assert_eq!(pn, [0x12, 0x34, 0x56, 0x78]);
}

/// 验证截断载荷安全返回 `DecryptError` 而不 panic。
#[test]
fn truncated_payload_returns_decrypt_error_without_panic() {
    let keys = Keys::initial(
        Version::V1,
        &TLS13_AES_128_GCM_SHA256,
        TLS13_AES_128_GCM_SHA256.quic.expect("aes128 quic"),
        &[1, 2, 3, 4, 5, 6, 7, 8],
        Side::Client,
    );
    let mut short = [1u8; 8];
    assert!(
        keys.remote
            .packet
            .decrypt_in_place(0, b"hdr", &mut short)
            .is_err()
    );
}
