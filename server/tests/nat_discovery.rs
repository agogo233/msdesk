//! P2P / NAT 发现契约 v2 集成回归：旧健康字段兼容、显式对外 UDP 通告、额外 STUN 站点与 STUN/Relay 解耦。
//!
//! @author kongweiguang

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use clap::Parser;
use nndesk_server::{
    RunningServer,
    config::{CliArgs, ServerConfig, StunSiteConfig},
    security::PasswordHashParams,
};
use reqwest::Client;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::UdpSocket, time::timeout};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const STUN_REQUEST: [u8; 20] = [
    0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
];

/// 使用最小合法 Argon2id 参数保持完整启动路径同时缩短测试耗时。
fn fast_params() -> PasswordHashParams {
    PasswordHashParams {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    }
}

/// 初始化 rustls ring 后端并构造禁用系统代理的本地 HTTP 客户端。
fn http_client() -> Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().build().unwrap()
}

/// 使用回环临时端口构造基线配置，避免并行测试端口冲突。
fn base_config(dir: &TempDir) -> ServerConfig {
    let loopback = SocketAddr::from(([127, 0, 0, 1], 0));
    ServerConfig {
        bind: loopback,
        data_dir: dir.path().to_path_buf(),
        relay_bind: loopback,
        relay_quic_bind: loopback,
        stun_bind: loopback,
        stun_alt_bind: loopback,
        public_relay_url: Some("https://relay.example.com".to_owned()),
        ..ServerConfig::default()
    }
}

/// 向 STUN 端口发送 Binding 请求并校验基础响应格式。
async fn probe_stun(client: &UdpSocket, port: u16) {
    let target = SocketAddr::new(LOCAL, port);
    client.send_to(&STUN_REQUEST, target).await.unwrap();
    let mut buf = [0; 128];
    let (size, from) = timeout(Duration::from_secs(2), client.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(from, target);
    assert_eq!(&buf[..2], &[1, 1]);
    assert_eq!(&buf[4..20], &STUN_REQUEST[4..20]);
    assert_eq!(size, 44);
}

/// 默认配置下旧字段保持原值，同时输出 nat_discovery v2 的内置 STUN 与 QAD。
#[tokio::test]
async fn default_health_keeps_legacy_fields_and_adds_nat_discovery_v2()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server =
        RunningServer::start_with_password_params(base_config(&dir), fast_params()).await?;
    let quic_port = server
        .relay_quic_addr()
        .ok_or("启用 QAD 时应绑定 UDP")?
        .port();
    let client = http_client();

    let health: Value = client
        .get(format!("{}/api/v1/health", server.http_base_url()))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    // 1) 旧客户端依赖的全部字段保持既有语义与类型。
    assert_eq!(health["status"], "ok");
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(health["relay_url"], "https://relay.example.com");
    assert_eq!(health["embedded_relay_enabled"], true);
    assert_eq!(health["relay_quic_port"], u64::from(quic_port));
    assert_eq!(health["registration_mode"], "open");
    assert!(
        health["relay_quic_cert_pem"]
            .as_str()
            .is_some_and(|pem| pem.contains("BEGIN CERTIFICATE"))
    );
    let bound_stun: [u16; 2] = serde_json::from_value(health["relay_stun_ports"].clone())?;
    assert_ne!(bound_stun[0], bound_stun[1]);

    // 2) nat_discovery v2 显式关联 STUN 观测点与 QAD 主机/端口。
    let discovery = &health["nat_discovery"];
    assert_eq!(discovery["version"], 2);
    assert_eq!(
        discovery["stun_sites"],
        json!([{
            "id": "embedded",
            "host": "relay.example.com",
            "ports": bound_stun,
            "supports_rfc5780": false
        }])
    );
    assert_eq!(
        discovery["qad"],
        json!([{
            "relay_url": "https://relay.example.com",
            "host": "relay.example.com",
            "port": quic_port
        }])
    );
    server.shutdown().await?;
    Ok(())
}

