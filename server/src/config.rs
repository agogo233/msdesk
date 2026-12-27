//! 服务端启动配置：统一合并 CLI 参数、环境变量与可选 TOML 配置文件并执行启动前强校验。
//!
//! 优先级从高到低：命令行参数 > 环境变量（`NNDESK_SERVER_*`）> TOML 配置文件 > 安全默认值。
//!
//! @author kongweiguang

use std::{
    collections::HashSet,
    fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{domain::IpCidr, error::ServerError};

/// 默认 HTTP API 监听地址。
pub const DEFAULT_HTTP_BIND: &str = "0.0.0.0:18080";
/// 默认内置 Iroh Relay 监听地址。
pub const DEFAULT_RELAY_BIND: &str = "0.0.0.0:18443";
/// 默认内置 Iroh Relay QUIC 地址发现（QAD）UDP 监听地址。
pub const DEFAULT_RELAY_QUIC_BIND: &str = "0.0.0.0:19000";
/// 默认内置 Iroh Relay QUIC 地址发现（QAD）UDP 端口。
pub const DEFAULT_RELAY_QUIC_PORT: u16 = 19000;
/// 默认内置 STUN 主 UDP 端口。
pub const DEFAULT_STUN_PORT: u16 = 19001;
/// 默认内置 STUN 备用 UDP 端口。
pub const DEFAULT_STUN_ALT_PORT: u16 = 19002;
/// 默认外部中继通告新鲜度上限（秒）：超过该时长未收到心跳即视为失联，健康检查回退内置中继。
pub const DEFAULT_RELAY_ANNOUNCEMENT_TTL_SECS: u64 = 120;
/// 默认家宽中继设备镜像同步间隔（秒）。
pub const DEFAULT_RELAY_MIRROR_INTERVAL_SECS: u64 = 30;
/// 默认数据目录（存放 SQLite 数据库文件与自动签发的 QAD 证书）。
pub const DEFAULT_DATA_DIR: &str = "./data";
/// 默认设备在线心跳有效期（秒）。
pub const DEFAULT_HEARTBEAT_TTL_SECS: u64 = 90;
/// 默认会话 Bearer Token 有效期（30 天）。
pub const DEFAULT_SESSION_TTL_SECS: u64 = 30 * 24 * 3600;
/// 最大允许加载的 TOML 配置文件字节数（1 MiB），防止恶意大文件消耗内存。
const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;

/// 账号注册准入模式。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum RegistrationMode {
    /// 开放自由注册。
    #[default]
    Open,
    /// 关闭注册（仅允许已有账号登录）。
    Closed,
    /// 邀请码注册（必须提供与服务端匹配的 `invite_code`）。
    Invite,
}

impl RegistrationMode {
    /// 返回面向 API 与健康检查的规范化小写字符串。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Invite => "invite",
        }
    }
}

/// 内置 Iroh Relay 访问认证模式：决定握手通过后是否对客户端做二次准入校验。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum RelayAuthMode {
    /// 不启用访问认证（默认，行为与历史版本 100% 兼容）。
    #[default]
    None,
    /// 设备目录准入：仅放行服务端设备目录中存在且所属账号未禁用的已认证端点。
    Device,
    /// 共享密钥准入：中继侧对客户端 Bearer Token 做常数时间比较（预留模式，需客户端适配）。
    Token,
}

impl RelayAuthMode {
    /// 返回面向健康检查诊断响应的规范化小写字符串。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Device => "device",
            Self::Token => "token",
        }
    }
}

/// 命令行与环境变量参数定义（`clap`）。
#[derive(Clone, Debug, Parser)]
#[command(
    name = "nndesk-server",
    version,
    about = "NNDesk 自托管账号、设备目录与内置 Iroh Relay 中继服务"
)]
pub struct CliArgs {
    /// 可选 TOML 配置文件路径。
    #[arg(long, env = "NNDESK_SERVER_CONFIG")]
    pub config: Option<PathBuf>,

    /// HTTP JSON API 监听地址（默认 0.0.0.0:18080）。
    #[arg(long, env = "NNDESK_SERVER_BIND")]
    pub bind: Option<SocketAddr>,

    /// 执行一次本地 `/api/v1/health` 健康探针后退出（仅命令行标志，用于容器 HEALTHCHECK）。
    #[arg(long, default_value_t = false)]
    pub healthcheck: bool,

    /// 数据目录路径，存放 SQLite 数据库（默认 ./data）。
    #[arg(long, env = "NNDESK_SERVER_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// 内置 Iroh Relay 监听地址（默认 0.0.0.0:18443）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_BIND")]
    pub relay_bind: Option<SocketAddr>,

    /// 对外通告的中继地址（如 https://relay.example.com）；未填时按内置中继地址自动推导。
    #[arg(long, env = "NNDESK_SERVER_PUBLIC_RELAY_URL")]
    pub public_relay_url: Option<String>,

    /// 对外通告的 STUN 主机名或 IP；未填时回退为中继 URL 主机名。
    #[arg(long, env = "NNDESK_SERVER_PUBLIC_STUN_HOST")]
    pub public_stun_host: Option<String>,

    /// 对外通告的 STUN 端口列表（`主端口,备用端口`）；未填时回退为实际监听端口。
    #[arg(long, env = "NNDESK_SERVER_PUBLIC_STUN_PORTS", value_delimiter = ',')]
    pub public_stun_ports: Vec<u16>,

