//! QAD 证书落盘崩溃一致性、旧版 meta 兼容加载、指纹校验恢复与 Unix 私钥权限回归测试。
//!
//! @author kongweiguang

use std::{fs, net::SocketAddr, path::Path};

use nndesk_server::{
    RunningServer,
    config::ServerConfig,
    relay_tls::{AUTO_CERT_FILE, AUTO_KEY_FILE, AUTO_META_FILE, AutoCertMetadata},
    security::PasswordHashParams,
};
use rcgen::{CertificateParams, KeyPair};
use serde_json::Value;
use tempfile::TempDir;

/// 最小合法 Argon2id 参数，缩短多次重启场景耗时。
fn fast_params() -> PasswordHashParams {
    PasswordHashParams {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    }
}

/// 构造回环临时端口且启用 QAD 自签证书的基线条目，避免并行测试端口冲突。
fn qad_config(data_dir: &Path) -> ServerConfig {
    let loopback = SocketAddr::from(([127, 0, 0, 1], 0));
    ServerConfig {
        bind: loopback,
        data_dir: data_dir.to_path_buf(),
        relay_bind: loopback,
        relay_quic_bind: loopback,
        public_relay_url: Some("http://127.0.0.1:18443".to_owned()),
        disable_embedded_relay: false,
        disable_relay_quic: false,
        ..ServerConfig::default()
    }
}

/// 与生产证书管理层一致的 BLAKE3 十六进制指纹计算。
fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// 读取并校验 meta 中的证书/私钥指纹与实际落盘 PEM 完全一致。
fn assert_meta_matches_files(dir: &Path) -> Result<AutoCertMetadata, Box<dyn std::error::Error>> {
    let meta: AutoCertMetadata =
        serde_json::from_str(&fs::read_to_string(dir.join(AUTO_META_FILE))?)?;
    let cert = fs::read(dir.join(AUTO_CERT_FILE))?;
    let key = fs::read(dir.join(AUTO_KEY_FILE))?;
    assert_eq!(
        meta.cert_blake3.as_deref(),
        Some(blake3_hex(&cert).as_str())
    );
    assert_eq!(meta.key_blake3.as_deref(), Some(blake3_hex(&key).as_str()));
    Ok(meta)
}

/// 旧版 meta（不含 `cert_blake3` / `key_blake3`）必须兼容加载并复用既有证书，不误判损坏重签。
#[tokio::test]
async fn legacy_meta_without_fingerprints_reuses_existing_cert()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_before = fs::read(dir.path().join(AUTO_CERT_FILE))?;
    let key_before = fs::read(dir.path().join(AUTO_KEY_FILE))?;
    let meta: AutoCertMetadata =
        serde_json::from_str(&fs::read_to_string(dir.path().join(AUTO_META_FILE))?)?;
    assert!(meta.cert_blake3.is_some());
    assert!(meta.key_blake3.is_some());
    server.shutdown().await?;

    // 模拟旧版本落盘格式：删除新增指纹字段后重启。
    let meta_path = dir.path().join(AUTO_META_FILE);
    let mut legacy_json: Value = serde_json::from_str(&fs::read_to_string(&meta_path)?)?;
    assert!(legacy_json.get("cert_blake3").is_some());
    assert!(legacy_json.get("key_blake3").is_some());
    legacy_json.as_object_mut().unwrap().remove("cert_blake3");
    legacy_json.as_object_mut().unwrap().remove("key_blake3");
    fs::write(&meta_path, serde_json::to_vec_pretty(&legacy_json)?)?;

    let restarted =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    assert_eq!(
        fs::read(dir.path().join(AUTO_CERT_FILE))?,
        cert_before,
        "旧版 meta 兼容加载必须复用既有证书，而不是误触发重签"
    );
    assert_eq!(fs::read(dir.path().join(AUTO_KEY_FILE))?, key_before);
    assert_eq!(
        restarted.relay_quic_cert_not_after_unix(),
        Some(meta.not_after_unix)
    );
    restarted.shutdown().await?;
    Ok(())
}

