//! 内置 QUIC 地址发现（QAD）TLS 证书加载、显式有效期签发与原子热轮换模块。
//!
//! 关键设计：
//! - 显式配置 `--relay-tls-cert` 与 `--relay-tls-key` 时，加载外部 PEM 证书链与私钥；
//! - 未配置外部证书时，使用 `rcgen` 签发带显式有效期（默认 90 天）的 SAN 自签名证书，并将
//!   `not_after_unix`、SAN 清单与证书/私钥 BLAKE3 指纹落盘至 `<data_dir>/relay-qad-meta.json`；
//! - 通过实现 `rustls::server::ResolvesServerCert` 的动态解析器与共享 `Arc<RwLock<QadHealthCert>>`，
//!   在启动加载与后台巡检发现剩余有效期不足 7 天、已过期或落盘状态不一致时自动重签，同步原子切换
//!   QUIC 握手证书、规范化 SAN 覆盖集合与 `/api/v1/health` 返回的 QAD 材料，杜绝过期断连、证书分裂
//!   与通告主机 SAN 错配；
//! - 自定义外部证书（`--relay-tls-cert`）由运维自行管理信任链与 SAN，健康检查保持既有下发兼容。
//!
//! @author kongweiguang

#[path = "relay_tls_io.rs"]
mod relay_tls_io;

use std::{
    collections::BTreeSet,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use chrono::{DateTime, Datelike, TimeDelta, Utc};
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, date_time_ymd};
use rustls::{
    ServerConfig as RustlsServerConfig,
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use url::Url;
use zeroize::Zeroizing;

use self::relay_tls_io::{
    build_certified_key, build_dynamic_rustls_server_config, read_bounded_pem_file,
    write_file_checked,
};
use crate::{config::ServerConfig, error::ServerError};

/// 自动签发 QAD 证书的有效期（天）。
pub const AUTO_CERT_VALIDITY_DAYS: i64 = 90;
/// 自动签发 QAD 证书提前续签阈值（剩余不足 7 天或已过期时立即重签）。
pub const AUTO_CERT_RENEW_BEFORE_SECS: i64 = 7 * 24 * 3600;

/// 自动签发 QAD 证书文件名称常量，供测试与运维核查落盘状态。
pub const AUTO_CERT_FILE: &str = "relay-qad-cert.pem";
pub const AUTO_KEY_FILE: &str = "relay-qad-key.pem";
pub const AUTO_SANS_FILE: &str = "relay-qad-sans.txt";
pub const AUTO_META_FILE: &str = "relay-qad-meta.json";

/// 持久化于磁盘的 QAD 自签证书元数据（到期 Unix 秒级时间戳、SAN 列表与证书/私钥一致性指纹）。
///
/// `cert_blake3` / `key_blake3` 为后续版本新增字段，旧版元数据缺失时通过 `serde(default)`
/// 兼容加载，并继续由 PEM 公钥匹配校验兜底。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AutoCertMetadata {
    pub not_after_unix: i64,
    pub sans: Vec<String>,
    /// 证书 PEM 原始字节的 BLAKE3 十六进制指纹。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_blake3: Option<String>,
    /// 私钥 PEM 原始字节的 BLAKE3 十六进制指纹。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_blake3: Option<String>,
}

/// 证书管理层与健康检查共享的 QAD 证书视图：PEM 与 SAN 覆盖集合在同一把写锁下原子更新。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QadHealthCert {
    /// 当前生效的 QAD 证书 PEM；未启用 QAD 时为 `None`。
    pub cert_pem: Option<String>,
    /// 自动签发证书实际覆盖的规范化 SAN 主机集合；
    /// 外部自管证书返回 `None`，表示运维自行保证 SAN，健康检查不做自动 SAN 门控以保持兼容。
    pub covered_san_hosts: Option<BTreeSet<String>>,
}

impl QadHealthCert {
    /// 判断对外通告主机是否被当前证书覆盖；外部自管证书（`None`）保持既有下发行为。
    pub fn covers_host(&self, host: &str) -> bool {
        match &self.covered_san_hosts {
            Some(hosts) => {
                normalize_san_host(host).is_some_and(|normalized| hosts.contains(&normalized))
            }
            None => true,
        }
    }