/// 显式对外主机/端口只覆盖 nat_discovery，旧绑定端口字段保持不变，并可同时通告额外 STUN 站点。
#[tokio::test]
async fn explicit_public_advertisement_and_extra_stun_sites_override_nat_discovery()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.public_stun_host = Some("stun.public.example".to_owned());
    config.public_stun_ports = Some([13478, 13479]);
    config.public_relay_quic_host = Some("qad.public.example".to_owned());
    config.public_relay_quic_port = Some(12442);
    config.extra_stun_sites = vec![StunSiteConfig {
        id: "cn-b".to_owned(),
        host: "stun-b.example.com".to_owned(),
        ports: [3478, 3479],
        supports_rfc5780: true,
    }];
    let server = RunningServer::start_with_password_params(config, fast_params()).await?;
    let bound_quic = server
        .relay_quic_addr()
        .ok_or("启用 QAD 时应绑定 UDP")?
        .port();
    let client = http_client();

    let health: Value = client
        .get(format!("{}/api/v1/health", server.http_base_url()))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let bound_stun: [u16; 2] = serde_json::from_value(health["relay_stun_ports"].clone())?;
    assert_eq!(health["relay_quic_port"], u64::from(bound_quic));
    assert_ne!(bound_stun, [13478, 13479]);
    assert_eq!(
        health["nat_discovery"],
        json!({
            "version": 2,
            "stun_sites": [
                {
                    "id": "embedded",
                    "host": "stun.public.example",
                    "ports": [13478, 13479],
                    "supports_rfc5780": false
                },
                {
                    "id": "cn-b",
                    "host": "stun-b.example.com",
                    "ports": [3478, 3479],
                    "supports_rfc5780": true
                }
            ],
            "qad": [{
                "relay_url": "https://relay.example.com",
                "host": "qad.public.example",
                "port": 12442
            }]
        })
    );
    server.shutdown().await?;
    Ok(())
}

/// 四套接字只有在数值主机和端口与实际绑定一致时才能通告 RFC 5780；域名的可达性由部署方保证。
#[tokio::test]
async fn rfc5780_advertisement_requires_direct_public_endpoints()
-> Result<(), Box<dyn std::error::Error>> {
    let alt_ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    // macOS 未配置备用回环地址时跳过实际套接字流程；其他错误必须暴露。
    match UdpSocket::bind((alt_ip, 0)).await {
        Ok(socket) => drop(socket),
        Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let client = http_client();
    for (public_host, matching_ports, relay_url, expected) in [
        (None, None, "https://relay.example.com", true),
        (
            Some("127.0.0.1"),
            Some(true),
            "https://relay.example.com",
            true,
        ),
        (
            Some("stun.example.com"),
            Some(true),
            "https://relay.example.com",
            true,
        ),
        (None, Some(false), "https://relay.example.com", false),
        (
            Some("203.0.113.1"),
            Some(true),
            "https://relay.example.com",
            false,
        ),
        (Some("[::1]"), None, "https://relay.example.com", false),
        (None, None, "https://203.0.113.1", false),
        (None, None, "https://127.0.0.1", true),
    ] {
        let dir = TempDir::new()?;
        // 同时预留四个端口直到启动前，确保显式通告的匹配端口确实可绑定。
        let a1 = UdpSocket::bind((LOCAL, 0)).await?;
        let a2 = UdpSocket::bind((LOCAL, 0)).await?;
        let ports = [a1.local_addr()?.port(), a2.local_addr()?.port()];
        let b1 = UdpSocket::bind((alt_ip, ports[0])).await?;
        let b2 = UdpSocket::bind((alt_ip, ports[1])).await?;
        let mut config = base_config(&dir);
        config.stun_bind = SocketAddr::new(LOCAL, ports[0]);
        config.stun_alt_bind = SocketAddr::new(LOCAL, ports[1]);
        config.stun_alt_ip = Some(alt_ip);
        config.disable_embedded_relay = true;
        config.disable_relay_quic = true;
        config.public_relay_url = Some(relay_url.to_owned());
        config.public_stun_host = public_host.map(str::to_owned);
        config.public_stun_ports =
            matching_ports.map(|matches| if matches { ports } else { [ports[1], ports[0]] });
        drop((a1, a2, b1, b2));

        let server = RunningServer::start_with_password_params(config, fast_params()).await?;
        let health: Value = client
            .get(format!("{}/api/v1/health", server.http_base_url()))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(health["relay_stun_ports"], json!(ports));
        assert_eq!(
            health["nat_discovery"]["stun_sites"][0]["supports_rfc5780"], expected,
            "public_host={public_host:?}, matching_ports={matching_ports:?}, relay_url={relay_url}"
        );
        server.shutdown().await?;
    }
    Ok(())
}

/// 禁用内置 Relay 时 STUN 仍独立运行并响应真实 UDP 探测，nat_discovery 仍发布 STUN 站点而非 QAD。
#[tokio::test]
async fn disable_embedded_relay_keeps_stun_active_and_advertised()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    config.disable_embedded_relay = true;
    config.disable_relay_quic = true;
    config.public_relay_url = Some("https://external-relay.example".to_owned());
    let server = RunningServer::start_with_password_params(config, fast_params()).await?;
    assert!(!server.embedded_relay_enabled());
    assert!(server.relay_addr().is_none());
    assert!(server.relay_quic_addr().is_none());

    let client = http_client();
    let health: Value = client
        .get(format!("{}/api/v1/health", server.http_base_url()))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(health["relay_url"], "https://external-relay.example");
    assert_eq!(health["embedded_relay_enabled"], false);
    assert!(health["relay_quic_port"].is_null());
    let ports: [u16; 2] = serde_json::from_value(health["relay_stun_ports"].clone())?;
    assert_eq!(
        health["nat_discovery"],
        json!({
            "version": 2,
            "stun_sites": [{
                "id": "embedded",
                "host": "external-relay.example",
                "ports": ports,
                "supports_rfc5780": false
            }],
            "qad": []
        })
    );

    // 实际探测两个端口确认 Relay 禁用并未连带关闭 STUN 套接字。
    let udp = UdpSocket::bind((LOCAL, 0)).await?;
    for port in ports {
        probe_stun(&udp, port).await;
    }
    server.shutdown().await?;
    Ok(())
}

