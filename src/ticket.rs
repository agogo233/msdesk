//! `nnd1:` 协助分享票据编解码、智能口令拆分与浏览器持久化 Ed25519 身份派生。
//!
//! 设计原因：与 `nndesk-application` 中的 `ShareTicket` JSON 线缆格式保持 100% 字节级兼容，
//! 而不依赖 `nndesk-application`（避免拖入 tokio/I/O 依赖）；支持直接粘贴微信/飞书发来的
//! 完整分享口令并按字符边界安全提取 `nnd1:...` 与 6 位 PIN。
//!
//! @author kongweiguang

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use iroh::SecretKey;
use nndesk_domain::{DeviceOs, EndpointIdentity};
use serde::{Deserialize, Serialize};

/// NNDesk 去中心化远程协助票据前缀（与桌面/移动端共享唯一格式）。
pub const SHARE_TICKET_PREFIX: &str = "nnd1:";

/// 节点寻址结构，与 `nndesk_application::ports::transport::PeerAddress` 字段严格一致。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebPeerAddress {
    pub endpoint_id: EndpointIdentity,
    #[serde(default)]
    pub direct_addrs: Vec<String>,
    #[serde(default)]
    pub relay_url: Option<String>,
}

/// 分享票据结构，与 `nndesk_application::directory::ShareTicket` 字段严格一致。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebShareTicket {
    pub address: WebPeerAddress,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub os: Option<DeviceOs>,
}

/// 智能口令解析结果：分离出目标（`nnd1:...` 票据或裸 `EndpointId`）、可选 6 位 PIN 与解码后的票据。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ParsedShareInput {
    pub target: String,
    pub pin: Option<String>,
    pub ticket: Option<WebShareTicket>,
}

impl WebShareTicket {
    /// 将分享票据编码为 URL-safe Base64 无填充的 `nnd1:<payload>` 字符串。
    pub fn encode(&self) -> Result<String, String> {
        let json = serde_json::to_vec(self).map_err(|err| format!("序列化分享票据失败：{err}"))?;
        Ok(format!(
            "{SHARE_TICKET_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(json)
        ))
    }

    /// 解析 `nnd1:<payload>` 分享票据，并再次校验 `EndpointIdentity` 领域不变量。
    pub fn decode(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let Some(encoded) = trimmed.strip_prefix(SHARE_TICKET_PREFIX) else {
            return Err("分享票据必须以 nnd1: 开头".to_owned());
        };
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|err| format!("分享票据 Base64 格式错误：{err}"))?;
        let ticket: Self =
            serde_json::from_slice(&bytes).map_err(|err| format!("分享票据内容无效：{err}"))?;
        EndpointIdentity::parse(ticket.address.endpoint_id.as_str())
            .map_err(|err| format!("分享票据内节点 ID 无效：{err}"))?;
        Ok(ticket)
    }
}

/// 智能解析用户粘贴的远程协助文本（支持 `nnd1:...` 票据、裸 `EndpointId` 或带验证码的完整口令）。
///
/// 约束：全部基于 UTF-8 字符边界定位，安全处理中文全角冒号/空格/换行，绝不发生字节切片 panic。
pub fn parse_assist_share_input(raw: &str) -> ParsedShareInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedShareInput {
            target: String::new(),
            pin: None,
            ticket: None,
        };
    }

    if let Some(start) = trimmed.find(SHARE_TICKET_PREFIX) {
        let rest = &trimmed[start..];
        let ticket_len = rest
            .char_indices()
            .take_while(|(_, ch)| is_ticket_char(*ch))
            .last()
            .map(|(idx, ch)| idx + ch.len_utf8())
            .unwrap_or(0);
        if ticket_len > SHARE_TICKET_PREFIX.len() {
            let ticket_str = rest[..ticket_len].to_owned();
            let surrounding = format!("{} {}", &trimmed[..start], &rest[ticket_len..]);
            let pin = extract_pin_from_text(&surrounding);
            let ticket = WebShareTicket::decode(&ticket_str).ok();
            return ParsedShareInput {
                target: ticket_str,
                pin,
                ticket,
            };
        }
    }

    let pin = extract_pin_from_text(trimmed);
    let target = if pin.is_some() {
        extract_endpoint_candidate(trimmed).unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };

    ParsedShareInput {
        target,
        pin,
        ticket: None,
    }
}