    /// 是否具备可用于自动校验的规范化 SAN 主机集合（外部自管证书返回 `false`）。
    pub fn has_verified_sans(&self) -> bool {
        self.covered_san_hosts.is_some()
    }
}

/// 将 SAN/通告主机规范化为可比较形式：IP 归一化为规范地址，域名转小写 ASCII 并去除末尾根点。
pub fn normalize_san_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    if unbracketed.is_empty() {
        return None;
    }
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return Some(ip.to_canonical().to_string());
    }
    let domain = unbracketed.trim_end_matches('.').to_ascii_lowercase();
    (!domain.is_empty()).then_some(domain)
}

/// 将 SAN 列表转换为去重排序的规范化主机集合，供健康检查按 TLS 规则做主机覆盖判定。
fn normalize_san_hosts(sans: &[String]) -> BTreeSet<String> {
    sans.iter()
        .filter_map(|san| normalize_san_host(san))
        .collect()
}

struct QadCertSnapshot {
    certified_key: Arc<CertifiedKey>,
    cert_pem: String,
    not_after_unix: Option<i64>,
    covered_san_hosts: Option<BTreeSet<String>>,
}

impl std::fmt::Debug for QadCertSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QadCertSnapshot")
            .field("not_after_unix", &self.not_after_unix)
            .field("cert_pem_len", &self.cert_pem.len())
            .field(
                "covered_san_count",
                &self.covered_san_hosts.as_ref().map(BTreeSet::len),
            )
            .finish()
    }
}

/// 供 `rustls::ServerConfig` 持有的动态证书解析器：每次 QUIC 握手实时读取最新 `CertifiedKey`。
#[derive(Debug)]
struct DynamicQadCertResolver {
    snapshot: Arc<RwLock<QadCertSnapshot>>,
}

impl ResolvesServerCert for DynamicQadCertResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let guard = self
            .snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Some(Arc::clone(&guard.certified_key))
    }
}

#[derive(Clone, Debug)]
struct AutoRenewalSpec {
    data_dir: PathBuf,
    expected_sans: Vec<String>,
    validity_days: i64,
    renew_before_secs: i64,
}

/// 运行期 QAD 证书原子热轮换控制器，统一同步 QUIC 握手证书与 `/api/v1/health` 公钥 PEM。
#[derive(Clone)]
pub(crate) struct QadCertRotator {
    snapshot: Arc<RwLock<QadCertSnapshot>>,
    health_cert: Arc<RwLock<QadHealthCert>>,
    rotate_lock: Arc<Mutex<()>>,
    auto_spec: Option<AutoRenewalSpec>,
}

impl QadCertRotator {
    /// 读取当前生效证书的 PEM 副本。
    pub(crate) fn current_cert_pem(&self) -> String {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cert_pem
            .clone()
    }

    /// 显式暴露当前自动签发证书覆盖的规范化 SAN 主机集合；外部自管证书返回 `None`。
    pub(crate) fn current_covered_san_hosts(&self) -> Option<BTreeSet<String>> {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .covered_san_hosts
            .clone()
    }

    /// 读取当前自动签发证书的到期 Unix 时间戳（外部用户自管证书返回 `None`）。
    pub(crate) fn not_after_unix(&self) -> Option<i64> {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .not_after_unix
    }

    /// 在给定当前时刻检查自动签发 QAD 证书剩余有效期；不足阈值或已过期时重签并原子热切换。
    ///
    /// 返回 `Ok(true)` 表示本次确实完成了重签与切换，`Ok(false)` 表示当前证书仍充足或为外部证书。
    pub(crate) fn check_and_rotate_at(&self, now: DateTime<Utc>) -> Result<bool, ServerError> {
        let Some(spec) = &self.auto_spec else {
            return Ok(false);
        };
        let _rotate_guard = self
            .rotate_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let needs_rotate = {
            let guard = self
                .snapshot
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match guard.not_after_unix {
                Some(not_after) => {
                    is_cert_renewal_due(not_after, now.timestamp(), spec.renew_before_secs)
                }
                None => true,
            }
        };
        if !needs_rotate {
            return Ok(false);
        }

        let issued = generate_and_persist_auto_cert(
            &spec.data_dir,
            &spec.expected_sans,
            now,
            spec.validity_days,
        )?;
        let new_not_after = issued.not_after_unix;
        let new_pem = issued.cert_pem.clone();
        let new_sans = issued.covered_san_hosts.clone();
        {
            let mut snap_guard = self
                .snapshot
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut health_guard = self
                .health_cert
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *snap_guard = issued;
            *health_guard = QadHealthCert {
                cert_pem: Some(new_pem),
                covered_san_hosts: new_sans,
            };
        }
        info!(
            not_after_unix = ?new_not_after,
            "QUIC QAD 自签名证书已完成原子热轮换并同步更新健康检查 PEM"
        );
        Ok(true)
    }
}