    /// 对外通告的 QAD 主机名或 IP；未填时回退为中继 URL 主机名。
    #[arg(long, env = "NNDESK_SERVER_PUBLIC_RELAY_QUIC_HOST")]
    pub public_relay_quic_host: Option<String>,

    /// 对外通告的 QAD UDP 端口；未填时回退为实际监听端口。
    #[arg(long, env = "NNDESK_SERVER_PUBLIC_RELAY_QUIC_PORT")]
    pub public_relay_quic_port: Option<u16>,

    /// 额外的外部 STUN 发现站点（格式 `id=host:port1,port2`，可重复或分号分隔）。
    #[arg(
        long = "extra-stun-site",
        env = "NNDESK_SERVER_EXTRA_STUN_SITES",
        value_delimiter = ';',
        value_name = "ID=HOST:PORT1,PORT2"
    )]
    pub extra_stun_sites: Vec<String>,

    /// 禁用内置 Iroh Relay（仅使用外部独立中继并通过 `--public-relay-url` 通告）。
    #[arg(
        long,
        env = "NNDESK_SERVER_DISABLE_EMBEDDED_RELAY",
        default_value_t = false
    )]
    pub disable_embedded_relay: bool,

    /// 内置 Iroh Relay QUIC 地址发现（QAD）UDP 监听地址（默认 0.0.0.0:19000）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_QUIC_BIND")]
    pub relay_quic_bind: Option<SocketAddr>,

    /// STUN 主 UDP 地址，端口 0 由系统分配。
    #[arg(long, env = "NNDESK_SERVER_STUN_BIND")]
    pub stun_bind: Option<SocketAddr>,

    /// STUN 备用 UDP 地址，用于比较同一客户端的两次映射。
    #[arg(long, env = "NNDESK_SERVER_STUN_ALT_BIND")]
    pub stun_alt_bind: Option<SocketAddr>,

    /// 可选的第二单播 IP，用于启用 4-socket 完整 RFC 5780 模式（与 `stun_bind`/`stun_alt_bind` 共享同一端口对）。
    #[arg(long, env = "NNDESK_SERVER_STUN_ALT_IP")]
    pub stun_alt_ip: Option<IpAddr>,

    /// 关闭两个 STUN 监听端口。
    #[arg(long, env = "NNDESK_SERVER_DISABLE_EMBEDDED_STUN", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub disable_embedded_stun: Option<bool>,

    /// 禁用内置 Iroh Relay 的 QUIC/UDP 地址发现（QAD）服务。
    #[arg(
        long,
        env = "NNDESK_SERVER_DISABLE_RELAY_QUIC",
        default_value_t = false
    )]
    pub disable_relay_quic: bool,

    /// 自定义 QUIC QAD 服务使用的 TLS 证书链 PEM 路径（须与 `--relay-tls-key` 成对配置）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_TLS_CERT")]
    pub relay_tls_cert: Option<PathBuf>,

    /// 自定义 QUIC QAD 服务使用的 TLS 私钥 PEM 路径（须与 `--relay-tls-cert` 成对配置）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_TLS_KEY")]
    pub relay_tls_key: Option<PathBuf>,

    /// 账号注册模式：open / closed / invite。
    #[arg(long, env = "NNDESK_SERVER_REGISTRATION_MODE", value_enum)]
    pub registration_mode: Option<RegistrationMode>,

    /// 邀请注册模式（`invite`）下校验的邀请码。
    #[arg(long, env = "NNDESK_SERVER_INVITE_CODE", hide_env_values = true)]
    pub invite_code: Option<String>,

    /// 内置 Iroh Relay 访问认证模式：none / device / token（默认 none，行为与历史完全兼容）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_AUTH", value_enum)]
    pub relay_auth: Option<RelayAuthMode>,

    /// `token` 认证模式下校验的中继访问共享密钥（仅服务端内部使用，绝不对外下发）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_AUTH_TOKEN", hide_env_values = true)]
    pub relay_auth_token: Option<String>,

    /// 中继管理令牌：`/api/v1/relay/announce` 与 `/api/v1/relay/devices-snapshot` 的 Bearer 鉴权凭据，
    /// 家宽中继实例镜像同步亦使用同一令牌访问主服务端。
    #[arg(long, env = "NNDESK_SERVER_RELAY_ADMIN_TOKEN", hide_env_values = true)]
    pub relay_admin_token: Option<String>,

    /// 启用家宽中继设备镜像同步（本实例作为中继侧，周期性拉取主服务端设备快照）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_MIRROR", default_value_t = false)]
    pub relay_mirror: bool,

    /// 设备镜像同步源（主服务端基址，如 `https://server.example.com`）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_MIRROR_URL")]
    pub relay_mirror_url: Option<String>,

    /// 设备镜像同步间隔秒数（默认 30，最小 10）。
    #[arg(long, env = "NNDESK_SERVER_RELAY_MIRROR_INTERVAL_SECS")]
    pub relay_mirror_interval_secs: Option<u64>,

    /// 外部中继通告新鲜度上限（秒，默认 120）：超时未收到上报则健康检查回退内置中继。
    #[arg(long, env = "NNDESK_SERVER_RELAY_ANNOUNCEMENT_TTL_SECS")]
    pub relay_announcement_ttl_secs: Option<u64>,

    /// 设备在线判定心跳超时（秒，默认 90）。
    #[arg(long, env = "NNDESK_SERVER_HEARTBEAT_TTL_SECS")]
    pub heartbeat_ttl_secs: Option<u64>,

    /// 登录会话 Token 有效期（秒，默认 2592000 即 30 天）。
    #[arg(long, env = "NNDESK_SERVER_SESSION_TTL_SECS")]
    pub session_ttl_secs: Option<u64>,

    /// 可信反向代理 IP 或 CIDR 列表（可重复传参或逗号分隔），仅命中时信任 `X-Forwarded-For` / `X-Real-IP`。
    #[arg(
        long = "trusted-proxy",
        env = "NNDESK_SERVER_TRUSTED_PROXIES",
        value_delimiter = ','
    )]
    pub trusted_proxies: Vec<IpCidr>,

    /// 零安装 Web 主控端静态文件目录（挂载于 `/web/`；未配置时自动探测 `./web` 与 `../nndesk-web/dist`）。
    #[arg(long, env = "NNDESK_SERVER_WEB_DIR")]
    pub web_dir: Option<PathBuf>,

    /// 允许跨域访问 `/api/v1/*` 的前端源站（如 `https://web.example.com` 或 `*`，可重复传参或逗号分隔）。
    #[arg(
        long = "cors-allow-origin",
        env = "NNDESK_SERVER_CORS_ALLOW_ORIGINS",
        value_delimiter = ','
    )]
    pub cors_allow_origins: Vec<String>,

    /// 管理后台令牌（`/api/v1/admin/*` 与 `/admin/` 的 `X-Admin-Token` 校验值，须为强随机值）。
    ///
    /// 未配置时管理界面与管理 API 全部 404（fail-closed），不影响正常服务。
    #[arg(long, env = "NNDESK_SERVER_ADMIN_TOKEN", hide_env_values = true)]
    pub admin_token: Option<String>,
}

