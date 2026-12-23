//! 设备同步跨 SQLite/Vault 提交边界的故障注入回归测试。
//!
//! @author kongweiguang

use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use chrono::Utc;
use nndesk_application::{
    AppError,
    ports::{
        storage::{DeviceRepository, SecretVault},
        transport::PeerAddress,
    },
};
use nndesk_domain::{Device, DeviceId, DeviceOs, EndpointIdentity};

use super::StagedDeviceWrite;
use crate::{
    account_manager::{
        AccountMemoryState, MOBILE_ACCOUNT_VAULT_KEY, MobileAccountManager, StoredMobileAccount,
    },
    security_adapter::DiagnosticLogBuffer,
    server_client::{MobileServerClient, ServerHealthDto},
};

#[derive(Default)]
struct FakeDeviceRepo {
    devices: Mutex<Vec<Device>>,
    save_calls: AtomicUsize,
    fail_on_save: AtomicUsize,
}

#[async_trait::async_trait]
impl DeviceRepository for FakeDeviceRepo {
    async fn list_devices(&self) -> Result<Vec<Device>, AppError> {
        Ok(self.devices.lock().unwrap().clone())
    }

    async fn get_device(&self, id: DeviceId) -> Result<Option<Device>, AppError> {
        Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|device| device.id == id)
            .cloned())
    }

    async fn find_by_endpoint(
        &self,
        endpoint_id: &EndpointIdentity,
    ) -> Result<Option<Device>, AppError> {
        Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|device| device.endpoint_id.as_str() == endpoint_id.as_str())
            .cloned())
    }

    async fn save_device(&self, device: &Device) -> Result<(), AppError> {
        let call = self.save_calls.fetch_add(1, Ordering::SeqCst) + 1;
        if self.fail_on_save.load(Ordering::SeqCst) == call {
            return Err(AppError::Internal(
                "injected device save failure".to_owned(),
            ));
        }
        let mut devices = self.devices.lock().unwrap();
        if let Some(existing) = devices.iter_mut().find(|saved| {
            saved.id == device.id || saved.endpoint_id.as_str() == device.endpoint_id.as_str()
        }) {
            *existing = device.clone();
        } else {
            devices.push(device.clone());
        }
        Ok(())
    }

    async fn delete_device(&self, id: DeviceId) -> Result<bool, AppError> {
        let mut devices = self.devices.lock().unwrap();
        let before = devices.len();
        devices.retain(|device| device.id != id);
        Ok(before != devices.len())
    }
}

#[derive(Default)]
struct FakeVault {
    value: Mutex<Option<Vec<u8>>>,
    store_calls: AtomicUsize,
    fail_on_store: AtomicUsize,
}

#[async_trait::async_trait]
impl SecretVault for FakeVault {
    async fn store_secret(&self, key: &str, secret: &[u8]) -> Result<(), AppError> {
        assert_eq!(key, MOBILE_ACCOUNT_VAULT_KEY);
        let call = self.store_calls.fetch_add(1, Ordering::SeqCst) + 1;
        if self.fail_on_store.load(Ordering::SeqCst) == call {
            return Err(AppError::Internal(
                "injected Vault write failure".to_owned(),
            ));
        }
        *self.value.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }

    async fn load_secret(&self, key: &str) -> Result<Option<Vec<u8>>, AppError> {
        assert_eq!(key, MOBILE_ACCOUNT_VAULT_KEY);
        Ok(self.value.lock().unwrap().clone())
    }

