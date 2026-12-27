//! 从真实 UDP 与健康端点验证双端口发现契约。
//!
//! @author kongweiguang

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use clap::Parser;
use nndesk_server::{
    RunningServer,
    config::{CliArgs, ServerConfig},
    stun::EmbeddedStun,
};
use tokio::{net::UdpSocket, time::timeout};

const REQUEST: [u8; 20] = [
    0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
];
const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// 回环临时端口使并行测试互相隔离。
fn config(ip: IpAddr) -> ServerConfig {
    let addr = SocketAddr::new(ip, 0);
    ServerConfig {
        stun_bind: addr,
        stun_alt_bind: addr,
        bind: addr,
        relay_bind: addr,
        disable_relay_quic: true,
        ..Default::default()
    }
}

/// 同一套接字发送和接收，检查响应来源以及事务标识，防止串包掩盖失败。
async fn probe(client: &UdpSocket, target: SocketAddr, request: &[u8]) -> Vec<u8> {
    client.send_to(request, target).await.unwrap();
    let mut buf = [0; 128];
    let (size, from) = timeout(Duration::from_secs(2), client.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(from, target);
    assert_eq!(&buf[..2], &[1, 1]);
    assert_eq!(&buf[4..20], &request[4..20]);
    assert_eq!(size, 20 + usize::from(u16::from_be_bytes([buf[2], buf[3]])));
    buf[..size].to_vec()
}

/// 使用独立的整型解码校验两种地址族与两种属性，含带填充的未知属性。
#[tokio::test]
async fn both_ports_return_both_address_attributes() {
    for ip in [LOCAL, IpAddr::V6(Ipv6Addr::LOCALHOST)] {
        let stun = EmbeddedStun::start(&config(ip)).await;
        let ports = stun.ports().unwrap();
        assert_ne!(ports[0], ports[1]);
        let client = UdpSocket::bind((ip, 0)).await.unwrap();
        let mut padded = REQUEST.to_vec();
        padded[3] = 8;
        padded.extend_from_slice(&[0x80, 0xfe, 0, 1, 31, 0, 0, 0]);
        for (port, request) in ports.into_iter().zip([REQUEST.as_slice(), &padded]) {
            let reply = probe(&client, (ip, port).into(), request).await;
            let (family, length) = if ip.is_ipv4() { (1, 8) } else { (2, 20) };
            assert_eq!(reply.len(), 20 + 2 * (length + 4));
            for (attr, kind) in reply[20..].chunks_exact(length + 4).zip([0x20, 1]) {
                assert_eq!(&attr[..6], &[0, kind, 0, length as u8, 0, family]);
                let xor = kind == 0x20;
                let port = u16::from_be_bytes(attr[6..8].try_into().unwrap())
                    ^ if xor { 0x2112 } else { 0 };
                let addr = if family == 1 {
                    let raw = u32::from_be_bytes(attr[8..].try_into().unwrap());
                    IpAddr::V4((raw ^ if xor { 0x2112_a442 } else { 0 }).into())
                } else {
                    let raw = u128::from_be_bytes(attr[8..].try_into().unwrap());
                    let mask = u128::from_be_bytes(REQUEST[4..].try_into().unwrap());
                    IpAddr::V6((raw ^ if xor { mask } else { 0 }).into())
                };
                assert_eq!(SocketAddr::new(addr, port), client.local_addr().unwrap());
            }
        }
        stun.shutdown().await;
    }
}

/// 坏包既不能获得响应，也不能让随后的合法请求失效。
#[tokio::test]
async fn malformed_and_oversize_packets_are_silently_dropped() {
    let stun = EmbeddedStun::start(&config(LOCAL)).await;
    let target = (LOCAL, stun.ports().unwrap()[0]).into();
    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let mut invalid = vec![REQUEST[..19].to_vec()];
    for (index, value) in [(0, 1), (4, 0), (3, 4)] {
        let mut packet = REQUEST.to_vec();
        packet[index] = value;
        invalid.push(packet);
    }
    let mut truncated = REQUEST.to_vec();
    truncated[3] = 4;
    truncated.extend_from_slice(&[0x80, 1, 0, 12]);
    invalid.push(truncated);
    let mut limit = REQUEST.to_vec();
    limit[2..4].copy_from_slice(&528u16.to_be_bytes());
    limit.extend_from_slice(&[0x80, 1, 2, 12]);
    limit.resize(548, 0);
    let mut oversize = limit.clone();
    oversize.resize(4096, 0);
    invalid.push(oversize);
    for packet in invalid {
        client.send_to(&packet, target).await.unwrap();
    }
    assert!(
        timeout(Duration::from_millis(150), client.recv_from(&mut [0; 128]))
            .await
            .is_err()
    );
    assert_eq!(probe(&client, target, &limit).await.len(), 44);
    stun.shutdown().await;
}

/// 跨端口的总突发量受同一额度限制，冷却后再次接受合法请求。
#[tokio::test]
async fn excess_burst_drops_then_refills() {
    const SENT: usize = 400;
    let stun = EmbeddedStun::start(&config(LOCAL)).await;
    let ports = stun.ports().unwrap();
    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    for index in 0..SENT {
        client
            .send_to(&REQUEST, (LOCAL, ports[index % 2]))
            .await
            .unwrap();
    }
    let mut received = 0;
    while timeout(Duration::from_millis(150), client.recv_from(&mut [0; 128]))
        .await
        .is_ok()
    {
        received += 1;
    }
    assert!((1..SENT).contains(&received), "received {received}");
    probe(&client, (LOCAL, ports[0]).into(), &REQUEST).await;
    stun.shutdown().await;
}

/// 第二次绑定失败也必须释放第一个套接字，允许随后在同一端口重启。
#[tokio::test]
async fn collision_degrades_and_shutdown_releases_both_sockets() {
    let mut cfg = config(LOCAL);
    let stun = EmbeddedStun::start(&cfg).await;
    let [primary, alt] = stun
        .ports()
        .unwrap()
        .map(|port| SocketAddr::new(LOCAL, port));
    timeout(Duration::from_secs(1), stun.shutdown())
        .await
        .unwrap();
    let occupied = UdpSocket::bind(alt).await.unwrap();
    cfg.stun_bind = primary;
    cfg.stun_alt_bind = alt;
    assert!(EmbeddedStun::start(&cfg).await.ports().is_none());
    let primary_again = UdpSocket::bind(primary).await.unwrap();
    drop((occupied, primary_again));
    let restarted = EmbeddedStun::start(&cfg).await;
    assert_eq!(restarted.ports(), Some([primary.port(), alt.port()]));
    restarted.shutdown().await;
}

/// 从 HTTP 读取发现结果并探测实际端口，验证仅显式禁用或端口占用时序列化为 null。
#[tokio::test]
async fn health_advertises_only_the_live_pair() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    for (disable_stun, disable_relay, collide) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(LOCAL);
        cfg.data_dir = dir.path().into();
        cfg.disable_embedded_stun = disable_stun;
        cfg.disable_embedded_relay = disable_relay;
        if collide {
            cfg.stun_alt_bind = client.local_addr().unwrap();
        }
        let server = RunningServer::start(cfg).await.unwrap();
        let response: serde_json::Value = http
            .get(format!("{}/api/v1/health", server.http_base_url()))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let ports = response.get("relay_stun_ports").unwrap();
        if disable_stun || collide {
            assert!(ports.is_null());
            assert!(response.get("nat_discovery").is_none());
        } else {
            let ports: [u16; 2] = serde_json::from_value(ports.clone()).unwrap();
            for port in ports {
                probe(&client, (LOCAL, port).into(), &REQUEST).await;
            }
            let discovery = response.get("nat_discovery").unwrap();
            assert_eq!(discovery["version"], 2);
            assert_eq!(discovery["stun_sites"][0]["id"], "embedded");
            assert_eq!(
                discovery["stun_sites"][0]["ports"],
                serde_json::json!(ports)
            );
        }
        server.shutdown().await.unwrap();
    }
}