/// 容器通配监听（`0.0.0.0`）+ 未配置公网 URL 时，非回环 Host 会推导出未被自签证书 SAN 覆盖的
/// QAD 主机，健康接口必须降级省略错配 QAD 材料，同时不影响回环 Host 的正常下发。
#[tokio::test]
async fn wildcard_bind_degrades_qad_for_undercovered_host_but_keeps_loopback()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let mut config = base_config(&dir);
    let wildcard = SocketAddr::from(([0, 0, 0, 0], 0));
    config.bind = SocketAddr::from(([127, 0, 0, 1], 0));
    config.relay_bind = wildcard;
    config.relay_quic_bind = wildcard;
    config.public_relay_url = None;
    config.public_relay_quic_host = None;
    let server = RunningServer::start_with_password_params(config, fast_params()).await?;
    let bound_quic_port = server
        .relay_quic_addr()
        .ok_or("启用 QAD 时应绑定 UDP")?
        .port();
    let client = http_client();

    // 非回环 Host 推导出的 QAD 主机不在自签 SAN 中：绝不返回必然校验失败的通告。
    for host in ["192.168.1.100:18080", "nndesk.lan:18080"] {
        let health: Value = client
            .get(format!("{}/api/v1/health", server.http_base_url()))
            .header("host", host)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(health["status"], "ok");
        assert_eq!(health["relay_url"], format!("http://{host}/relay"));
        assert!(
            health["relay_quic_port"].is_null(),
            "SAN 未覆盖时必须省略旧版 relay_quic_port"
        );
        assert!(
            health["relay_quic_cert_pem"].is_null(),
            "SAN 未覆盖时必须省略旧版 relay_quic_cert_pem"
        );
        assert_eq!(
            health["nat_discovery"]["qad"],
            json!([]),
            "SAN 未覆盖时必须省略 nat_discovery.qad 条目"
        );
    }

    // 回环 Host 映射到证书既有回环 SAN，继续完整下发 QAD 与旧字段。
    let loopback_host = format!("127.0.0.1:{}", server.http_addr().port());
    let healthy: Value = client
        .get(format!("{}/api/v1/health", server.http_base_url()))
        .header("host", &loopback_host)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(
        healthy["relay_url"],
        format!("http://{loopback_host}/relay")
    );
    assert_eq!(healthy["relay_quic_port"], u64::from(bound_quic_port));
    assert!(
        healthy["relay_quic_cert_pem"]
            .as_str()
            .is_some_and(|pem| pem.contains("BEGIN CERTIFICATE"))
    );
    assert_eq!(
        healthy["nat_discovery"]["qad"],
        json!([{
            "relay_url": format!("http://{loopback_host}/relay"),
            "host": "127.0.0.1",
            "port": bound_quic_port
        }])
    );
    server.shutdown().await?;
    Ok(())
}

