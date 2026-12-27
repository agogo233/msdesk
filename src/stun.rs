//! 内置 STUN 服务：默认双端口 Basic RFC 5389 模式，可选 4-socket 完整 RFC 5780 模式。
//!
//! 设计约束与取舍：
//! - Basic 单 IP 双端口模式（默认）：收到带 `CHANGE-REQUEST (0x0003)` 变更标志的请求时返回
//!   RFC 5389/5780 `420 Unknown Attribute` 并列出 `0x0003`，绝不静默丢弃或伪造同 IP 假响应；
//!   `supports_rfc5780` 始终保持 `false`。
//! - 完整 RFC 5780 模式（配置 `stun_alt_ip`）：校验两个不同单播 IP 与完全相同的双端口共 4 个套接字
//!   （A1/A2/B1/B2）**全部**绑定并启动后才宣告 `supports_rfc5780 = true`；任意一个失败则全部释放并降级为不发布端口。
//!   支持动态缓冲处理 `PADDING (0x0026)`、`OTHER-ADDRESS (0x802C)`、`RESPONSE-ORIGIN (0x802B)` 及
//!   `CHANGE-REQUEST` 的 `change_ip (0x04)` / `change_port (0x02)` 跨套接字回送。
//! - 所有模式共享同一来源令牌桶限流（含 `420` 错误响应），抵御反射放大滥用。
//!
//! @author kongweiguang

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use tokio::{net::UdpSocket, task::JoinSet};
use tracing::warn;

use crate::config::{ServerConfig, validate_stun_bind_pair, validate_stun_rfc5780_config};

const COOKIE: [u8; 4] = 0x2112_A442_u32.to_be_bytes();
const HEADER: usize = 20;
const MAX_BASIC_REQUEST: usize = 548;
/// Full RFC 5780 模式允许带 `PADDING (0x0026)` 的 MTU 级请求，避免固定 128B 缓冲区截断。
const MAX_FULL_REQUEST: usize = 1500;
const MAX_RESPONSE: usize = 68;
const MAX_UNKNOWN_ATTRIBUTES: usize = 8;
const MAX_IPS: usize = 4096;

const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_SUCCESS: u16 = 0x0101;
const STUN_BINDING_ERROR: u16 = 0x0111;

const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_CHANGE_REQUEST: u16 = 0x0003;
const ATTR_ERROR_CODE: u16 = 0x0009;
const ATTR_UNKNOWN_ATTRIBUTES: u16 = 0x000A;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const ATTR_PADDING: u16 = 0x0026;
const ATTR_RESPONSE_PORT: u16 = 0x0027;
const ATTR_RESPONSE_ORIGIN: u16 = 0x802B;
const ATTR_OTHER_ADDRESS: u16 = 0x802C;

const CHANGE_IP_FLAG: u8 = 0x04;
const CHANGE_PORT_FLAG: u8 = 0x02;

// 每 12.5ms 补充 1 个令牌（80 次/秒），突发 160 次，满桶恢复仍需 2 秒。
// 多个客户端共享同一 CGNAT 公网 IP 或单客户端同时探测双端口时，旧版 40 突发容易误伤；
// 另一方面固定上限与 4096 桶表仍将内存、响应尺寸和单源速率限制在可控范围。
const TOKEN_INTERVAL: Duration = Duration::from_micros(12_500);
const BURST: u32 = 160;

/// 解析后的合法 Binding 请求元数据。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedBindingRequest {
    pub(crate) transaction: [u8; 12],
    /// `CHANGE-REQUEST` 低位标志（仅保留 `CHANGE_IP_FLAG | CHANGE_PORT_FLAG`）。
    pub(crate) change_flags: u8,
    /// 请求是否携带 `CHANGE-REQUEST` 属性。
    pub(crate) has_change_request: bool,
    /// 请求中的 `PADDING (0x0026)` 值长度，用于在 Full RFC 5780 响应中回传。
    pub(crate) padding_len: Option<usize>,
    /// `RESPONSE-PORT` 与 `PADDING` 互斥，即使未知属性列表已满也必须保留此状态。
    pub(crate) has_response_port: bool,
    /// 仅保存有限个不同的强制属性，避免错误响应随请求无限增长。
    pub(crate) unknown_required_attrs: Vec<u16>,
}

/// 套接字由同一任务持有，确保限流和多端口生命周期一致。
#[derive(Default)]
pub struct EmbeddedStun {
    ports: Option<[u16; 2]>,
    supports_rfc5780: bool,
    tasks: JoinSet<()>,
}