/// 已就绪的 QAD 服务端 TLS 配置与热轮换句柄。
pub(crate) struct QadTlsMaterial {
    pub server_config: RustlsServerConfig,
    pub rotator: QadCertRotator,
}

/// 按服务端配置加载外部 PEM 证书或在 `data_dir` 中加载/自动签发带有效期的 QAD 证书。
pub(crate) fn load_or_generate_qad_tls(
    config: &ServerConfig,
    normalized_public_url: Option<&str>,
    health_cert: Arc<RwLock<QadHealthCert>>,
) -> Result<QadTlsMaterial, ServerError> {
    load_or_generate_qad_tls_at(config, normalized_public_url, Utc::now(), health_cert)
}

/// 在指定时刻执行 QAD 证书加载、过期判定与必要时的自动重签。
pub(crate) fn load_or_generate_qad_tls_at(
    config: &ServerConfig,
    normalized_public_url: Option<&str>,
    now: DateTime<Utc>,
    health_cert: Arc<RwLock<QadHealthCert>>,
) -> Result<QadTlsMaterial, ServerError> {
    let (initial_snapshot, auto_spec) = if let (Some(cert_path), Some(key_path)) =
        (&config.relay_tls_cert, &config.relay_tls_key)
    {
        let snap = load_custom_pem_pair(cert_path, key_path)?;
        (snap, None)
    } else {
        let expected_sans = collect_qad_sans(config, normalized_public_url);
        let spec = AutoRenewalSpec {
            data_dir: config.data_dir.clone(),
            expected_sans: expected_sans.clone(),
            validity_days: AUTO_CERT_VALIDITY_DAYS,
            renew_before_secs: AUTO_CERT_RENEW_BEFORE_SECS,
        };
        let snap = match try_load_persisted_auto_cert(
            &config.data_dir,
            &expected_sans,
            now,
            AUTO_CERT_RENEW_BEFORE_SECS,
        ) {
            Some(reused) => {
                info!(
                    cert = %config.data_dir.join(AUTO_CERT_FILE).display(),
                    not_after_unix = ?reused.not_after_unix,
                    san_count = expected_sans.len(),
                    "已复用持久化 QUIC QAD 自签名证书"
                );
                reused
            }
            None => generate_and_persist_auto_cert(
                &config.data_dir,
                &expected_sans,
                now,
                AUTO_CERT_VALIDITY_DAYS,
            )?,
        };
        (snap, Some(spec))
    };

    {
        let mut health_guard = health_cert
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *health_guard = QadHealthCert {
            cert_pem: Some(initial_snapshot.cert_pem.clone()),
            covered_san_hosts: initial_snapshot.covered_san_hosts.clone(),
        };
    }

    let snapshot = Arc::new(RwLock::new(initial_snapshot));
    let resolver = Arc::new(DynamicQadCertResolver {
        snapshot: Arc::clone(&snapshot),
    });
    let server_config = build_dynamic_rustls_server_config(resolver)?;

    Ok(QadTlsMaterial {
        server_config,
        rotator: QadCertRotator {
            snapshot,
            health_cert,
            rotate_lock: Arc::new(Mutex::new(())),
            auto_spec,
        },
    })
}

/// 判断给定 `not_after_unix` 在当前时刻是否已过期或剩余有效期低于续签阈值。
pub(crate) fn is_cert_renewal_due(
    not_after_unix: i64,
    now_unix: i64,
    renew_before_secs: i64,
) -> bool {
    not_after_unix.saturating_sub(now_unix) < renew_before_secs
}