/// 显式配置 `--public-relay-url` 或 `--public-relay-quic-host` 后，自签证书 SAN 覆盖对外主机，
/// 即使通配监听且通过非回环 Host 访问也应完整下发 QAD。
#[tokio::test]
async fn explicit_public_relay_anchor_restores_full_qad_advertisement()
-> Result<(), Box<dyn std::error::Error>> {
    let client = http_client();
    let wildcard = SocketAddr::from(([0, 0, 0, 0], 0));

    // 场景 A：仅显式配置 `--public-relay-url`，证书 SAN 覆盖中继 URL 主机。
    let dir_url = TempDir::new()?;
    let mut url_config = base_config(&dir_url);
    url_config.bind = SocketAddr::from(([127, 0, 0, 1], 0));
    url_config.relay_bind = wildcard;
    url_config.relay_quic_bind = wildcard;
    url_config.public_relay_url = Some("https://relay.example.com".to_owned());
    url_config.public_relay_quic_host = None;
    let server_url = RunningServer::start_with_password_params(url_config, fast_params()).await?;
    let url_quic_port = server_url
        .relay_quic_addr()
        .ok_or("启用 QAD 时应绑定 UDP")?
        .port();
    let health_url: Value = client
        .get(format!("{}/api/v1/health", server_url.http_base_url()))
        .header("host", "192.168.1.100:18080")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(health_url["relay_url"], "https://relay.example.com");
    assert_eq!(health_url["relay_quic_port"], u64::from(url_quic_port));
    assert!(health_url["relay_quic_cert_pem"].is_string());
    assert_eq!(
        health_url["nat_discovery"]["qad"],
        json!([{
            "relay_url": "https://relay.example.com",
            "host": "relay.example.com",
            "port": url_quic_port
        }])
    );
    server_url.shutdown().await?;

    // 场景 B：仅显式配置 `--public-relay-quic-host`，证书 SAN 覆盖独立 QAD 主机。
    let dir_qad = TempDir::new()?;
    let mut qad_config = base_config(&dir_qad);
    qad_config.bind = SocketAddr::from(([127, 0, 0, 1], 0));
    qad_config.relay_bind = wildcard;
    qad_config.relay_quic_bind = wildcard;
    qad_config.public_relay_url = None;
    qad_config.public_relay_quic_host = Some("qad.public.example".to_owned());
    let server_qad = RunningServer::start_with_password_params(qad_config, fast_params()).await?;
    let qad_port = server_qad
        .relay_quic_addr()
        .ok_or("启用 QAD 时应绑定 UDP")?
        .port();
    let health_qad: Value = client
        .get(format!("{}/api/v1/health", server_qad.http_base_url()))
        .header("host", "192.168.1.100:18080")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(health_qad["relay_url"], "http://192.168.1.100:18080/relay");
    assert_eq!(health_qad["relay_quic_port"], u64::from(qad_port));
    assert!(health_qad["relay_quic_cert_pem"].is_string());
    assert_eq!(
        health_qad["nat_discovery"]["qad"],
        json!([{
            "relay_url": "http://192.168.1.100:18080/relay",
            "host": "qad.public.example",
            "port": qad_port
        }])
    );
    server_qad.shutdown().await?;
    Ok(())
}

