//! 跨自建服认证失败时的会话与中继隔离回归测试。
//!
//! @author kongweiguang

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use nndesk_mobile_core::{MobileCoreRuntime, MobileMasterKeyProvider, MobileRuntimeConfig};
use tempfile::tempdir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Default)]
struct MemoryKeystoreMock {
    slot: Mutex<Option<Vec<u8>>>,
}

impl MobileMasterKeyProvider for MemoryKeystoreMock {
    fn load_master_key(&self) -> Option<Vec<u8>> {
        self.slot.lock().unwrap().clone()
    }

    fn store_master_key(&self, key: Vec<u8>) {
        *self.slot.lock().unwrap() = Some(key);
    }

    fn delete_master_key(&self) {
        *self.slot.lock().unwrap() = None;
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[derive(Clone)]
struct ServerBehavior {
    relay_url: String,
    token: String,
    fail_register: bool,
}

fn spawn_server(behavior: ServerBehavior) -> SocketAddr {
    let (addr_tx, addr_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            addr_tx.send(listener.local_addr().unwrap()).unwrap();
            while let Ok(Ok((mut socket, _))) =
                tokio::time::timeout(Duration::from_secs(10), listener.accept()).await
            {
                let mut buffer = vec![0u8; 8192];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                let first_line = request.lines().next().unwrap_or("");
                let (status, body) = if first_line.starts_with("POST /api/v1/auth/login") {
                    (
                        "200 OK",
                        format!(
                            r#"{{"token":"{}","expires_at":"2030-01-01T00:00:00Z","user":{{"id":"u","username":"kong"}}}}"#,
                            behavior.token
                        ),
                    )
                } else if first_line.starts_with("GET /api/v1/health") {
                    (
                        "200 OK",
                        format!(
                            r#"{{"status":"ok","version":"0.2.0","relay_url":"{}","relay_quic_port":19000,"relay_stun_ports":[19001,19002],"relay_quic_cert_pem":null,"embedded_relay_enabled":true,"registration_mode":"open"}}"#,
                            behavior.relay_url
                        ),
                    )
                } else if first_line.starts_with("POST /api/v1/devices/register")
                    && behavior.fail_register
                {
                    ("500 Internal Server Error", r#"{"error":"injected"}"#.to_owned())
                } else if first_line.starts_with("POST /api/v1/devices/register") {
                    (
                        "200 OK",
                        format!(
                            r#"{{"endpoint_id":"{}","name":"mobile","os":"android","role":"controller","favorite":false,"wol_mac":null,"wol_broadcast":null,"relay_url":null,"direct_addrs":[],"last_seen_at":"2030-01-01T00:00:00Z","online":true}}"#,
                            "a".repeat(64)
                        ),
                    )
                } else if first_line.starts_with("GET /api/v1/auth/me") {
                    ("200 OK", r#"{"id":"u","username":"kong"}"#.to_owned())
                } else if first_line.starts_with("GET /api/v1/devices") {
                    ("200 OK", r#"{"devices":[]}"#.to_owned())
                } else {
                    ("200 OK", r#"{"ok":true}"#.to_owned())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
    });
    addr_rx.recv().unwrap()
}

#[test]
fn failed_server_b_login_preserves_active_server_a_relay_and_transport() {
    const RELAY_A: &str = "http://127.0.0.1:18443";
    const RELAY_B: &str = "http://127.0.0.1:3341";
    let dir = tempdir().expect("tempdir");
    let runtime = MobileCoreRuntime::create(
        MobileRuntimeConfig {
            files_dir: dir.path().join("files").to_string_lossy().into_owned(),
            cache_dir: dir.path().join("cache").to_string_lossy().into_owned(),
            device_name: "relay-isolation".to_owned(),
            client_os: Some("android".to_owned()),
        },
        Arc::new(MemoryKeystoreMock::default()),
    )
    .expect("create runtime");

    let server_a = spawn_server(ServerBehavior {
        relay_url: RELAY_A.to_owned(),
        token: "token-a".to_owned(),
        fail_register: false,
    });
    let url_a = format!("http://{server_a}");
    let snapshot = block_on(Arc::clone(&runtime).login_account(
        url_a.clone(),
        "kong".to_owned(),
        "secret".to_owned(),
    ))
    .expect("server A login");
    assert_eq!(snapshot.advertised_relay_url.as_deref(), Some(RELAY_A));
    let transport_before = runtime.active_transport_custom_relay_hint();

    let server_b = spawn_server(ServerBehavior {
        relay_url: RELAY_B.to_owned(),
        token: "token-b".to_owned(),
        fail_register: true,
    });
    let url_b = format!("http://{server_b}");
    block_on(Arc::clone(&runtime).login_account(url_b, "kong".to_owned(), "secret".to_owned()))
        .expect_err("server B registration must fail");

    let current = runtime.account_snapshot();
    assert!(current.signed_in);
    assert_eq!(current.server_url, url_a);
    assert_eq!(current.advertised_relay_url.as_deref(), Some(RELAY_A));
    assert_eq!(
        runtime.advertised_custom_relay().0.as_deref(),
        Some(RELAY_A)
    );
    assert_eq!(
        runtime.active_transport_custom_relay_hint(),
        transport_before
    );
}