/// 证书半写、meta 半写、私钥半写以及证书/私钥整体被合法但不同指纹的 PEM 替换时，
/// 启动都必须检测不一致并自动重签恢复，且最终 meta 指纹与落盘文件一致。
#[tokio::test]
async fn corrupt_or_half_written_cert_state_auto_recovers_and_reissues()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cert_path = dir.path().join(AUTO_CERT_FILE);
    let key_path = dir.path().join(AUTO_KEY_FILE);
    let meta_path = dir.path().join(AUTO_META_FILE);

    // 基线启动并生成完整证书组。
    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_v1 = fs::read(&cert_path)?;
    assert_meta_matches_files(dir.path())?;
    server.shutdown().await?;

    // 1) 证书文件半写损坏：meta 指纹不匹配，必须重签恢复。
    fs::write(&cert_path, b"-----BEGIN CERTIFICATE-----\ntruncated")?;
    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_v2 = fs::read(&cert_path)?;
    assert_ne!(cert_v2, cert_v1);
    assert_meta_matches_files(dir.path())?;
    server.shutdown().await?;

    // 2) meta 文件半写为截断 JSON：解析失败后必须重签恢复。
    fs::write(&meta_path, br#"{"not_after_unix": 1, "sans": ["localhost""#)?;
    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_v3 = fs::read(&cert_path)?;
    assert_ne!(cert_v3, cert_v2);
    assert_meta_matches_files(dir.path())?;
    server.shutdown().await?;

    // 3) 证书与私钥整体被另一组合法匹配但指纹不同的 PEM 替换：指纹校验必须拦截并重签，
    // 不能因为新证书对本身可解析就错误复用导致过期时间元数据与证书分裂。
    let params = CertificateParams::new(vec!["unrelated.invalid".to_owned()])?;
    let unrelated_key = KeyPair::generate()?;
    let unrelated_cert = params.self_signed(&unrelated_key)?;
    let injected_cert = unrelated_cert.pem();
    let injected_key = unrelated_key.serialize_pem();
    fs::write(&cert_path, injected_cert.as_bytes())?;
    fs::write(&key_path, injected_key.as_bytes())?;

    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_v4 = fs::read(&cert_path)?;
    assert_ne!(cert_v4, injected_cert.as_bytes());
    assert_ne!(cert_v4, cert_v3);
    assert_meta_matches_files(dir.path())?;
    server.shutdown().await?;

    // 4) 私钥文件半写损坏：即使证书与 meta 完好也必须检测并重签恢复。
    fs::write(&key_path, b"-----BEGIN PRIVATE KEY-----\nbroken")?;
    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    let cert_v5 = fs::read(&cert_path)?;
    assert_ne!(cert_v5, cert_v4);
    assert_meta_matches_files(dir.path())?;
    server.shutdown().await?;
    Ok(())
}

/// 历史 PID 命名临时文件存在时不得被复用或截断；新私钥落盘后 Unix 权限必须严格为 `0600`。
#[tokio::test]
async fn legacy_pid_temp_files_do_not_affect_qad_write_and_key_is_private()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let legacy_key_tmp = dir
        .path()
        .join(format!(".{AUTO_KEY_FILE}.{}.tmp", std::process::id()));
    let legacy_cert_tmp = dir
        .path()
        .join(format!(".{AUTO_CERT_FILE}.{}.tmp", std::process::id()));
    fs::write(&legacy_key_tmp, b"stale-key-temp")?;
    fs::write(&legacy_cert_tmp, b"stale-cert-temp")?;

    let server =
        RunningServer::start_with_password_params(qad_config(dir.path()), fast_params()).await?;
    assert!(dir.path().join(AUTO_CERT_FILE).exists());
    assert!(dir.path().join(AUTO_KEY_FILE).exists());
    assert_eq!(fs::read(&legacy_key_tmp)?, b"stale-key-temp");
    assert_eq!(fs::read(&legacy_cert_tmp)?, b"stale-cert-temp");
    assert_meta_matches_files(dir.path())?;

    let tmp_leftovers: Vec<_> = fs::read_dir(dir.path())?
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    let mut expected_leftovers = vec![
        legacy_key_tmp
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        legacy_cert_tmp
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    expected_leftovers.sort();
    let mut actual_leftovers = tmp_leftovers;
    actual_leftovers.sort();
    assert_eq!(
        actual_leftovers, expected_leftovers,
        "本次落盘不得遗留额外临时文件"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join(AUTO_KEY_FILE))?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "Unix 下 QAD 私钥必须严格为 0600");
    }

    server.shutdown().await?;
    Ok(())
}