/// 加载用户显式指定的外部 PEM 证书链与私钥文件并校验公私钥匹配。
fn load_custom_pem_pair(cert_path: &Path, key_path: &Path) -> Result<QadCertSnapshot, ServerError> {
    let cert_pem = read_bounded_pem_file(cert_path, "Relay TLS 证书")?;
    let key_pem = Zeroizing::new(read_bounded_pem_file(key_path, "Relay TLS 私钥")?);
    let certified_key = build_certified_key(&cert_pem, key_pem.as_str())?;
    info!(
        cert = %cert_path.display(),
        "已加载自定义 QUIC QAD TLS 证书与私钥"
    );
    Ok(QadCertSnapshot {
        certified_key,
        cert_pem,
        not_after_unix: None,
        // 外部证书由运维自行保证 SAN；不解析其 DER 扩展，健康检查保持既有下发兼容。
        covered_san_hosts: None,
    })
}

/// 尝试复用 `<data_dir>` 中已持久化的自签名 QAD 证书；若 SAN 变更、缺元数据、临期或损坏则返回 `None`。
fn try_load_persisted_auto_cert(
    data_dir: &Path,
    expected_sans: &[String],
    now: DateTime<Utc>,
    renew_before_secs: i64,
) -> Option<QadCertSnapshot> {
    let cert_path = data_dir.join(AUTO_CERT_FILE);
    let key_path = data_dir.join(AUTO_KEY_FILE);
    let meta_path = data_dir.join(AUTO_META_FILE);
    let cert_exists = cert_path.exists();
    let key_exists = key_path.exists();
    let meta_exists = meta_path.exists();
    if !cert_exists && !key_exists && !meta_exists {
        return None;
    }
    if !(cert_exists && key_exists && meta_exists) {
        warn!(
            cert_exists,
            key_exists,
            meta_exists,
            "检测到持久化 QAD 证书文件不完整（疑似异常退出半写），将自动重新签发并恢复"
        );
        return None;
    }

    let meta_raw = match fs::read_to_string(&meta_path) {
        Ok(raw) => raw,
        Err(err) => {
            warn!(error = %err, "读取持久化 QAD 证书元数据失败，将自动重新签发");
            return None;
        }
    };
    let meta: AutoCertMetadata = match serde_json::from_str(&meta_raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            warn!(error = %err, "持久化 QAD 证书元数据损坏，将自动重新签发");
            return None;
        }
    };
    if meta.sans != expected_sans {
        info!("检测到 QUIC QAD 证书 SAN 列表已变更，将自动重新签发并覆盖持久化证书");
        return None;
    }
    if is_cert_renewal_due(meta.not_after_unix, now.timestamp(), renew_before_secs) {
        info!(
            not_after_unix = meta.not_after_unix,
            now_unix = now.timestamp(),
            "检测到 QUIC QAD 证书已过期或剩余有效期不足 7 天，将自动重新签发"
        );
        return None;
    }

    let cert_pem = match read_bounded_pem_file(&cert_path, "持久化 QAD 证书") {
        Ok(pem) => pem,
        Err(err) => {
            warn!(error = %err, "读取持久化 QAD 证书失败，将自动重新签发");
            return None;
        }
    };
    let key_pem = match read_bounded_pem_file(&key_path, "持久化 QAD 私钥") {
        Ok(pem) => Zeroizing::new(pem),
        Err(err) => {
            warn!(error = %err, "读取持久化 QAD 私钥失败，将自动重新签发");
            return None;
        }
    };

    match (&meta.cert_blake3, &meta.key_blake3) {
        (Some(expected_cert), Some(expected_key)) => {
            let cert_matches = blake3_hex(cert_pem.as_bytes()) == *expected_cert;
            let key_matches = blake3_hex(key_pem.as_bytes()) == *expected_key;
            if !cert_matches || !key_matches {
                warn!(
                    cert_matches,
                    key_matches, "持久化 QAD 证书/私钥指纹与元数据不一致，将自动重新签发并恢复"
                );
                return None;
            }
        }
        (None, None) => {
            info!("检测到旧版 QAD 证书元数据（不含指纹），保持兼容加载并继续校验证书与私钥匹配");
        }
        _ => {
            warn!("持久化 QAD 证书元数据指纹字段不完整，将自动重新签发并恢复");
            return None;
        }
    }

    match build_certified_key(&cert_pem, key_pem.as_str()) {
        Ok(certified_key) => Some(QadCertSnapshot {
            certified_key,
            cert_pem,
            not_after_unix: Some(meta.not_after_unix),
            covered_san_hosts: Some(normalize_san_hosts(&meta.sans)),
        }),
        Err(err) => {
            warn!(error = %err, "持久化 QAD 证书校验失败，将重新签发");
            None
        }
    }
}