/// 额外外部 STUN 发现站点的显式配置，供双公网 IP 等多出口部署通告观测点。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StunSiteConfig {
    pub id: String,
    pub host: String,
    pub ports: [u16; 2],
    #[serde(default)]
    pub supports_rfc5780: bool,
}

/// 可选 TOML 配置文件结构，全部字段均为可选以便按需覆盖。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub stun_bind: Option<SocketAddr>,
    pub stun_alt_bind: Option<SocketAddr>,
    pub stun_alt_ip: Option<IpAddr>,
    pub disable_embedded_stun: Option<bool>,
    pub bind: Option<SocketAddr>,
    pub data_dir: Option<PathBuf>,
    pub relay_bind: Option<SocketAddr>,
    pub public_relay_url: Option<String>,
    pub public_stun_host: Option<String>,
    pub public_stun_ports: Option<Vec<u16>>,
    pub public_relay_quic_host: Option<String>,
    pub public_relay_quic_port: Option<u16>,
    pub extra_stun_sites: Option<Vec<StunSiteConfig>>,
    pub disable_embedded_relay: Option<bool>,
    pub relay_quic_bind: Option<SocketAddr>,
    pub disable_relay_quic: Option<bool>,
    pub relay_tls_cert: Option<PathBuf>,
    pub relay_tls_key: Option<PathBuf>,
    pub registration_mode: Option<RegistrationMode>,
    pub invite_code: Option<String>,
    pub relay_auth: Option<RelayAuthMode>,
    pub relay_auth_token: Option<String>,
    pub relay_admin_token: Option<String>,
    pub relay_mirror: Option<bool>,
    pub relay_mirror_url: Option<String>,
    pub relay_mirror_interval_secs: Option<u64>,
    pub relay_announcement_ttl_secs: Option<u64>,
    pub heartbeat_ttl_secs: Option<u64>,
    pub session_ttl_secs: Option<u64>,
    pub trusted_proxies: Option<Vec<IpCidr>>,
    pub web_dir: Option<PathBuf>,
    pub cors_allow_origins: Option<Vec<String>>,
    pub admin_token: Option<String>,
}

/// 经合并与校验后的最终服务端不可变运行配置。
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub stun_bind: SocketAddr,
    pub stun_alt_bind: SocketAddr,
    pub stun_alt_ip: Option<IpAddr>,
    pub disable_embedded_stun: bool,
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub relay_bind: SocketAddr,
    pub public_relay_url: Option<String>,
    pub public_stun_host: Option<String>,
    pub public_stun_ports: Option<[u16; 2]>,
    pub public_relay_quic_host: Option<String>,
    pub public_relay_quic_port: Option<u16>,
    pub extra_stun_sites: Vec<StunSiteConfig>,
    pub disable_embedded_relay: bool,
    pub relay_quic_bind: SocketAddr,
    pub disable_relay_quic: bool,
    pub relay_tls_cert: Option<PathBuf>,
    pub relay_tls_key: Option<PathBuf>,
    pub registration_mode: RegistrationMode,
    pub invite_code: Option<String>,
    pub relay_auth: RelayAuthMode,
    pub relay_auth_token: Option<String>,
    pub relay_admin_token: Option<String>,
    pub relay_mirror: bool,
    pub relay_mirror_url: Option<String>,
    pub relay_mirror_interval: Duration,
    pub relay_announcement_ttl: Duration,
    pub heartbeat_ttl: Duration,
    pub session_ttl: Duration,
    pub trusted_proxies: Vec<IpCidr>,
    pub web_dir: Option<PathBuf>,
    pub cors_allow_origins: Vec<String>,
    /// 管理后台令牌；`None` 表示禁用管理界面与管理 API（全部 404，fail-closed）。
    pub admin_token: Option<String>,
}