impl EmbeddedStun {
    /// 启动内置 STUN：未配置 `stun_alt_ip` 时启动 Basic 双端口；配置时要求 4 个套接字全部就绪，
    /// 任意失败均释放已有套接字并保持 `ports = None, supports_rfc5780 = false`。
    pub async fn start(config: &ServerConfig) -> Self {
        let mut service = Self::default();
        // STUN 生命周期独立于内置 Relay：只要未显式禁用且绑定校验通过即提供服务。
        if config.disable_embedded_stun {
            return service;
        }
        if let Err(error) = validate_stun_bind_pair(config.stun_bind, config.stun_alt_bind) {
            warn!(%error, primary = %config.stun_bind, secondary = %config.stun_alt_bind, "内置 STUN 绑定地址无法由单个对外主机通告，已跳过启动");
            return service;
        }

        match validate_stun_rfc5780_config(config) {
            Ok(Some((primary_ip, secondary_ip, _))) => {
                let quad = async {
                    let a1 = bind(config.stun_bind).await?;
                    let a2 = bind(config.stun_alt_bind).await?;
                    let ports = [a1.local_addr()?.port(), a2.local_addr()?.port()];
                    if ports[0] == ports[1] {
                        return Err(io::Error::other("RFC 5780 需要两个不同的 STUN 端口"));
                    }
                    let b1 = bind(SocketAddr::new(secondary_ip, ports[0])).await?;
                    let b2 = bind(SocketAddr::new(secondary_ip, ports[1])).await?;
                    let addrs = [
                        a1.local_addr()?,
                        a2.local_addr()?,
                        b1.local_addr()?,
                        b2.local_addr()?,
                    ];
                    if addrs[0].ip().to_canonical() != primary_ip
                        || addrs[1].ip().to_canonical() != primary_ip
                        || addrs[2].ip().to_canonical() != secondary_ip
                        || addrs[3].ip().to_canonical() != secondary_ip
                        || addrs[0].port() != addrs[2].port()
                        || addrs[1].port() != addrs[3].port()
                    {
                        return Err(io::Error::other(
                            "RFC 5780 四个套接字必须绑定到两个不同单播 IP 的完全相同端口对",
                        ));
                    }
                    Ok(([a1, a2, b1, b2], addrs, ports))
                }
                .await;
                match quad {
                    Ok((sockets, addrs, ports)) => {
                        service.ports = Some(ports);
                        service.supports_rfc5780 = true;
                        service.tasks.spawn(serve_rfc5780(sockets, addrs));
                    }
                    Err(error) => {
                        warn!(
                            %error,
                            primary = %config.stun_bind,
                            secondary = %config.stun_alt_bind,
                            alt_ip = %secondary_ip,
                            "内置 STUN 4-socket RFC 5780 启动失败，已拒绝降级通告"
                        );
                    }
                }
                return service;
            }
            Ok(None) => {}
            Err(error) => {
                warn!(%error, "内置 STUN RFC 5780 配置无效，已跳过启动");
                return service;
            }
        }

        let pair = async {
            let primary = bind(config.stun_bind).await?;
            let secondary = bind(config.stun_alt_bind).await?;
            let ports = [primary.local_addr()?.port(), secondary.local_addr()?.port()];
            if ports[0] == ports[1] {
                return Err(io::Error::other("健康接口需要两个不同的 STUN 端口"));
            }
            Ok((primary, secondary, ports))
        }
        .await;
        match pair {
            Ok((primary, secondary, ports)) => {
                service.ports = Some(ports);
                service.supports_rfc5780 = false;
                service.tasks.spawn(serve_basic(primary, secondary));
            }
            Err(error) => {
                warn!(%error, primary = %config.stun_bind, secondary = %config.stun_alt_bind, "内置 STUN 启动失败")
            }
        }
        service
    }

    /// 顺序始终为主、备，返回系统实际端口以支持临时绑定。
    pub fn ports(&self) -> Option<[u16; 2]> {
        self.ports
    }

    /// 仅当 4 个 RFC 5780 套接字全部绑定并启动时返回 `true`。
    pub fn supports_rfc5780(&self) -> bool {
        self.supports_rfc5780
    }