/// 验证 TOML 与 CLI 合并顺序，以及启用、禁用和临时端口的校验边界。
#[test]
fn config_merges_and_validates_stun_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "stun_bind='127.0.0.1:3100'\nstun_alt_bind='127.0.0.1:3100'\ndisable_embedded_stun=true",
    )
    .unwrap();
    let parse = |args: &[&str]| {
        ServerConfig::from_cli(
            CliArgs::try_parse_from(
                ["server", "--config", path.to_str().unwrap()]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
            .unwrap(),
        )
    };
    assert!(parse(&[]).unwrap().disable_embedded_stun);
    assert!(parse(&["--disable-embedded-stun=false"]).is_err());
    let cfg = parse(&[
        "--disable-embedded-stun=false",
        "--stun-bind",
        "127.0.0.1:0",
        "--stun-alt-bind",
        "127.0.0.1:0",
    ])
    .unwrap();
    assert_eq!(cfg.stun_bind, cfg.stun_alt_bind);
    assert_eq!(cfg.stun_bind.port(), 0);
    assert!(
        parse(&["--disable-embedded-stun"])
            .unwrap()
            .disable_embedded_stun
    );
}

/// Basic 双端口模式无法处理任何 `CHANGE-REQUEST`，包括零标志，也须返回 420 并列出 `0x0003`。
#[tokio::test]
async fn basic_mode_returns_420_unknown_attribute_for_change_request() {
    let stun = EmbeddedStun::start(&config(LOCAL)).await;
    assert!(!stun.supports_rfc5780());
    let target = (LOCAL, stun.ports().unwrap()[0]).into();
    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();

    for flags in [0x00u8, 0x02u8, 0x04u8, 0x06u8] {
        let mut req = REQUEST.to_vec();
        req[2..4].copy_from_slice(&8u16.to_be_bytes());
        req.extend_from_slice(&[0x00, 0x03, 0x00, 0x04, 0, 0, 0, flags]);
        client.send_to(&req, target).await.unwrap();
        let mut buf = [0u8; 128];
        let (size, from) = timeout(Duration::from_secs(2), client.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, target);
        assert_eq!(&buf[0..2], &[0x01, 0x11], "应返回 Binding Error Response");
        assert_eq!(&buf[8..20], &REQUEST[8..20]);
        let body = &buf[20..size];
        assert_eq!(&body[0..2], &[0x00, 0x09], "应包含 ERROR-CODE");
        assert_eq!(&body[6..8], &[4, 20], "错误码应为 420");
        let err_len = usize::from(u16::from_be_bytes([body[2], body[3]]));
        let next = 4 + err_len.next_multiple_of(4);
        assert_eq!(
            &body[next..next + 2],
            &[0x00, 0x0a],
            "应包含 UNKNOWN-ATTRIBUTES"
        );
        assert_eq!(
            &body[next + 4..next + 6],
            &[0x00, 0x03],
            "应列出 CHANGE-REQUEST 0x0003"
        );
    }

    // 畸形 CHANGE-REQUEST（长度非 4）必须被丢弃。
    let mut malformed = REQUEST.to_vec();
    malformed[2..4].copy_from_slice(&12u16.to_be_bytes());
    malformed.extend_from_slice(&[0x00, 0x03, 0x00, 0x08, 0, 0, 0, 0, 0, 0, 0, 0]);
    client.send_to(&malformed, target).await.unwrap();
    assert!(
        timeout(
            Duration::from_millis(120),
            client.recv_from(&mut [0u8; 128])
        )
        .await
        .is_err()
    );
    stun.shutdown().await;
}