impl Default for ServerConfig {
    /// 默认开启内置发现服务，使客户端可从健康接口取得可用端口。
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 18080)),
            data_dir: PathBuf::from(DEFAULT_DATA_DIR),
            relay_bind: SocketAddr::from(([0, 0, 0, 0], 18443)),
            stun_bind: SocketAddr::from(([0, 0, 0, 0], DEFAULT_STUN_PORT)),
            stun_alt_bind: SocketAddr::from(([0, 0, 0, 0], DEFAULT_STUN_ALT_PORT)),
            stun_alt_ip: None,
            disable_embedded_stun: false,
            public_relay_url: None,
            public_stun_host: None,
            public_stun_ports: None,
            public_relay_quic_host: None,
            public_relay_quic_port: None,
            extra_stun_sites: Vec::new(),
            disable_embedded_relay: false,
            relay_quic_bind: SocketAddr::from(([0, 0, 0, 0], DEFAULT_RELAY_QUIC_PORT)),
            disable_relay_quic: false,
            relay_tls_cert: None,
            relay_tls_key: None,
            registration_mode: RegistrationMode::Open,
            invite_code: None,
            relay_auth: RelayAuthMode::None,
            relay_auth_token: None,
            relay_admin_token: None,
            relay_mirror: false,
            relay_mirror_url: None,
            relay_mirror_interval: Duration::from_secs(DEFAULT_RELAY_MIRROR_INTERVAL_SECS),
            relay_announcement_ttl: Duration::from_secs(DEFAULT_RELAY_ANNOUNCEMENT_TTL_SECS),
            heartbeat_ttl: Duration::from_secs(DEFAULT_HEARTBEAT_TTL_SECS),
            session_ttl: Duration::from_secs(DEFAULT_SESSION_TTL_SECS),
            trusted_proxies: Vec::new(),
            web_dir: None,
            cors_allow_origins: Vec::new(),
            admin_token: None,
        }
    }
}