/// 校验 TOML/CLI 对外通告字段合并优先级、额外站点解析及非法值提供配置期拒绝。
#[test]
fn config_merges_public_advertisement_and_extra_sites() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let path = dir.path().join("server.toml");
    std::fs::write(
        &path,
        r#"
public_stun_host = "stun.toml.example"
public_stun_ports = [13478, 13479]
public_relay_quic_host = "qad.toml.example"
public_relay_quic_port = 12442

[[extra_stun_sites]]
id = "cn-b"
host = "stun-b.example.com"
ports = [3478, 3479]
supports_rfc5780 = true
"#,
    )?;
    let parse = |args: &[&str]| {
        let cli = CliArgs::try_parse_from(
            ["server", "--config", path.to_str().unwrap()]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        ServerConfig::from_cli(cli)
    };
    let from_file = parse(&[])?;
    assert_eq!(
        from_file.public_stun_host.as_deref(),
        Some("stun.toml.example")
    );
    assert_eq!(from_file.public_stun_ports, Some([13478, 13479]));
    assert_eq!(
        from_file.public_relay_quic_host.as_deref(),
        Some("qad.toml.example")
    );
    assert_eq!(from_file.public_relay_quic_port, Some(12442));
    assert_eq!(from_file.extra_stun_sites.len(), 1);
    assert_eq!(from_file.extra_stun_sites[0].id, "cn-b");
    assert!(from_file.extra_stun_sites[0].supports_rfc5780);

    let from_cli = parse(&[
        "--public-stun-host",
        "stun.cli.example",
        "--public-stun-ports",
        "23478,23479",
        "--public-relay-quic-host",
        "qad.cli.example",
        "--public-relay-quic-port",
        "14442",
        "--extra-stun-site",
        "cn-c=stun-c.example.com:3478,3479",
    ])?;
    assert_eq!(
        from_cli.public_stun_host.as_deref(),
        Some("stun.cli.example")
    );
    assert_eq!(from_cli.public_stun_ports, Some([23478, 23479]));
    assert_eq!(
        from_cli.public_relay_quic_host.as_deref(),
        Some("qad.cli.example")
    );
    assert_eq!(from_cli.public_relay_quic_port, Some(14442));
    assert_eq!(from_cli.extra_stun_sites.len(), 1);
    assert_eq!(from_cli.extra_stun_sites[0].id, "cn-c");
    assert_eq!(from_cli.extra_stun_sites[0].host, "stun-c.example.com");
    assert_eq!(from_cli.extra_stun_sites[0].ports, [3478, 3479]);
    assert!(!from_cli.extra_stun_sites[0].supports_rfc5780);

    // 非法端口数量、重复端口、保留站点 id 与非法规格必须在启动前拒绝。
    assert!(parse(&["--public-stun-ports", "3478"]).is_err());
    assert!(parse(&["--public-stun-ports", "3478,3478"]).is_err());
    assert!(parse(&["--extra-stun-site", "embedded=stun.example.com:3478,3479"]).is_err());
    assert!(
        parse(&[
            "--extra-stun-site",
            "cn-c=stun-c.example.com:3478,3479",
            "--extra-stun-site",
            "cn-c=stun-d.example.com:3478,3479",
        ])
        .is_err()
    );
    assert!(parse(&["--extra-stun-site", "cn-c=bad"]).is_err());
    assert!(parse(&["--public-relay-quic-port", "0"]).is_err());
    Ok(())
}

