//! QAD TLS 证书有界 PEM 文件读取与 `0600` 权限临时文件原子重命名落盘辅助模块。
//!
//! 临时文件安全设计：
//! - 使用随机 UUID 生成同目录唯一临时文件名，避免容器内 PID 恒为 1 时复用上次崩溃遗留文件；
//! - 通过 `create_new(true)` 独占创建，Unix 私钥在创建瞬间即以 `0600` 打开，杜绝覆盖旧文件权限竞态；
//! - 写入、同步或重命名任一环节失败都清理本次临时文件，避免半写残留。
//!
//! @author kongweiguang

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use rustls::{ServerConfig as RustlsServerConfig, server::ResolvesServerCert, sign::CertifiedKey};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use uuid::Uuid;

use crate::error::ServerError;

const MAX_PEM_FILE_BYTES: u64 = 1024 * 1024;

/// 从 PEM 文本解析证书链与私钥并校验匹配关系，构建可动态热切换的 `CertifiedKey`。
pub(super) fn build_certified_key(
    cert_pem: &str,
    key_pem: &str,
) -> Result<Arc<CertifiedKey>, ServerError> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| ServerError::Relay(format!("解析 QAD TLS 证书 PEM 失败：{err}")))?;
    if certs.is_empty() {
        return Err(ServerError::Relay(
            "QAD TLS 证书 PEM 中未包含任何有效证书".to_owned(),
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|err| ServerError::Relay(format!("解析 QAD TLS 私钥 PEM 失败：{err}")))?;

    let provider = rustls::crypto::ring::default_provider();
    let certified_key = CertifiedKey::from_der(certs, key, &provider)
        .map_err(|err| ServerError::Relay(format!("构造 QAD TLS CertifiedKey 失败：{err}")))?;
    certified_key
        .keys_match()
        .map_err(|err| ServerError::Relay(format!("校验 QAD TLS 证书与私钥匹配失败：{err}")))?;
    Ok(Arc::new(certified_key))
}

/// 使用动态 `ResolvesServerCert` 构造启用 `ring` 与安全默认协议版本的 `rustls::ServerConfig`。
pub(super) fn build_dynamic_rustls_server_config(
    resolver: Arc<dyn ResolvesServerCert>,
) -> Result<RustlsServerConfig, ServerError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(RustlsServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| ServerError::Relay(format!("初始化 QAD TLS 协议版本失败：{err}")))?
        .with_no_client_auth()
        .with_cert_resolver(resolver))
}

/// 有界读取磁盘上的 PEM 文本文件（上限 1 MiB），避免异常大文件耗尽内存。
pub(super) fn read_bounded_pem_file(path: &Path, label: &str) -> Result<String, ServerError> {
    let meta = fs::metadata(path).map_err(|err| {
        ServerError::Relay(format!(
            "读取{label}文件 `{}` 元数据失败：{err}",
            path.display()
        ))
    })?;
    if meta.len() > MAX_PEM_FILE_BYTES {
        return Err(ServerError::Relay(format!(
            "{label}文件 `{}` 超过 1 MiB 上限",
            path.display()
        )));
    }
    fs::read_to_string(path).map_err(|err| {
        ServerError::Relay(format!("读取{label}文件 `{}` 失败：{err}", path.display()))
    })
}

/// 将证书/私钥/元数据以临时文件 + `sync_all` + 原子重命名安全落盘；
/// Unix 平台在创建私钥临时文件瞬间即施加 `0600` 权限，彻底消除先写后 `chmod` 的权限竞态窗口。
pub(super) fn write_file_checked(
    path: &Path,
    bytes: &[u8],
    restricted_key: bool,
) -> Result<(), ServerError> {
    let target = PathBuf::from(path);
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("qad-file");
    let tmp_path = unique_temp_path(&target, file_name);

    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    if restricted_key {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts.open(&tmp_path).map_err(|err| {
        ServerError::Relay(format!("创建临时文件 `{}` 失败：{err}", tmp_path.display()))
    })?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(ServerError::Relay(format!(
            "写入临时文件 `{}` 失败：{err}",
            tmp_path.display()
        )));
    }
    drop(file);

    #[cfg(unix)]
    if restricted_key {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        if let Err(err) = fs::set_permissions(&tmp_path, perms) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ServerError::Relay(format!(
                "设置私钥 `{}` 权限 0600 失败：{err}",
                tmp_path.display()
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = restricted_key;

    if let Err(err) = fs::rename(&tmp_path, &target) {
        #[cfg(windows)]
        {
            if target.exists() {
                let _ = fs::remove_file(&target);
            }
            if fs::rename(&tmp_path, &target).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(ServerError::Relay(format!(
            "原子替换 `{}` 失败：{err}",
            target.display()
        )));
    }
    Ok(())
}

/// 为同目录原子写入生成带随机 UUID 的独占临时路径，彻底隔离 PID 复用与历史崩溃残留文件。
fn unique_temp_path(target: &Path, file_name: &str) -> PathBuf {
    target.with_file_name(format!(".{file_name}.{}.tmp", Uuid::new_v4()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// 每次生成的临时路径必须互不相同，且不再使用容器内易冲突的 PID 命名。
    #[test]
    fn temp_paths_are_unique_and_randomized() {
        let target = PathBuf::from("relay-qad-key.pem");
        let first = unique_temp_path(&target, "relay-qad-key.pem");
        let second = unique_temp_path(&target, "relay-qad-key.pem");
        assert_ne!(first, second);
        let legacy = format!(".relay-qad-key.pem.{}.tmp", std::process::id());
        assert_ne!(first.file_name().unwrap().to_str().unwrap(), legacy);
    }

    /// 历史 PID 临时文件即使存在也不能被复用、截断或影响目标文件原子写入。
    #[test]
    fn legacy_pid_temp_file_does_not_affect_write_and_key_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("relay-qad-key.pem");
        let legacy_tmp = dir
            .path()
            .join(format!(".relay-qad-key.pem.{}.tmp", std::process::id()));
        fs::write(&legacy_tmp, b"stale-legacy-temp").unwrap();

        write_file_checked(&target, b"fresh-key-material", true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"fresh-key-material");
        assert_eq!(fs::read(&legacy_tmp).unwrap(), b"stale-legacy-temp");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert_eq!(
            leftovers,
            vec![
                legacy_tmp
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            ],
            "本次写入不得遗留新临时文件"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "Unix 下 QAD 私钥必须严格保持 0600 权限");
        }
    }
}