impl ServerConfig {
    /// 合并 CLI、环境变量和 TOML 后统一校验，使跨来源配置遵循同一组约束。
    pub fn from_cli(cli: CliArgs) -> Result<Self, ServerError> {
        let file_cfg = match cli.config {
            Some(ref path) => load_file_config(path)?,
            None => FileConfig::default(),
        };

        let defaults = Self::default();
        let bind = cli.bind.or(file_cfg.bind).unwrap_or(defaults.bind);
        let data_dir = cli
            .data_dir
            .or(file_cfg.data_dir)
            .unwrap_or(defaults.data_dir);
        let relay_bind = cli
            .relay_bind
            .or(file_cfg.relay_bind)
            .unwrap_or(defaults.relay_bind);
        let public_relay_url = cli
            .public_relay_url
            .or(file_cfg.public_relay_url)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(|value| validate_relay_url_str(&value))
            .transpose()?;
        let public_stun_host = normalize_optional_host(
            cli.public_stun_host.or(file_cfg.public_stun_host),
            "public_stun_host",
        )?;
        let public_stun_ports = normalize_optional_stun_ports(
            if !cli.public_stun_ports.is_empty() {
                Some(cli.public_stun_ports)
            } else {
                file_cfg.public_stun_ports
            },
            "public_stun_ports",
        )?;
        let public_relay_quic_host = normalize_optional_host(
            cli.public_relay_quic_host
                .or(file_cfg.public_relay_quic_host),
            "public_relay_quic_host",
        )?;
        let public_relay_quic_port = cli
            .public_relay_quic_port
            .or(file_cfg.public_relay_quic_port);
        let extra_stun_sites = if !cli.extra_stun_sites.is_empty() {
            cli.extra_stun_sites
                .iter()
                .map(|spec| parse_extra_stun_site(spec))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            file_cfg
                .extra_stun_sites
                .unwrap_or_default()
                .into_iter()
                .map(normalize_stun_site_config)
                .collect::<Result<Vec<_>, _>>()?
        };
        let disable_embedded_relay =
            cli.disable_embedded_relay || file_cfg.disable_embedded_relay.unwrap_or(false);
        let relay_quic_bind = cli
            .relay_quic_bind
            .or(file_cfg.relay_quic_bind)
            .unwrap_or(defaults.relay_quic_bind);
        let disable_relay_quic =
            cli.disable_relay_quic || file_cfg.disable_relay_quic.unwrap_or(false);
        let relay_tls_cert = cli.relay_tls_cert.or(file_cfg.relay_tls_cert);
        let relay_tls_key = cli.relay_tls_key.or(file_cfg.relay_tls_key);
        let registration_mode = cli
            .registration_mode
            .or(file_cfg.registration_mode)
            .unwrap_or(defaults.registration_mode);
        let invite_code = cli
            .invite_code
            .or(file_cfg.invite_code)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let relay_auth = cli
            .relay_auth
            .or(file_cfg.relay_auth)
            .unwrap_or(defaults.relay_auth);
        let relay_auth_token = cli
            .relay_auth_token
            .or(file_cfg.relay_auth_token)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let relay_admin_token = cli
            .relay_admin_token
            .or(file_cfg.relay_admin_token)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let relay_mirror = cli.relay_mirror || file_cfg.relay_mirror.unwrap_or(false);
        let relay_mirror_url = cli
            .relay_mirror_url
            .or(file_cfg.relay_mirror_url)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let relay_mirror_interval_secs = cli
            .relay_mirror_interval_secs
            .or(file_cfg.relay_mirror_interval_secs)
            .unwrap_or(DEFAULT_RELAY_MIRROR_INTERVAL_SECS);
        let relay_announcement_ttl_secs = cli
            .relay_announcement_ttl_secs
            .or(file_cfg.relay_announcement_ttl_secs)
            .unwrap_or(DEFAULT_RELAY_ANNOUNCEMENT_TTL_SECS);
        let heartbeat_ttl_secs = cli
            .heartbeat_ttl_secs
            .or(file_cfg.heartbeat_ttl_secs)
            .unwrap_or(DEFAULT_HEARTBEAT_TTL_SECS);
        let session_ttl_secs = cli
            .session_ttl_secs
            .or(file_cfg.session_ttl_secs)
            .unwrap_or(DEFAULT_SESSION_TTL_SECS);
        let trusted_proxies = if !cli.trusted_proxies.is_empty() {
            cli.trusted_proxies
        } else {
            file_cfg.trusted_proxies.unwrap_or_default()
        };
        let web_dir = cli.web_dir.or(file_cfg.web_dir);
        let raw_cors = if !cli.cors_allow_origins.is_empty() {
            cli.cors_allow_origins
        } else {
            file_cfg.cors_allow_origins.unwrap_or_default()
        };
        let cors_allow_origins = normalize_cors_allow_origins(&raw_cors)?;
        // 管理令牌与邀请码同惯例：去空白并过滤空串（空值等价于未配置，管理界面保持 fail-closed）。
        let admin_token = cli
            .admin_token
            .or(file_cfg.admin_token)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let config = Self {
            stun_bind: cli
                .stun_bind
                .or(file_cfg.stun_bind)
                .unwrap_or(defaults.stun_bind),
            stun_alt_bind: cli
                .stun_alt_bind
                .or(file_cfg.stun_alt_bind)
                .unwrap_or(defaults.stun_alt_bind),
            stun_alt_ip: cli.stun_alt_ip.or(file_cfg.stun_alt_ip),
            disable_embedded_stun: cli
                .disable_embedded_stun
                .or(file_cfg.disable_embedded_stun)
                .unwrap_or(false),
            bind,
            data_dir,
            relay_bind,
            public_relay_url,
            public_stun_host,
            public_stun_ports,
            public_relay_quic_host,
            public_relay_quic_port,
            extra_stun_sites,
            disable_embedded_relay,
            relay_quic_bind,
            disable_relay_quic,
            relay_tls_cert,
            relay_tls_key,
            registration_mode,
            invite_code,
            relay_auth,
            relay_auth_token,
            relay_admin_token,
            relay_mirror,
            relay_mirror_url,
            relay_mirror_interval: Duration::from_secs(relay_mirror_interval_secs),
            relay_announcement_ttl: Duration::from_secs(relay_announcement_ttl_secs),
            heartbeat_ttl: Duration::from_secs(heartbeat_ttl_secs),
            session_ttl: Duration::from_secs(session_ttl_secs),
            trusted_proxies,
            web_dir,
            cors_allow_origins,
            admin_token,
        };
        config.validate()?;
        Ok(config)
    }