    /// 每个数据报独立处理，可直接取消接收并等待任务释放套接字。
    pub async fn shutdown(mut self) {
        if tokio::time::timeout(Duration::from_secs(1), self.tasks.shutdown())
            .await
            .is_err()
        {
            warn!("等待 STUN 套接字释放超时");
        }
    }
}

/// 在交给接收循环前设置平台选项，确保失效对端的 ICMP 通知互不干扰。
async fn bind(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address).await?;
    #[cfg(windows)]
    {
        use std::{os::windows::io::AsRawSocket, ptr};
        use windows_sys::Win32::Networking::WinSock::{
            SIO_UDP_CONNRESET, WSAGetLastError, WSAIoctl,
        };
        let disabled = 0u32;
        let mut returned = 0;
        // SAFETY: 同步调用期间套接字及输入输出变量均有效，不使用重叠 I/O。
        if unsafe {
            WSAIoctl(
                socket.as_raw_socket() as usize,
                SIO_UDP_CONNRESET,
                (&raw const disabled).cast(),
                size_of_val(&disabled) as u32,
                ptr::null_mut(),
                0,
                &raw mut returned,
                ptr::null_mut(),
                None,
            )
        } != 0
        {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
    }
    Ok(socket)
}

/// 统一处理接收错误，忽略瞬态错误并在严重错误时短暂退避避免空转。
fn is_transient_recv_error(err: &io::Error) -> bool {
    #[cfg(windows)]
    if err.raw_os_error() == Some(windows_sys::Win32::Networking::WinSock::WSAEMSGSIZE) {
        return true;
    }
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionRefused
    )
}