/// 对外通告主机必须在配置期拒绝端口、未指定地址与非法方括号，同时原样接受裸 IPv6。
#[test]
fn config_rejects_unusable_advertised_hosts() -> Result<(), Box<dyn std::error::Error>> {
    let parse = |args: &[&str]| {
        let cli =
            CliArgs::try_parse_from(["server"].into_iter().chain(args.iter().copied())).unwrap();
        ServerConfig::from_cli(cli)
    };

    // 端口属于独立字段，通配地址与残方括号都无法被客户端直连。
    for host in [
        "stun.example.com:3478",
        "127.0.0.1:3478",
        "[::1]:3478",
        "0.0.0.0",
        "::",
        "[::]",
    ] {
        assert!(
            parse(&["--public-stun-host", host]).is_err(),
            "public_stun_host 应拒绝 `{host}`"
        );
        assert!(
            parse(&["--public-relay-quic-host", host]).is_err(),
            "public_relay_quic_host 应拒绝 `{host}`"
        );
        let spec = format!("cn={host}:3478,3479");
        assert!(
            parse(&["--extra-stun-site", &spec]).is_err(),
            "extra_stun_sites.host 应拒绝 `{host}`"
        );
    }

    // 域名、IPv4 与裸 IPv6（可带方括号书写）保持可用，并归一化为不带方括号的裸主机。
    for (raw, expected) in [
        ("stun.example.com", "stun.example.com"),
        ("127.0.0.1", "127.0.0.1"),
        ("2001:db8::1", "2001:db8::1"),
        ("[2001:db8::1]", "2001:db8::1"),
    ] {
        assert_eq!(
            parse(&["--public-stun-host", raw])?
                .public_stun_host
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            parse(&["--public-relay-quic-host", raw])?
                .public_relay_quic_host
                .as_deref(),
            Some(expected)
        );
    }
    let ipv6_site = parse(&["--extra-stun-site", "cn=[2001:db8::1]:3478,3479"])?;
    assert_eq!(ipv6_site.extra_stun_sites[0].host, "2001:db8::1");
    Ok(())
}

/// 双端口 STUN 的绑定对必须能被单个对外主机同时通告，否则在启动前拒绝。
#[test]
fn config_rejects_incompatible_stun_bind_pairs() -> Result<(), Box<dyn std::error::Error>> {
    let parse = |args: &[&str]| {
        let cli =
            CliArgs::try_parse_from(["server"].into_iter().chain(args.iter().copied())).unwrap();
        ServerConfig::from_cli(cli)
    };

    // 固定端口相同会让运行期双端口观测失效；不同具体 IP 无法由一个主机名同时通告。
    for (primary, alt) in [
        ("0.0.0.0:3478", "0.0.0.0:3478"),
        ("127.0.0.1:3478", "127.0.0.2:3478"),
        ("127.0.0.1:3478", "127.0.0.2:3479"),
        ("[::1]:3478", "127.0.0.1:3479"),
    ] {
        assert!(
            parse(&["--stun-bind", primary, "--stun-alt-bind", alt]).is_err(),
            "{primary} / {alt} 应在启动前被拒绝"
        );
    }

    // 通配地址、相同具体 IP 与系统临时端口仍能启动。
    for (primary, alt) in [
        ("0.0.0.0:3478", "0.0.0.0:3479"),
        ("0.0.0.0:3478", "[::]:3479"),
        ("127.0.0.1:3478", "127.0.0.1:3479"),
        ("[::1]:3478", "[::1]:3479"),
        ("127.0.0.1:0", "127.0.0.1:0"),
    ] {
        assert!(
            parse(&["--stun-bind", primary, "--stun-alt-bind", alt]).is_ok(),
            "{primary} / {alt} 应允许启动"
        );
    }

    // 显式关闭内置 STUN 后绑定地址不再参与运行，保留可解析。
    assert!(
        parse(&[
            "--disable-embedded-stun",
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.2:3478",
        ])
        .is_ok()
    );

    // Full RFC 5780 模式校验：必须提供两个不同、同地址族的具体单播 IP 且主备绑定 IP 一致。
    assert!(
        parse(&[
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.1:3479",
            "--stun-alt-ip",
            "127.0.0.2",
        ])
        .is_ok()
    );
    for bad in [
        [
            "--stun-bind",
            "0.0.0.0:3478",
            "--stun-alt-bind",
            "0.0.0.0:3479",
            "--stun-alt-ip",
            "127.0.0.2",
        ],
        [
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.1:3479",
            "--stun-alt-ip",
            "127.0.0.1",
        ],
        [
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.1:3479",
            "--stun-alt-ip",
            "0.0.0.0",
        ],
        [
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.1:3479",
            "--stun-alt-ip",
            "::1",
        ],
        [
            "--stun-bind",
            "127.0.0.1:3478",
            "--stun-alt-bind",
            "127.0.0.1:0",
            "--stun-alt-ip",
            "127.0.0.2",
        ],
    ] {
        assert!(parse(&bad).is_err(), "RFC 5780 非法配置应被拒绝: {bad:?}");
    }
    Ok(())
}