    /// 提前拒绝互斥配置，保留双端口 0 供系统分别分配空闲端口。
    pub fn validate(&self) -> Result<(), ServerError> {
        // 内置 STUN 已与内置中继解耦，只要未显式禁用 STUN 就必须在启动前确认双端口绑定
        // 仍能被 `nat_discovery` 的单个主机条目通告。
        if !self.disable_embedded_stun {
            validate_stun_bind_pair(self.stun_bind, self.stun_alt_bind)?;
            validate_stun_rfc5780_config(self)?;
        }
        if let Some(raw_url) = &self.public_relay_url {
            validate_relay_url_str(raw_url)?;
        }
        if let Some(host) = &self.public_stun_host {
            normalize_advertised_host(host, "public_stun_host")?;
        }
        if let Some(ports) = &self.public_stun_ports {
            validate_stun_ports(*ports, "public_stun_ports")?;
        }
        if let Some(host) = &self.public_relay_quic_host {
            normalize_advertised_host(host, "public_relay_quic_host")?;
        }
        if self.public_relay_quic_port == Some(0) {
            return Err(ServerError::Config(
                "public_relay_quic_port 不能为 0".to_owned(),
            ));
        }
        let mut extra_ids = HashSet::new();
        for site in &self.extra_stun_sites {
            let id = validate_stun_site_id(&site.id)?;
            if id == "embedded" {
                return Err(ServerError::Config(
                    "extra_stun_sites 的 id 不能占用保留值 `embedded`".to_owned(),
                ));
            }
            if !extra_ids.insert(id.to_owned()) {
                return Err(ServerError::Config(format!(
                    "extra_stun_sites 存在重复 id `{id}`"
                )));
            }
            normalize_advertised_host(&site.host, "extra_stun_sites.host")?;
            validate_stun_ports(site.ports, "extra_stun_sites.ports")?;
        }
        if self.relay_tls_cert.is_some() != self.relay_tls_key.is_some() {
            return Err(ServerError::Config(
                "自定义 Relay TLS 证书与私钥（--relay-tls-cert / --relay-tls-key）必须成对配置或同时省略"
                    .to_owned(),
            ));
        }
        if self.registration_mode == RegistrationMode::Invite
            && self
                .invite_code
                .as_deref()
                .is_none_or(|code| code.trim().is_empty())
        {
            return Err(ServerError::Config(
                "注册模式为 invite 时必须配置非空 --invite-code".to_owned(),
            ));
        }
        if self.relay_auth == RelayAuthMode::Token && self.relay_auth_token.is_none() {
            return Err(ServerError::Config(
                "中继认证模式为 token 时必须配置非空 --relay-auth-token".to_owned(),
            ));
        }
        if self.relay_mirror {
            let Some(url) = self.relay_mirror_url.as_deref() else {
                return Err(ServerError::Config(
                    "启用 --relay-mirror 时必须配置 --relay-mirror-url（主服务端基址）".to_owned(),
                ));
            };
            let parsed = Url::parse(url).map_err(|err| {
                ServerError::Config(format!("relay-mirror-url 非法 `{url}`：{err}"))
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ServerError::Config(format!(
                    "relay-mirror-url 必须为 http:// 或 https:// 地址：`{url}`"
                )));
            }
            if self.relay_admin_token.is_none() {
                return Err(ServerError::Config(
                    "启用 --relay-mirror 时必须配置 --relay-admin-token（访问主服务端快照端点的凭据）"
                        .to_owned(),
                ));
            }
            if !(10..=3600).contains(&self.relay_mirror_interval.as_secs()) {
                return Err(ServerError::Config(
                    "relay-mirror-interval-secs 必须在 10 到 3600 秒之间".to_owned(),
                ));
            }
        }
        if !(10..=3600).contains(&self.relay_announcement_ttl.as_secs()) {
            return Err(ServerError::Config(
                "relay-announcement-ttl-secs 必须在 10 到 3600 秒之间".to_owned(),
            ));
        }
        let hb_secs = self.heartbeat_ttl.as_secs();
        if !(1..=86_400).contains(&hb_secs) {
            return Err(ServerError::Config(
                "heartbeat_ttl_secs 必须在 1 到 86400 秒之间".to_owned(),
            ));
        }
        let session_secs = self.session_ttl.as_secs();
        if !(60..=365 * 24 * 3600).contains(&session_secs) {
            return Err(ServerError::Config(
                "session_ttl_secs 必须在 60 秒到 365 天之间".to_owned(),
            ));
        }
        for origin in &self.cors_allow_origins {
            validate_cors_origin_str(origin)?;
        }
        Ok(())
    }

    /// 返回 SQLite 数据库文件路径（`<data_dir>/nndesk-server.db`）。
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("nndesk-server.db")
    }
}

/// 规范化可选的外部通告主机名：忽略空白/空串，其余按主机名规则校验并去除 IPv6 方括号。
fn normalize_optional_host(
    raw: Option<String>,
    field: &'static str,
) -> Result<Option<String>, ServerError> {
    let Some(trimmed) = raw
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    normalize_advertised_host(&trimmed, field).map(Some)
}

/// 校验对外通告主机名/裸 IP 值，返回可直接写入 JSON 发现响应的裸主机串。
///
/// 端口一律由独立字段承载，因此这里同时拒绝 `host:port`、未指定地址（`0.0.0.0` / `::`）
/// 与非法方括号；裸 IPv6 仍按 `IpAddr` 解析通过，避免把 `2001:db8::1` 误判为端口。
fn normalize_advertised_host(raw: &str, field: &'static str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    let bracketed = trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']');
    let host = if bracketed {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    if host.is_empty()
        || host.len() > 255
        || host.bytes().any(|b| {
            b.is_ascii_whitespace()
                || b.is_ascii_control()
                || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@' | b',')
        })
    {
        return Err(ServerError::Config(format!(
            "{field} 不是合法的对外通告主机名或 IP：`{raw}`"
        )));
    }
    // 先按 IP 解析：通配地址对外不可达，且 IPv4 映射写法需要归一化为客户端可直连的裸地址。
    if let Ok(ip) = host.parse::<IpAddr>() {
        let canonical = ip.to_canonical();
        if canonical.is_unspecified() {
            return Err(ServerError::Config(format!(
                "{field} 不能使用未指定地址（0.0.0.0 或 ::）：`{raw}`"
            )));
        }
        return Ok(canonical.to_string());
    }
    if host.contains(':') {
        return Err(ServerError::Config(format!(
            "{field} 不能包含端口或非法 IPv6 地址，端口请使用独立配置项：`{raw}`"
        )));
    }
    if bracketed {
        return Err(ServerError::Config(format!(
            "{field} 的方括号只用于 IPv6 字面量：`{raw}`"
        )));
    }
    Ok(host.to_owned())
}