/// 由 32 字节密钥种子构造 `iroh::SecretKey` 并返回十六进制表示，用于持久化浏览器身份。
pub fn secret_key_from_hex(secret_hex: &str) -> Result<SecretKey, String> {
    let raw = hex::decode(secret_hex.trim())
        .map_err(|err| format!("Ed25519 私钥十六进制格式错误：{err}"))?;
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| "Ed25519 私钥长度必须为 32 字节（64 位十六进制）".to_owned())?;
    Ok(SecretKey::from_bytes(&bytes))
}

/// 生成全新的 32 字节全熵密码学随机 Ed25519 私钥（64 位小写十六进制）。
///
/// 设计原因：采集 3 组 UUIDv4（共 366 bit CSPRNG 随机熵，自动复用原生与 wasm32 的 `crypto.getRandomValues`）
/// 经 BLAKE3 压缩为均匀 256-bit 种子，消除直接拼接 UUIDv4 遗留的固定版本/变体位偏差。
pub fn generate_secret_key_hex() -> String {
    let mut raw = [0u8; 48];
    raw[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[16..32].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[32..48].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let seed = *blake3::hash(&raw).as_bytes();
    let sk = SecretKey::from_bytes(&seed);
    hex::encode(sk.to_bytes())
}

/// 从十六进制 Ed25519 私钥派生标准 64 字符 `EndpointId` 公钥字符串。
pub fn public_endpoint_id_from_secret(secret_hex: &str) -> Result<String, String> {
    let sk = secret_key_from_hex(secret_hex)?;
    Ok(sk.public().to_string())
}

/// 判断字符是否属于 `nnd1:...` 有效载荷字符集。
fn is_ticket_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_' | '.' | '+' | '/' | '=')
}

/// 从分享口令文本中提取 6 位数字验证码（先匹配中英文标签，再匹配分组 `NNN NNN` 或独立 6 位数字）。
fn extract_pin_from_text(text: &str) -> Option<String> {
    for label in ["验证码", "PIN", "pin", "Pin", "口令", "密码"] {
        if let Some(pos) = text.find(label) {
            let tail = &text[pos + label.len()..];
            let mut digits = String::with_capacity(6);
            let mut started = false;
            for ch in tail.chars() {
                if ch.is_ascii_digit() {
                    started = true;
                    digits.push(ch);
                    if digits.len() == 6 {
                        return Some(digits);
                    }
                } else if (!started && (ch.is_whitespace() || matches!(ch, ':' | '：' | '=' | '-')))
                    || (started && (ch == ' ' || ch == '-'))
                {
                    continue;
                } else {
                    break;
                }
            }
        }
    }

    let tokens: Vec<&str> = text
        .split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    ':' | '：' | ',' | '，' | ';' | '；' | '(' | ')' | '（' | '）'
                )
        })
        .filter(|tok| !tok.is_empty())
        .collect();

    for window in tokens.windows(2) {
        if window[0].len() == 3
            && window[1].len() == 3
            && window[0].bytes().all(|b| b.is_ascii_digit())
            && window[1].bytes().all(|b| b.is_ascii_digit())
        {
            return Some(format!("{}{}", window[0], window[1]));
        }
    }

    for token in tokens {
        if token.len() == 6 && token.bytes().all(|b| b.is_ascii_digit()) {
            return Some(token.to_owned());
        }
    }
    None
}

/// 从含验证码的文本中提取最像 `EndpointId`（64 位十六进制或合法 `EndpointIdentity`）的目标 token。
fn extract_endpoint_candidate(text: &str) -> Option<String> {
    text.split(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '：' | ',' | '，' | ';' | '；'))
        .find(|tok| {
            tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit())
                || (tok.len() >= 16
                    && tok.len() <= 128
                    && !tok.bytes().all(|b| b.is_ascii_digit())
                    && EndpointIdentity::parse(tok).is_ok())
        })
        .map(str::to_owned)
}