    async fn delete_secret(&self, key: &str) -> Result<(), AppError> {
        assert_eq!(key, MOBILE_ACCOUNT_VAULT_KEY);
        *self.value.lock().unwrap() = None;
        Ok(())
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn manager_with(repo: Arc<FakeDeviceRepo>, vault: Arc<FakeVault>) -> MobileAccountManager {
    MobileAccountManager {
        api: MobileServerClient::new(&[]).expect("server client"),
        vault,
        device_repo: repo,
        diagnostics: Arc::new(DiagnosticLogBuffer::new()),
        local_endpoint: EndpointIdentity::parse("1".repeat(32)).expect("local endpoint"),
        client_os: "android".to_owned(),
        sync_lock: tokio::sync::Mutex::new(()),
        state: Mutex::new(AccountMemoryState::default()),
    }
}

fn account() -> StoredMobileAccount {
    StoredMobileAccount {
        server_url: "https://a.example".to_owned(),
        username: "kong".to_owned(),
        token: "token-a".to_owned(),
        relay_url: Some("https://relay-a.example".to_owned()),
        relay_quic_port: Some(19000),
        relay_stun_ports: Some([19001, 19002]),
        relay_quic_cert_pem: None,
        legacy_server_mode: false,
        synced_host_count: 0,
        last_synced_unix_secs: None,
        trusted_host_endpoints: Vec::new(),
    }
}

fn device(channel: char, name: &str) -> Device {
    Device::new(
        name,
        EndpointIdentity::parse(channel.to_string().repeat(32)).expect("endpoint"),
        DeviceOs::Windows,
        Utc::now(),
    )
    .expect("device")
}

fn health(relay_url: &str, port: u16) -> ServerHealthDto {
    ServerHealthDto {
        status: "ok".to_owned(),
        version: "0.2.0".to_owned(),
        relay_url: Some(relay_url.to_owned()),
        embedded_relay_enabled: true,
        registration_mode: "open".to_owned(),
        relay_quic_port: Some(port),
        relay_stun_ports: Some([19001, 19002]),
        relay_quic_cert_pem: None,
    }
}

#[test]
fn vault_write_failure_rolls_back_every_staged_device_and_restores_vault() {
    let repo = Arc::new(FakeDeviceRepo::default());
    let vault = Arc::new(FakeVault::default());
    *vault.value.lock().unwrap() = Some(b"old-vault".to_vec());
    vault.fail_on_store.store(1, Ordering::SeqCst);
    let manager = manager_with(repo.clone(), vault.clone());
    let writes = vec![
        StagedDeviceWrite {
            device: device('1', "first"),
            previous: None,
        },
        StagedDeviceWrite {
            device: device('2', "second"),
            previous: None,
        },
    ];

    let err = block_on(manager.persist_staged_sync(&writes, &account()))
        .expect_err("Vault failure must fail the whole sync");
    assert!(err.to_string().contains("Vault"));
    assert!(repo.devices.lock().unwrap().is_empty());
    assert_eq!(repo.save_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        vault.value.lock().unwrap().as_deref(),
        Some(&b"old-vault"[..])
    );
    assert_eq!(vault.store_calls.load(Ordering::SeqCst), 2);
    assert!(manager.state.lock().unwrap().session.is_none());
}

#[test]
fn second_device_save_failure_restores_the_first_devices_previous_snapshot() {
    let repo = Arc::new(FakeDeviceRepo::default());
    let vault = Arc::new(FakeVault::default());
    *vault.value.lock().unwrap() = Some(b"old-vault".to_vec());
    let previous = device('1', "old-name");
    repo.devices.lock().unwrap().push(previous.clone());
    repo.fail_on_save.store(2, Ordering::SeqCst);
    let manager = manager_with(repo.clone(), vault.clone());
    let mut updated = previous.clone();
    updated.name = "new-name".to_owned();
    let writes = vec![
        StagedDeviceWrite {
            device: updated,
            previous: Some(previous.clone()),
        },
        StagedDeviceWrite {
            device: device('2', "new-host"),
            previous: None,
        },
    ];

    let err = block_on(manager.persist_staged_sync(&writes, &account()))
        .expect_err("second device failure must fail the whole sync");
    assert!(err.to_string().contains("device save"));
    let devices = repo.devices.lock().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "old-name");
    drop(devices);
    assert_eq!(repo.save_calls.load(Ordering::SeqCst), 3);
    assert_eq!(vault.store_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        vault.value.lock().unwrap().as_deref(),
        Some(&b"old-vault"[..])
    );
}

#[test]
fn cross_server_health_metadata_cannot_replace_active_session_relay() {
    let repo = Arc::new(FakeDeviceRepo::default());
    let vault = Arc::new(FakeVault::default());
    let manager = manager_with(repo, vault.clone());
    {
        let mut guard = manager.state.lock().unwrap();
        guard.session = Some(account());
        guard.discovered_server_url = Some("https://a.example".to_owned());
        guard.discovered_relay_url = Some("https://relay-a.example".to_owned());
        guard.discovered_quic_port = Some(19000);
        guard.discovered_stun_ports = Some([19001, 19002]);
    }

    block_on(manager.record_health_metadata_and_persist(
        &health("https://relay-b.example", 9999),
        Some("https://b.example"),
    ));

    let guard = manager.state.lock().unwrap();
    assert_eq!(
        guard.discovered_server_url.as_deref(),
        Some("https://a.example")
    );
    assert_eq!(
        guard.discovered_relay_url.as_deref(),
        Some("https://relay-a.example")
    );
    assert_eq!(guard.discovered_quic_port, Some(19000));
    assert_eq!(
        guard
            .session
            .as_ref()
            .and_then(|session| session.relay_url.as_deref()),
        Some("https://relay-a.example")
    );
    drop(guard);
    assert_eq!(vault.store_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        manager.advertised_custom_relay().0.as_deref(),
        Some("https://relay-a.example")
    );
    assert_eq!(
        manager.snapshot().advertised_relay_url.as_deref(),
        Some("https://relay-a.example")
    );
    assert_eq!(
        manager.staged_health_fallback("https://b.example"),
        (None, None, None, None)
    );

    let staged_b = StoredMobileAccount {
        server_url: "https://b.example".to_owned(),
        relay_url: None,
        relay_quic_port: None,
        relay_stun_ports: None,
        relay_quic_cert_pem: None,
        ..account()
    };
    let local_a = PeerAddress {
        endpoint_id: EndpointIdentity::parse("1".repeat(32)).expect("endpoint"),
        direct_addrs: Vec::new(),
        relay_url: Some("https://relay-a.example".to_owned()),
    };
    assert_eq!(manager.registration_relay_url(&staged_b, &local_a), None);
}