/// 校验内置 STUN 双监听地址能否由同一个对外主机同时提供。
///
/// `nat_discovery` 的内置站点只有一个 `host` 与两个 `ports`，客户端会在同一主机上比较两次映射；
/// 两个不同的具体绑定 IP 或相同的固定端口都无法用该条目表达，必须在打开套接字前拒绝，
/// 否则运行期只能静默丢弃 STUN，健康检查却仍可能给出不可用发现信息。
pub fn validate_stun_bind_pair(bind: SocketAddr, alt: SocketAddr) -> Result<(), ServerError> {
    if bind.port() != 0 && bind.port() == alt.port() {
        return Err(ServerError::Config(format!(
            "--stun-bind 与 --stun-alt-bind 不能使用相同的固定端口 `{}`，双端口观测需要两个不同端口",
            bind.port()
        )));
    }
    let (primary, secondary) = (bind.ip().to_canonical(), alt.ip().to_canonical());
    if !primary.is_unspecified() && !secondary.is_unspecified() && primary != secondary {
        return Err(ServerError::Config(format!(
            "--stun-bind（{primary}）与 --stun-alt-bind（{secondary}）不能绑定不同的具体 IP，\
             单个 STUN 站点只能由一个对外主机通告两个端口；请改为通配地址或同一 IP"
        )));
    }
    Ok(())
}

/// 判断 IP 是否为可用于 RFC 5780 `OTHER-ADDRESS` 的具体单播地址。
fn is_valid_unicast_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => !v4.is_broadcast(),
        IpAddr::V6(_) => true,
    }
}

/// 校验可选的 4-socket 完整 RFC 5780 配置。
///
/// 约束：启用 `--stun-alt-ip` 时，主 IP（`stun_bind.ip()`）与副 IP（`stun_alt_ip`）必须是
/// 同一地址族下的两个**不同具体单播 IP**，`stun_alt_bind.ip()` 若为具体 IP 则必须与主 IP 相同，
/// 且两端口要么同时为 0（由系统分配后在副 IP 精确复用同一端口对），要么互不相同且非零。
/// 这样才能保证 A1/A2/B1/B2 四个套接字拥有严格相同的端口对；公开端点的 IP、端口及实际可达性还需另行确认。
pub fn validate_stun_rfc5780_config(
    config: &ServerConfig,
) -> Result<Option<(IpAddr, IpAddr, [u16; 2])>, ServerError> {
    let Some(raw_alt_ip) = config.stun_alt_ip else {
        return Ok(None);
    };
    let primary_ip = config.stun_bind.ip().to_canonical();
    let alt_bind_ip = config.stun_alt_bind.ip().to_canonical();
    let secondary_ip = raw_alt_ip.to_canonical();

    if !is_valid_unicast_ip(primary_ip) {
        return Err(ServerError::Config(format!(
            "启用 --stun-alt-ip 时 --stun-bind 必须指定具体单播主 IP，当前为 `{primary_ip}`"
        )));
    }
    if !is_valid_unicast_ip(secondary_ip) {
        return Err(ServerError::Config(format!(
            "--stun-alt-ip 必须是具体单播 IP，当前为 `{secondary_ip}`"
        )));
    }
    if primary_ip == secondary_ip {
        return Err(ServerError::Config(format!(
            "--stun-alt-ip（{secondary_ip}）不能与 --stun-bind 主 IP（{primary_ip}）相同"
        )));
    }
    if primary_ip.is_ipv4() != secondary_ip.is_ipv4() {
        return Err(ServerError::Config(format!(
            "RFC 5780 主 IP（{primary_ip}）与 --stun-alt-ip（{secondary_ip}）必须属于相同地址族"
        )));
    }
    if alt_bind_ip != primary_ip {
        return Err(ServerError::Config(format!(
            "启用 --stun-alt-ip 时 --stun-alt-bind（{alt_bind_ip}）必须与 --stun-bind 使用相同主 IP（{primary_ip}）"
        )));
    }
    let p1 = config.stun_bind.port();
    let p2 = config.stun_alt_bind.port();
    if (p1 == 0) != (p2 == 0) {
        return Err(ServerError::Config(
            "启用 --stun-alt-ip 时 --stun-bind 与 --stun-alt-bind 端口须同时为 0 或同时为两个不同非零端口"
                .to_owned(),
        ));
    }
    if p1 != 0 && p1 == p2 {
        return Err(ServerError::Config(format!(
            "启用 --stun-alt-ip 时主备端口不能相同（`{p1}`）"
        )));
    }
    Ok(Some((primary_ip, secondary_ip, [p1, p2])))
}

/// 校验显式通告的 STUN 双端口：两个端口都必须非零且互不相同，保持双观测点语义。
fn validate_stun_ports(ports: [u16; 2], field: &'static str) -> Result<(), ServerError> {
    if ports[0] == 0 || ports[1] == 0 || ports[0] == ports[1] {
        return Err(ServerError::Config(format!(
            "{field} 必须为两个非零且互不相同的 UDP 端口"
        )));
    }
    Ok(())
}