/// 使用 `rcgen` 签发带显式有效期的 SAN 自签名证书，并持久化 PEM 与 `not_after_unix` 元数据。
fn generate_and_persist_auto_cert(
    data_dir: &Path,
    sans: &[String],
    now: DateTime<Utc>,
    validity_days: i64,
) -> Result<QadCertSnapshot, ServerError> {
    fs::create_dir_all(data_dir).map_err(|err| {
        ServerError::Relay(format!(
            "创建 QAD 证书数据目录 `{}` 失败：{err}",
            data_dir.display()
        ))
    })?;

    let not_before_date = (now.min(Utc::now()) - TimeDelta::days(1)).date_naive();
    let not_after_date = (now + TimeDelta::days(validity_days.max(2))).date_naive();
    let not_after_unix = not_after_date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| ServerError::Relay("计算 QAD 证书到期时间戳失败".to_owned()))?
        .and_utc()
        .timestamp();

    let mut params = CertificateParams::new(sans.to_vec())
        .map_err(|err| ServerError::Relay(format!("构造 QAD 证书 SAN 参数失败：{err}")))?;
    params.not_before = date_time_ymd(
        not_before_date.year(),
        not_before_date.month() as u8,
        not_before_date.day() as u8,
    );
    params.not_after = date_time_ymd(
        not_after_date.year(),
        not_after_date.month() as u8,
        not_after_date.day() as u8,
    );
    params
        .distinguished_name
        .push(DnType::CommonName, "NNDesk Relay QAD");
    params
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ServerAuth);

    let key_pair = KeyPair::generate()
        .map_err(|err| ServerError::Relay(format!("生成 QAD 证书密钥对失败：{err}")))?;
    let cert = params
        .self_signed(&key_pair)
        .map_err(|err| ServerError::Relay(format!("签发 QAD 自签名证书失败：{err}")))?;

    let cert_pem = cert.pem();
    let key_pem = Zeroizing::new(key_pair.serialize_pem());
    let certified_key = build_certified_key(&cert_pem, key_pem.as_str())?;

    let metadata = AutoCertMetadata {
        not_after_unix,
        sans: sans.to_vec(),
        cert_blake3: Some(blake3_hex(cert_pem.as_bytes())),
        key_blake3: Some(blake3_hex(key_pem.as_bytes())),
    };
    let meta_json = serde_json::to_vec_pretty(&metadata)
        .map_err(|err| ServerError::Relay(format!("序列化 QAD 证书元数据失败：{err}")))?;

    let cert_path = data_dir.join(AUTO_CERT_FILE);
    let key_path = data_dir.join(AUTO_KEY_FILE);
    let sans_path = data_dir.join(AUTO_SANS_FILE);
    let meta_path = data_dir.join(AUTO_META_FILE);

    // 提交顺序：先证书与私钥、再 SAN 清单、最后元数据；meta 是整组文件的提交点，
    // 任一中途崩溃留下的半写状态都会在下次启动被缺失字段或指纹不匹配检测并重签恢复。
    write_file_checked(&cert_path, cert_pem.as_bytes(), false)?;
    write_file_checked(&key_path, key_pem.as_bytes(), true)?;
    write_file_checked(&sans_path, sans.join("\n").as_bytes(), false)?;
    write_file_checked(&meta_path, &meta_json, false)?;

    info!(
        cert = %cert_path.display(),
        not_after_unix,
        sans = ?sans,
        "已自动生成并持久化带显式有效期的 QUIC QAD 自签名证书"
    );
    Ok(QadCertSnapshot {
        certified_key,
        cert_pem,
        not_after_unix: Some(not_after_unix),
        covered_san_hosts: Some(normalize_san_hosts(sans)),
    })
}