/// Basic 双端口与完整模式共用属性错误判断，确保限流后再回包。
async fn serve_basic(primary: UdpSocket, secondary: UdpSocket) {
    let mut primary_buf = [0; MAX_BASIC_REQUEST + 1];
    let mut secondary_buf = [0; MAX_BASIC_REQUEST + 1];
    let mut limiter = Limiter::default();
    loop {
        let (received, socket, packet) = tokio::select! {
            result = primary.recv_from(&mut primary_buf) => (result, &primary, &primary_buf),
            result = secondary.recv_from(&mut secondary_buf) => (result, &secondary, &secondary_buf),
        };
        let (size, peer) = match received {
            Ok(received) => received,
            Err(err) if is_transient_recv_error(&err) => continue,
            Err(error) => {
                warn!(%error, "STUN 接收失败，稍后重试");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Some(req) = parse_binding_request(&packet[..size], MAX_BASIC_REQUEST) else {
            continue;
        };
        if !limiter.allow(peer.ip(), Instant::now()) {
            continue;
        }
        if let Some(reply) = binding_request_error(&req, true) {
            let _ = socket.send_to(&reply, peer).await;
        } else {
            let mut reply = [0; MAX_RESPONSE];
            let len = encode_basic_response(&mut reply, &req.transaction, peer);
            let _ = socket.send_to(&reply[..len], peer).await;
        }
    }
}

/// 完整 RFC 5780 四套接字模式接收循环。
///
/// 索引布局：`0 = (A, p1)`, `1 = (A, p2)`, `2 = (B, p1)`, `3 = (B, p2)`。
/// 异或 bit1（`0x02`）切换 IP，异或 bit0（`0x01`）切换端口，`rx_idx ^ 3` 即为相对原目标的 `OTHER-ADDRESS`。
/// 属性错误使用接收套接字回复，避免无效请求中的 `CHANGE-REQUEST` 改变响应来源。
async fn serve_rfc5780(sockets: [UdpSocket; 4], addrs: [SocketAddr; 4]) {
    let mut bufs = [
        vec![0u8; MAX_FULL_REQUEST + 1],
        vec![0u8; MAX_FULL_REQUEST + 1],
        vec![0u8; MAX_FULL_REQUEST + 1],
        vec![0u8; MAX_FULL_REQUEST + 1],
    ];
    let mut limiter = Limiter::default();
    loop {
        let [b0, b1, b2, b3] = &mut bufs;
        let (rx_idx, received) = tokio::select! {
            result = sockets[0].recv_from(b0) => (0usize, result),
            result = sockets[1].recv_from(b1) => (1usize, result),
            result = sockets[2].recv_from(b2) => (2usize, result),
            result = sockets[3].recv_from(b3) => (3usize, result),
        };
        let (size, peer) = match received {
            Ok(received) => received,
            Err(err) if is_transient_recv_error(&err) => continue,
            Err(error) => {
                warn!(%error, "STUN RFC 5780 接收失败，稍后重试");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Some(req) = parse_binding_request(&bufs[rx_idx][..size], MAX_FULL_REQUEST) else {
            continue;
        };
        if !limiter.allow(peer.ip(), Instant::now()) {
            continue;
        }
        if let Some(reply) = binding_request_error(&req, false) {
            let _ = sockets[rx_idx].send_to(&reply, peer).await;
            continue;
        }
        let tx_idx = select_tx_socket_index(rx_idx, req.change_flags);
        let other_idx = rx_idx ^ 3;
        let reply = encode_rfc5780_response(
            &req.transaction,
            peer,
            addrs[tx_idx],
            addrs[other_idx],
            req.padding_len,
        );
        let _ = sockets[tx_idx].send_to(&reply, peer).await;
    }
}

/// 根据接收套接字索引与 `CHANGE-REQUEST` 标志计算实际回包套接字索引。
pub(crate) const fn select_tx_socket_index(rx_idx: usize, change_flags: u8) -> usize {
    let flip_ip = if (change_flags & CHANGE_IP_FLAG) != 0 {
        2
    } else {
        0
    };
    let flip_port = if (change_flags & CHANGE_PORT_FLAG) != 0 {
        1
    } else {
        0
    };
    rx_idx ^ flip_ip ^ flip_port
}

/// 严格校验报文并收集有限的未知强制属性；可选属性不影响兼容性。
pub(crate) fn parse_binding_request(
    packet: &[u8],
    max_request_len: usize,
) -> Option<ParsedBindingRequest> {
    if !(HEADER..=max_request_len).contains(&packet.len()) {
        return None;
    }
    if u16::from_be_bytes([packet[0], packet[1]]) != STUN_BINDING_REQUEST || packet[4..8] != COOKIE
    {
        return None;
    }
    let body_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    if body_len != packet.len() - HEADER || !body_len.is_multiple_of(4) {
        return None;
    }
    let mut attrs = &packet[HEADER..];
    let mut has_change_request = false;
    let mut change_flags = 0u8;
    let mut padding_len = None;
    let mut has_response_port = false;
    let mut unknown_required_attrs = Vec::new();
    while !attrs.is_empty() {
        let attr_type = u16::from_be_bytes(attrs.get(0..2)?.try_into().ok()?);
        let length = usize::from(u16::from_be_bytes(attrs.get(2..4)?.try_into().ok()?));
        let value = attrs.get(4..4 + length)?;
        if attr_type == ATTR_CHANGE_REQUEST {
            // RFC 5780 规定 CHANGE-REQUEST 固定为 4 字节，异常长度视为畸形请求丢弃。
            if length != 4 {
                return None;
            }
            has_change_request = true;
            change_flags = value[3] & (CHANGE_IP_FLAG | CHANGE_PORT_FLAG);
        } else if attr_type == ATTR_PADDING {
            padding_len = Some(length);
        } else if attr_type < 0x8000 {
            has_response_port |= attr_type == ATTR_RESPONSE_PORT;
            if !unknown_required_attrs.contains(&attr_type) {
                // 优先保留 RESPONSE-PORT，即使此前已有过多未知属性。
                if unknown_required_attrs.len() == MAX_UNKNOWN_ATTRIBUTES
                    && attr_type == ATTR_RESPONSE_PORT
                {
                    unknown_required_attrs.pop();
                }
                if unknown_required_attrs.len() < MAX_UNKNOWN_ATTRIBUTES {
                    unknown_required_attrs.push(attr_type);
                }
            }
        }
        attrs = attrs.get(4 + length.next_multiple_of(4)..)?;
    }
    let transaction: [u8; 12] = packet[8..HEADER].try_into().ok()?;
    Some(ParsedBindingRequest {
        transaction,
        change_flags,
        has_change_request,
        padding_len,
        has_response_port,
        unknown_required_attrs,
    })
}

/// 编码单个地址族属性（`MAPPED-ADDRESS`、`XOR-MAPPED-ADDRESS`、`RESPONSE-ORIGIN` 或 `OTHER-ADDRESS`）。
fn append_addr_attr(
    out: &mut Vec<u8>,
    attr_type: u16,
    addr: SocketAddr,
    transaction: &[u8; 12],
    xored: bool,
) {
    let mut raw_ip = [0u8; 16];
    let (family, ip_len) = match addr.ip().to_canonical() {
        IpAddr::V4(ip) => {
            raw_ip[..4].copy_from_slice(&ip.octets());
            (1u8, 4usize)
        }
        IpAddr::V6(ip) => {
            raw_ip = ip.octets();
            (2u8, 16usize)
        }
    };
    let val_len = 4 + ip_len;
    out.extend_from_slice(&attr_type.to_be_bytes());
    out.extend_from_slice(&(val_len as u16).to_be_bytes());
    out.push(0);
    out.push(family);
    let mut port_bytes = addr.port().to_be_bytes();
    if xored {
        port_bytes[0] ^= COOKIE[0];
        port_bytes[1] ^= COOKIE[1];
    }
    out.extend_from_slice(&port_bytes);
    if xored {
        for (byte, mask) in raw_ip[..ip_len]
            .iter_mut()
            .zip(COOKIE.iter().chain(transaction))
        {
            *byte ^= mask;
        }
    }
    out.extend_from_slice(&raw_ip[..ip_len]);
}

/// 编码 Basic 模式响应（仅含 `XOR-MAPPED-ADDRESS` 与 `MAPPED-ADDRESS`，兼容旧客户端与既有长度断言）。
fn encode_basic_response(
    reply: &mut [u8; MAX_RESPONSE],
    transaction: &[u8; 12],
    peer: SocketAddr,
) -> usize {
    let mut out = Vec::with_capacity(MAX_RESPONSE);
    out.extend_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&COOKIE);
    out.extend_from_slice(transaction);
    append_addr_attr(&mut out, ATTR_XOR_MAPPED_ADDRESS, peer, transaction, true);
    append_addr_attr(&mut out, ATTR_MAPPED_ADDRESS, peer, transaction, false);
    let body_len = (out.len() - HEADER) as u16;
    out[2..4].copy_from_slice(&body_len.to_be_bytes());
    reply[..out.len()].copy_from_slice(&out);
    out.len()
}

/// 编码 Full RFC 5780 响应；回传零填充并按地址属性的实际大小限制总长度，避免超过接收上限。
pub(crate) fn encode_rfc5780_response(
    transaction: &[u8; 12],
    peer: SocketAddr,
    response_origin: SocketAddr,
    other_addr: SocketAddr,
    padding_len: Option<usize>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&COOKIE);
    out.extend_from_slice(transaction);
    append_addr_attr(&mut out, ATTR_XOR_MAPPED_ADDRESS, peer, transaction, true);
    append_addr_attr(&mut out, ATTR_MAPPED_ADDRESS, peer, transaction, false);
    append_addr_attr(
        &mut out,
        ATTR_RESPONSE_ORIGIN,
        response_origin,
        transaction,
        false,
    );
    append_addr_attr(&mut out, ATTR_OTHER_ADDRESS, other_addr, transaction, false);
    if let Some(requested_len) = padding_len {
        // 属性头和对齐字节也占用报文空间；IPv4 与 IPv6 地址属性长度不同。
        let max_pad = MAX_FULL_REQUEST.saturating_sub(out.len() + 4) & !3;
        let len = requested_len.min(max_pad);
        out.extend_from_slice(&ATTR_PADDING.to_be_bytes());
        out.extend_from_slice(&(len as u16).to_be_bytes());
        out.resize(out.len() + len.next_multiple_of(4), 0);
    }
    let body_len = (out.len() - HEADER) as u16;
    out[2..4].copy_from_slice(&body_len.to_be_bytes());
    out
}

/// 在两种模式中统一错误优先级；关键属性优先进入有限的 420 列表。
fn binding_request_error(req: &ParsedBindingRequest, basic: bool) -> Option<Vec<u8>> {
    if req.has_response_port && req.padding_len.is_some() {
        return Some(encode_binding_error(&req.transaction, None));
    }
    if !req.has_response_port
        && !(basic && req.has_change_request)
        && req.unknown_required_attrs.is_empty()
    {
        return None;
    }
    let mut unknown = Vec::with_capacity(MAX_UNKNOWN_ATTRIBUTES);
    if basic && req.has_change_request {
        unknown.push(ATTR_CHANGE_REQUEST);
    }
    if req.has_response_port {
        unknown.push(ATTR_RESPONSE_PORT);
    }
    for &kind in &req.unknown_required_attrs {
        if unknown.len() == MAX_UNKNOWN_ATTRIBUTES {
            break;
        }
        if !unknown.contains(&kind) {
            unknown.push(kind);
        }
    }
    Some(encode_binding_error(&req.transaction, Some(&unknown)))
}

/// 编码 400 或 420；未知属性按实际数量对齐，且由调用方限制其个数。
fn encode_binding_error(transaction: &[u8; 12], unknown_attrs: Option<&[u16]>) -> Vec<u8> {
    let (number, reason): (u8, &[u8]) = if unknown_attrs.is_some() {
        (20, b"Unknown Attribute")
    } else {
        (0, b"Bad Request")
    };
    let err_val_len = 4 + reason.len();
    let err_padded = err_val_len.next_multiple_of(4);
    let mut out = Vec::with_capacity(HEADER + 4 + err_padded + 4 + MAX_UNKNOWN_ATTRIBUTES * 2);
    out.extend_from_slice(&STUN_BINDING_ERROR.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&COOKIE);
    out.extend_from_slice(transaction);

    out.extend_from_slice(&ATTR_ERROR_CODE.to_be_bytes());
    out.extend_from_slice(&(err_val_len as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 4, number]);
    out.extend_from_slice(reason);
    out.resize(out.len() + (err_padded - err_val_len), 0);

    if let Some(attrs) = unknown_attrs {
        out.extend_from_slice(&ATTR_UNKNOWN_ATTRIBUTES.to_be_bytes());
        let len = attrs.len() * 2;
        out.extend_from_slice(&(len as u16).to_be_bytes());
        for attr in attrs {
            out.extend_from_slice(&attr.to_be_bytes());
        }
        out.resize(out.len() + (len.next_multiple_of(4) - len), 0);
    }

    let body_len = (out.len() - HEADER) as u16;
    out[2..4].copy_from_slice(&body_len.to_be_bytes());
    out
}

#[derive(Default)]
struct Limiter {
    full_at: HashMap<IpAddr, Instant>,
    last_sweep: Option<Instant>,
}

impl Limiter {
    /// 以恢复满桶的时刻记录已消费额度；满表时至多每秒回收一次已满桶，保留活跃来源的欠额。
    fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let ip = ip.to_canonical();
        if self.full_at.len() == MAX_IPS && !self.full_at.contains_key(&ip) {
            if self
                .last_sweep
                .is_none_or(|last| now - last >= Duration::from_secs(1))
            {
                self.full_at.retain(|_, full| *full > now);
                self.last_sweep = Some(now);
            }
            if self.full_at.len() == MAX_IPS {
                return false;
            }
        }
        let full = self.full_at.entry(ip).or_insert(now);
        let next = (*full).max(now) + TOKEN_INTERVAL;
        if next > now + TOKEN_INTERVAL * BURST {
            return false;
        }
        *full = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    /// 固定时钟精确检查跨地址表示共享的突发令牌，以及逐个补充的边界。
    #[test]
    fn canonical_bucket_refills_one_token_at_a_time() {
        let mut limiter = Limiter::default();
        let now = Instant::now();
        let ip = Ipv4Addr::LOCALHOST;
        for _ in 0..BURST {
            assert!(limiter.allow(ip.into(), now));
        }
        let mapped = ip.to_ipv6_mapped().into();
        let just_before = now + TOKEN_INTERVAL - Duration::from_nanos(1);
        assert!(!limiter.allow(mapped, just_before));
        assert!(limiter.allow(mapped, now + TOKEN_INTERVAL));
        assert!(!limiter.allow(ip.into(), now + TOKEN_INTERVAL));
    }

    /// 满表时拒绝新来源，等桶恢复后再回收，避免伪造来源挤掉仍欠额的桶。
    #[test]
    fn capped_table_reclaims_only_full_buckets() {
        let mut limiter = Limiter::default();
        let now = Instant::now();
        let active = Ipv4Addr::UNSPECIFIED.into();
        for _ in 0..BURST {
            assert!(limiter.allow(active, now));
        }
        for index in 1..MAX_IPS {
            assert!(limiter.allow(Ipv4Addr::from(index as u32).into(), now));
        }
        let extra = Ipv4Addr::BROADCAST.into();
        assert!(!limiter.allow(extra, now));
        assert_eq!(limiter.full_at.len(), MAX_IPS);
        let later = now + Duration::from_secs(1);
        assert!(limiter.allow(extra, later));
        assert_eq!(limiter.full_at.len(), 2);
        let refilled = (Duration::from_secs(1).as_nanos() / TOKEN_INTERVAL.as_nanos()) as u32;
        assert_eq!(refilled, 80);
        for _ in 0..refilled {
            assert!(limiter.allow(active, later));
        }
        assert!(!limiter.allow(active, later));
    }

    /// 验证 `CHANGE-REQUEST`、`PADDING` 与畸形长度解析边界。
    #[test]
    fn parses_change_request_padding_and_rejects_malformed() {
        let tx = [9u8; 12];
        let mut req = Vec::new();
        req.extend_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
        req.extend_from_slice(&0u16.to_be_bytes());
        req.extend_from_slice(&COOKIE);
        req.extend_from_slice(&tx);
        // CHANGE-REQUEST (change_ip + change_port)
        req.extend_from_slice(&ATTR_CHANGE_REQUEST.to_be_bytes());
        req.extend_from_slice(&4u16.to_be_bytes());
        req.extend_from_slice(&[0, 0, 0, CHANGE_IP_FLAG | CHANGE_PORT_FLAG]);
        // PADDING (900 bytes, well over Basic 548B limit)
        req.extend_from_slice(&ATTR_PADDING.to_be_bytes());
        req.extend_from_slice(&900u16.to_be_bytes());
        req.resize(req.len() + 900, 0xAA);
        let body_len = (req.len() - HEADER) as u16;
        req[2..4].copy_from_slice(&body_len.to_be_bytes());

        assert!(parse_binding_request(&req, MAX_BASIC_REQUEST).is_none());
        let parsed = parse_binding_request(&req, MAX_FULL_REQUEST).expect("valid full request");
        assert!(parsed.has_change_request);
        assert_eq!(parsed.change_flags, CHANGE_IP_FLAG | CHANGE_PORT_FLAG);
        assert_eq!(parsed.padding_len, Some(900));

        // 畸形 CHANGE-REQUEST（长度非 4）必须被拒绝。
        let mut bad_cr = Vec::new();
        bad_cr.extend_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
        bad_cr.extend_from_slice(&12u16.to_be_bytes());
        bad_cr.extend_from_slice(&COOKIE);
        bad_cr.extend_from_slice(&tx);
        bad_cr.extend_from_slice(&ATTR_CHANGE_REQUEST.to_be_bytes());
        bad_cr.extend_from_slice(&8u16.to_be_bytes());
        bad_cr.extend_from_slice(&[0; 8]);
        assert!(parse_binding_request(&bad_cr, MAX_FULL_REQUEST).is_none());
    }

    /// 超过上限时仍须识别末尾的 RESPONSE-PORT，且互斥属性优先产生 400。
    #[test]
    fn required_attributes_are_bounded_and_bad_request_takes_precedence() {
        let tx = [7u8; 12];
        let mut req = Vec::new();
        req.extend_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
        req.extend_from_slice(&0u16.to_be_bytes());
        req.extend_from_slice(&COOKIE);
        req.extend_from_slice(&tx);
        for kind in [
            0x002a,
            0x002a,
            0x8022,
            0x8028,
            0x80ff,
            0x0030,
            0x0031,
            0x0032,
            0x0033,
            0x0034,
            0x0035,
            0x0036,
            0x0037,
            ATTR_RESPONSE_PORT,
        ] {
            req.extend_from_slice(&kind.to_be_bytes());
            req.extend_from_slice(&0u16.to_be_bytes());
        }
        req.extend_from_slice(&ATTR_CHANGE_REQUEST.to_be_bytes());
        req.extend_from_slice(&4u16.to_be_bytes());
        req.extend_from_slice(&[0, 0, 0, 6]);
        let body_len = (req.len() - HEADER) as u16;
        req[2..4].copy_from_slice(&body_len.to_be_bytes());
        let parsed = parse_binding_request(&req, MAX_FULL_REQUEST).unwrap();
        assert!(parsed.has_response_port);
        assert!(parsed.has_change_request);
        assert_eq!(parsed.unknown_required_attrs.len(), MAX_UNKNOWN_ATTRIBUTES);
        assert!(parsed.unknown_required_attrs.contains(&ATTR_RESPONSE_PORT));
        assert_eq!(
            parsed
                .unknown_required_attrs
                .iter()
                .filter(|&&kind| kind == 0x002a)
                .count(),
            1
        );
        assert!(
            parsed
                .unknown_required_attrs
                .iter()
                .all(|&kind| kind < 0x8000)
        );
        for basic in [false, true] {
            let err = binding_request_error(&parsed, basic).unwrap();
            assert_eq!(&err[26..28], &[4, 20]);
            assert!(err.len() <= MAX_RESPONSE);
        }

        req.extend_from_slice(&ATTR_PADDING.to_be_bytes());
        req.extend_from_slice(&0u16.to_be_bytes());
        let body_len = (req.len() - HEADER) as u16;
        req[2..4].copy_from_slice(&body_len.to_be_bytes());
        let parsed = parse_binding_request(&req, MAX_FULL_REQUEST).unwrap();
        for basic in [false, true] {
            let err = binding_request_error(&parsed, basic).unwrap();
            assert_eq!(&err[26..28], &[4, 0]);
            assert_eq!(&err[28..39], b"Bad Request");
            assert_eq!(err.len(), 40);
        }
    }

    /// 验证 4-socket 索引映射与 `420` / Full RFC 5780 线缆编码。
    #[test]
    fn encodes_420_error_and_rfc5780_socket_selection() {
        assert_eq!(select_tx_socket_index(0, 0), 0);
        assert_eq!(select_tx_socket_index(0, CHANGE_PORT_FLAG), 1);
        assert_eq!(select_tx_socket_index(0, CHANGE_IP_FLAG), 2);
        assert_eq!(
            select_tx_socket_index(0, CHANGE_IP_FLAG | CHANGE_PORT_FLAG),
            3
        );
        assert_eq!(
            select_tx_socket_index(3, CHANGE_IP_FLAG | CHANGE_PORT_FLAG),
            0
        );

        let tx = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let err = encode_binding_error(&tx, Some(&[ATTR_CHANGE_REQUEST]));
        assert_eq!(&err[0..2], &STUN_BINDING_ERROR.to_be_bytes());
        assert_eq!(&err[8..20], &tx);
        // ERROR-CODE class=4, number=20
        assert_eq!(&err[20..22], &ATTR_ERROR_CODE.to_be_bytes());
        assert_eq!(&err[26..28], &[4, 20]);
        // UNKNOWN-ATTRIBUTES 列出 0x0003
        let unk_offset = 20 + 4 + 24;
        assert_eq!(
            &err[unk_offset..unk_offset + 2],
            &ATTR_UNKNOWN_ATTRIBUTES.to_be_bytes()
        );
        assert_eq!(
            &err[unk_offset + 4..unk_offset + 6],
            &ATTR_CHANGE_REQUEST.to_be_bytes()
        );

        let peer = SocketAddr::from(([203, 0, 113, 10], 45678));
        let origin = SocketAddr::from(([198, 51, 100, 2], 3479));
        let other = SocketAddr::from(([198, 51, 100, 2], 3479));
        let full = encode_rfc5780_response(&tx, peer, origin, other, None);
        assert_eq!(&full[0..2], &STUN_BINDING_SUCCESS.to_be_bytes());
        assert_eq!(
            usize::from(u16::from_be_bytes([full[2], full[3]])),
            full.len() - HEADER
        );
    }

    /// 两种地址族使用不同的地址属性长度；填充须保持四字节对齐并服从完整报文上限。
    #[test]
    fn rfc5780_padding_respects_alignment_and_response_limit() {
        let tx = [0u8; 12];
        for addr in [
            SocketAddr::from(([127, 0, 0, 1], 3478)),
            SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 3478)),
        ] {
            let base = encode_rfc5780_response(&tx, addr, addr, addr, None);
            let max_pad = (MAX_FULL_REQUEST - base.len() - 4) & !3;
            for (requested, expected) in [
                (0, 0),
                (1, 1),
                (3, 3),
                (600, 600),
                (max_pad - 1, max_pad - 1),
                (usize::MAX, max_pad),
            ] {
                let response = encode_rfc5780_response(&tx, addr, addr, addr, Some(requested));
                assert_eq!(
                    response.len(),
                    base.len() + 4 + expected.next_multiple_of(4)
                );
                assert!(response.len() <= MAX_FULL_REQUEST);
                assert_eq!(
                    usize::from(u16::from_be_bytes([response[2], response[3]])),
                    response.len() - HEADER
                );
                assert_eq!(
                    &response[base.len()..base.len() + 2],
                    &ATTR_PADDING.to_be_bytes()
                );
                assert_eq!(
                    usize::from(u16::from_be_bytes([
                        response[base.len() + 2],
                        response[base.len() + 3],
                    ])),
                    expected
                );
                assert!(response[base.len() + 4..].iter().all(|&byte| byte == 0));
            }
        }
    }
}