/// 将来自 CLI/TOML 的可选端口列表规范化为固定双端口，并区分未配置与错误长度。
fn normalize_optional_stun_ports(
    raw: Option<Vec<u16>>,
    field: &'static str,
) -> Result<Option<[u16; 2]>, ServerError> {
    let Some(values) = raw else {
        return Ok(None);
    };
    let ports: [u16; 2] = values
        .as_slice()
        .try_into()
        .map_err(|_| ServerError::Config(format!("{field} 必须恰好包含两个 UDP 端口")))?;
    validate_stun_ports(ports, field)?;
    Ok(Some(ports))
}

/// 校验额外 STUN 站点标识，限制长度并拒绝空白/控制字符，防止发现契约出现不可匹配 id。
fn validate_stun_site_id(raw: &str) -> Result<&str, ServerError> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 64
        || id
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(ServerError::Config(format!(
            "extra_stun_sites.id 非法：`{raw}`"
        )));
    }
    Ok(id)
}

/// 规范化 TOML 中声明的额外 STUN 站点字段，保证后续运行期直接复用已验证字符串。
fn normalize_stun_site_config(mut site: StunSiteConfig) -> Result<StunSiteConfig, ServerError> {
    site.id = validate_stun_site_id(&site.id)?.to_owned();
    validate_stun_ports(site.ports, "extra_stun_sites.ports")?;
    site.host = normalize_advertised_host(&site.host, "extra_stun_sites.host")?;
    Ok(site)
}

/// 解析单条 CLI/环境变量站点规格 `id=host:port1,port2`，仅提供基础能力声明（默认不支持 RFC 5780）。
fn parse_extra_stun_site(spec: &str) -> Result<StunSiteConfig, ServerError> {
    let (raw_id, rest) = spec.split_once('=').ok_or_else(|| {
        ServerError::Config(format!(
            "extra_stun_site 规格必须为 `id=host:port1,port2`：`{spec}`"
        ))
    })?;
    let id = validate_stun_site_id(raw_id)?.to_owned();
    let (raw_host, raw_ports) = rest.trim().rsplit_once(':').ok_or_else(|| {
        ServerError::Config(format!("extra_stun_site 规格缺少端口列表：`{spec}`"))
    })?;
    let host = normalize_advertised_host(raw_host, "extra_stun_sites.host")?;
    let ports = raw_ports
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(|token| {
            token
                .parse::<u16>()
                .map_err(|_| ServerError::Config(format!("extra_stun_site 端口非法：`{token}`")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let ports = normalize_optional_stun_ports(Some(ports), "extra_stun_sites.ports")?
        .ok_or_else(|| ServerError::Config("extra_stun_sites.ports 不能为空".to_owned()))?;
    Ok(StunSiteConfig {
        id,
        host,
        ports,
        supports_rfc5780: false,
    })
}

/// 读取并解析 TOML 配置文件，限制最大字节数防止异常大文件撑爆内存。
fn load_file_config(path: &PathBuf) -> Result<FileConfig, ServerError> {
    let metadata = fs::metadata(path).map_err(|err| {
        ServerError::Config(format!("无法读取配置文件 `{}`：{err}", path.display()))
    })?;
    if metadata.len() > MAX_CONFIG_FILE_BYTES {
        return Err(ServerError::Config(format!(
            "配置文件 `{}` 超过 1 MiB 大小上限",
            path.display()
        )));
    }
    let content = fs::read_to_string(path).map_err(|err| {
        ServerError::Config(format!("无法读取配置文件 `{}`：{err}", path.display()))
    })?;
    toml::from_str(&content).map_err(|err| {
        ServerError::Config(format!("解析配置文件 `{}` 失败：{err}", path.display()))
    })
}

/// 校验中继 URL 必须为合法的 `http://` 或 `https://` 地址且包含有效主机名。
pub fn validate_relay_url_str(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed)
        .map_err(|err| ServerError::Config(format!("非法中继地址 `{trimmed}`：{err}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ServerError::Config(format!(
            "中继地址必须使用 http:// 或 https:// 协议：`{trimmed}`"
        )));
    }
    if parsed.host_str().is_none() {
        return Err(ServerError::Config(format!(
            "中继地址缺少主机名：`{trimmed}`"
        )));
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// 规范化并去重 CORS 允许源站列表，过滤空项并逐条执行合法性校验。
fn normalize_cors_allow_origins(raw: &[String]) -> Result<Vec<String>, ServerError> {
    let mut normalized = Vec::with_capacity(raw.len());
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let valid = validate_cors_origin_str(trimmed)?;
        if !normalized.contains(&valid) {
            normalized.push(valid);
        }
    }
    Ok(normalized)
}

/// 校验单个 CORS 允许源站：仅允许 `*` 或不带路径/查询串的标准 `http(s)://host[:port]` 源站。
pub fn validate_cors_origin_str(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed == "*" {
        return Ok("*".to_owned());
    }
    let parsed = Url::parse(trimmed)
        .map_err(|err| ServerError::Config(format!("非法 CORS 允许源站 `{raw}`：{err}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(ServerError::Config(format!(
            "CORS 允许源站必须为 `*` 或合法 `http(s)://host[:port]`：`{raw}`"
        )));
    }
    if (parsed.path() != "/" && !parsed.path().is_empty())
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ServerError::Config(format!(
            "CORS 允许源站不能包含路径、查询参数或认证信息：`{raw}`"
        )));
    }
    Ok(parsed.origin().ascii_serialization())
}