/// 计算证书/私钥原始 PEM 字节的 BLAKE3 十六进制指纹，用于启动加载时校验落盘一致性。
fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// 收集并去重排序 QAD 证书所需的全部 SAN（本地回环、监听 IP、对外通告 QAD 主机与中继 URL 主机）。
pub(crate) fn collect_qad_sans(
    config: &ServerConfig,
    normalized_public_url: Option<&str>,
) -> Vec<String> {
    let mut sans = BTreeSet::new();
    sans.insert("localhost".to_owned());
    sans.insert("127.0.0.1".to_owned());
    sans.insert("::1".to_owned());

    insert_bind_ip(&mut sans, config.relay_quic_bind.ip());
    insert_bind_ip(&mut sans, config.relay_bind.ip());

    // 反向代理或多出口部署会把 QAD 主机与中继 URL 主机分开，自签证书必须同时覆盖两者，
    // 否则客户端按 `nat_discovery.qad.host` 建连时 TLS 校验必然失败。
    if let Some(host) = config.public_relay_quic_host.as_deref() {
        insert_advertised_host(&mut sans, host);
    }

    if let Some(raw_url) = normalized_public_url
        && let Ok(parsed) = Url::parse(raw_url)
        && let Some(host) = parsed.host_str()
    {
        insert_advertised_host(&mut sans, host);
    }

    sans.into_iter().collect()
}

/// 并入已校验的对外主机；URL 的 IPv6 主机带方括号，配置字段也可能保留方括号书写形式。
fn insert_advertised_host(sans: &mut BTreeSet<String>, host: &str) {
    let stripped = host.trim().trim_start_matches('[').trim_end_matches(']');
    if !stripped.is_empty() {
        sans.insert(stripped.to_owned());
    }
}

/// 当监听地址为具体单播/环回 IP（非 `0.0.0.0` / `::`）时将其纳入 SAN 集合。
fn insert_bind_ip(sans: &mut BTreeSet<String>, ip: IpAddr) {
    if !ip.is_unspecified() {
        sans.insert(ip.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 规范化 SAN 主机集合必须统一 IP 字面量、域名大小写、末尾根点与方括号 IPv6。
    #[test]
    fn san_host_normalization_matches_tls_host_semantics() {
        assert_eq!(
            normalize_san_host("LOCALHOST."),
            Some("localhost".to_owned())
        );
        assert_eq!(
            normalize_san_host("[2001:0db8::1]"),
            Some("2001:db8::1".to_owned())
        );
        assert_eq!(
            normalize_san_host("::ffff:127.0.0.1"),
            Some("127.0.0.1".to_owned())
        );
        assert_eq!(normalize_san_host("   "), None);
    }

    /// 自签证书按规范化集合判定覆盖；外部自管证书（None）保持兼容放行。
    #[test]
    fn health_cert_covers_normalized_hosts_and_keeps_custom_cert_compatible() {
        let mut hosts = BTreeSet::new();
        hosts.insert("relay.example.com".to_owned());
        hosts.insert("127.0.0.1".to_owned());
        hosts.insert("2001:db8::1".to_owned());
        let auto = QadHealthCert {
            cert_pem: Some("pem".to_owned()),
            covered_san_hosts: Some(hosts),
        };
        assert!(auto.has_verified_sans());
        assert!(auto.covers_host("RELAY.EXAMPLE.COM."));
        assert!(auto.covers_host("127.0.0.1"));
        assert!(auto.covers_host("[2001:db8::1]"));
        assert!(!auto.covers_host("192.168.1.100"));
        assert!(!auto.covers_host("nndesk.lan"));

        let custom = QadHealthCert {
            cert_pem: Some("pem".to_owned()),
            covered_san_hosts: None,
        };
        assert!(!custom.has_verified_sans());
        assert!(custom.covers_host("any.external.example"));
    }
}