/// 构造任意属性组合，保留真实 STUN 长度与对齐以验证解析边界。
fn binding_request_with_attributes(attributes: &[(u16, &[u8])]) -> Vec<u8> {
    let mut request = REQUEST.to_vec();
    for (kind, value) in attributes {
        request.extend_from_slice(&kind.to_be_bytes());
        request.extend_from_slice(&(value.len() as u16).to_be_bytes());
        request.extend_from_slice(value);
        request.resize(
            request.len() + (value.len().next_multiple_of(4) - value.len()),
            0,
        );
    }
    let body_len = (request.len() - 20) as u16;
    request[2..4].copy_from_slice(&body_len.to_be_bytes());
    request
}

/// 校验错误来源、事务、错误原因及未知属性的长度与对齐，返回解码后的属性类型。
async fn probe_binding_error(
    client: &UdpSocket,
    target: SocketAddr,
    attributes: &[(u16, &[u8])],
    number: u8,
) -> Vec<u16> {
    let request = binding_request_with_attributes(attributes);
    client.send_to(&request, target).await.unwrap();
    let mut buf = [0u8; 128];
    let (size, from) = timeout(Duration::from_secs(2), client.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(from, target);
    assert_eq!(&buf[..2], &[1, 0x11]);
    assert_eq!(&buf[4..20], &REQUEST[4..20]);
    assert_eq!(size, 20 + usize::from(u16::from_be_bytes([buf[2], buf[3]])));
    assert_eq!(&buf[20..22], &[0, 9]);
    let error_len = usize::from(u16::from_be_bytes([buf[22], buf[23]]));
    assert_eq!(&buf[24..28], &[0, 0, 4, number]);
    let reason = if number == 0 {
        "Bad Request"
    } else {
        "Unknown Attribute"
    };
    assert_eq!(&buf[28..24 + error_len], reason.as_bytes());
    let next = 24 + error_len.next_multiple_of(4);
    if number == 0 {
        assert_eq!(size, next);
        return Vec::new();
    }
    assert_eq!(&buf[next..next + 2], &[0, 0x0a]);
    let len = usize::from(u16::from_be_bytes([buf[next + 2], buf[next + 3]]));
    assert!(len.is_multiple_of(2));
    assert_eq!(size, next + 4 + len.next_multiple_of(4));
    assert!(buf[next + 4 + len..size].iter().all(|&byte| byte == 0));
    let mut unknown: Vec<u16> = buf[next + 4..next + 4 + len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|value| u16::from_be_bytes(*value))
        .collect();
    unknown.sort_unstable();
    unknown
}

/// 同一组线缆断言适用于两种模式，确保错误优先级和上限不会因套接字拓扑分叉。
async fn assert_required_attribute_errors(stun: &EmbeddedStun, quad: bool) {
    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let target = SocketAddr::new(LOCAL, stun.ports().expect("STUN 应已启动")[0]);
    let response_port: &[u8] = &[0x0d, 0x96];
    let padding: &[u8] = &[0, 0, 0];
    let change: &[u8] = &[0, 0, 0, 6];
    assert_eq!(
        probe_binding_error(&client, target, &[(0x0027, response_port)], 20).await,
        [0x0027]
    );
    assert_eq!(
        probe_binding_error(
            &client,
            target,
            &[(0x002a, &[]), (0x002a, &[]), (0x00ff, &[])],
            20
        )
        .await,
        [0x002a, 0x00ff]
    );
    assert_eq!(
        probe_binding_error(&client, target, &[(0x0006, &[]), (0x0008, &[])], 20).await,
        [0x0006, 0x0008]
    );
    for attributes in [
        [(0x0026, padding), (0x0027, response_port)],
        [(0x0027, response_port), (0x0026, padding)],
    ] {
        assert!(
            probe_binding_error(&client, target, &attributes, 0)
                .await
                .is_empty()
        );
    }
    let expected: &[u16] = if quad {
        &[0x0027, 0x002a]
    } else {
        &[0x0003, 0x0027, 0x002a]
    };
    assert_eq!(
        probe_binding_error(
            &client,
            target,
            &[(0x0003, change), (0x002a, &[]), (0x0027, response_port)],
            20
        )
        .await,
        expected
    );

    let optional =
        binding_request_with_attributes(&[(0x8028, &[0; 4]), (0x8022, b"ok"), (0x80ff, &[1])]);
    probe(&client, target, &optional).await;
    assert_eq!(
        probe_binding_error(&client, target, &[(0x80ff, &[]), (0x002a, &[])], 20).await,
        [0x002a]
    );

    let mut many: Vec<(u16, &[u8])> = (0x0030..0x003b).map(|kind| (kind, &[][..])).collect();
    many.extend_from_slice(&[(0x0027, response_port), (0x0003, change)]);
    let unknown = probe_binding_error(&client, target, &many, 20).await;
    assert_eq!(unknown.len(), 8);
    assert!(unknown.contains(&0x0027));
    assert_eq!(unknown.contains(&0x0003), !quad);
    many.push((0x0026, padding));
    assert!(
        probe_binding_error(&client, target, &many, 0)
            .await
            .is_empty()
    );
}

/// 两种模式都必须识别不支持的强制属性；四套接字环境不可用时仍执行 Basic 断言。
#[tokio::test]
async fn unsupported_required_attributes_return_stun_errors() {
    let basic = EmbeddedStun::start(&config(LOCAL)).await;
    assert_required_attribute_errors(&basic, false).await;
    basic.shutdown().await;

    let alt_ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    match UdpSocket::bind((alt_ip, 0)).await {
        Ok(socket) => drop(socket),
        Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => return,
        Err(error) => panic!("备用回环 IP 探测失败：{error}"),
    }
    let mut cfg = config(LOCAL);
    cfg.stun_alt_ip = Some(alt_ip);
    let quad = EmbeddedStun::start(&cfg).await;
    assert!(
        quad.supports_rfc5780(),
        "备用 IP 可绑定时四套接字应正常启动"
    );
    assert_required_attribute_errors(&quad, true).await;
    quad.shutdown().await;
}

/// 若环境提供 `127.0.0.1` 与 `127.0.0.2` 两个单播回环地址，完整验证 4-socket RFC 5780
/// 的 `OTHER-ADDRESS`、`RESPONSE-ORIGIN`、`CHANGE-REQUEST` 与 `PADDING (0x0026)`。
#[tokio::test]
async fn full_rfc5780_quad_socket_handles_change_request_and_padding() {
    let alt_ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    if UdpSocket::bind(SocketAddr::new(alt_ip, 0)).await.is_err() {
        return;
    }
    let mut cfg = config(LOCAL);
    cfg.stun_alt_ip = Some(alt_ip);
    let stun = EmbeddedStun::start(&cfg).await;
    let ports = stun
        .ports()
        .expect("127.0.0.2 可绑定时，RFC 5780 四套接字启动不应失败");
    assert!(stun.supports_rfc5780());
    assert_ne!(ports[0], ports[1]);

    let client = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let target_a1 = SocketAddr::new(LOCAL, ports[0]);
    let target_a2 = SocketAddr::new(LOCAL, ports[1]);
    let target_b1 = SocketAddr::new(alt_ip, ports[0]);
    let target_b2 = SocketAddr::new(alt_ip, ports[1]);

    let parse_attr_addr = |packet: &[u8], kind: u16| -> Option<SocketAddr> {
        let mut off = 20;
        while off + 4 <= packet.len() {
            let t = u16::from_be_bytes([packet[off], packet[off + 1]]);
            let l = usize::from(u16::from_be_bytes([packet[off + 2], packet[off + 3]]));
            let v = &packet[off + 4..off + 4 + l];
            if t == kind && l == 8 && v[1] == 1 {
                let port = u16::from_be_bytes([v[2], v[3]]);
                let ip = Ipv4Addr::new(v[4], v[5], v[6], v[7]);
                return Some(SocketAddr::from((ip, port)));
            }
            off += 4 + l.next_multiple_of(4);
        }
        None
    };

    for (flags, expected_origin, pad_len, expected_pad_len) in [
        (0x00u8, target_a1, 600usize, 600usize),
        (0x02u8, target_a2, 600, 600),
        (0x04u8, target_b1, 600, 600),
        (0x06u8, target_b2, 600, 600),
        (0x00u8, target_a1, 0, 0),
        (0x00u8, target_a1, 1, 1),
        (0x00u8, target_a1, 3, 3),
        (0x00u8, target_a1, 1468, 1428),
    ] {
        let mut req = REQUEST.to_vec();
        req.extend_from_slice(&[0x00, 0x03, 0x00, 0x04, 0, 0, 0, flags]);
        // 覆盖大包、未对齐和 1500 字节请求，验证响应填充及长度上限。
        req.extend_from_slice(&[0x00, 0x26]);
        req.extend_from_slice(&(pad_len as u16).to_be_bytes());
        req.resize(req.len() + pad_len.next_multiple_of(4), 0x5A);
        let body_len = (req.len() - 20) as u16;
        req[2..4].copy_from_slice(&body_len.to_be_bytes());
        client.send_to(&req, target_a1).await.unwrap();
        let mut buf = [0u8; 1501];
        let (size, from) = timeout(Duration::from_secs(2), client.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, expected_origin);
        assert_eq!(&buf[0..2], &[0x01, 0x01]);
        assert_eq!(&buf[8..20], &REQUEST[8..20]);
        assert_eq!(size, 20 + usize::from(u16::from_be_bytes([buf[2], buf[3]])));
        assert!(size <= 1500);
        assert_eq!(parse_attr_addr(&buf[..size], 0x802b), Some(expected_origin));
        assert_eq!(parse_attr_addr(&buf[..size], 0x802c), Some(target_b2));

        let mut offset = 20;
        let mut padding = None;
        while offset < size {
            assert!(offset + 4 <= size);
            let kind = u16::from_be_bytes([buf[offset], buf[offset + 1]]);
            let len = usize::from(u16::from_be_bytes([buf[offset + 2], buf[offset + 3]]));
            let end = offset + 4 + len.next_multiple_of(4);
            assert!(end <= size);
            if kind == 0x0026 {
                assert!(padding.is_none());
                padding = Some((len, &buf[offset + 4..end]));
            }
            offset = end;
        }
        let (len, value_and_alignment) = padding.expect("响应必须包含 PADDING");
        assert_eq!(len, expected_pad_len);
        assert!(value_and_alignment.iter().all(|&byte| byte == 0));
    }
    stun.shutdown().await;
}
