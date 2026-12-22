//! 移动端本地 TCP 端口映射后台 `accept` 循环与 Plane 3 `PortForward` 全双工字节流桥接器：
//! - 复用 `nndesk_application::tools::port_forward::PortForwardService` 执行 `Open` / `OpenAck` 握手与 `Close` 收尾；
//! - 实时维护并发活跃连接数、累计连接数、上下行字节数与远端目标拒绝错误反馈；
//! - 规则停用或移除时通过取消令牌同步释放 `tokio::net::TcpListener` 套接字并终止全部在途子流。
//!
//! @author kongweiguang

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use nndesk_application::{
    AppError, BulkChannelKind, ports::transport::BulkStream,
    tools::port_forward::PortForwardService,
};
use nndesk_protocol::{BulkFrame, PortForwardFrame};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{runtime::MobileCoreRuntime, types::MobileToolTarget};

const TUNNEL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(6);
const TUNNEL_BRIDGE_CHUNK_BYTES: usize = 32 * 1024;
const TUNNEL_HALF_CLOSE_DRAIN: Duration = Duration::from_secs(5);
const TRAFFIC_NOTIFY_BYTES_STEP: u64 = 256 * 1024;
const TRAFFIC_NOTIFY_INTERVAL: Duration = Duration::from_millis(500);

/// 单条端口映射规则的共享实时运行指标。
#[derive(Clone)]
pub(crate) struct TunnelLiveMetrics {
    pub(crate) active_connections: Arc<AtomicU32>,
    pub(crate) total_connections: Arc<AtomicU64>,
    pub(crate) bytes_tx: Arc<AtomicU64>,
    pub(crate) bytes_rx: Arc<AtomicU64>,
    pub(crate) last_error: Arc<Mutex<Option<String>>>,
}

impl TunnelLiveMetrics {
    /// 创建归零初始化的隧道实时运行指标。
    pub(crate) fn new() -> Self {
        Self {
            active_connections: Arc::new(AtomicU32::new(0)),
            total_connections: Arc::new(AtomicU64::new(0)),
            bytes_tx: Arc::new(AtomicU64::new(0)),
            bytes_rx: Arc::new(AtomicU64::new(0)),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn set_error(&self, err: Option<String>) {
        *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = err;
    }

    pub(crate) fn error_snapshot(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// 启动本地 TCP 端口监听器后台循环所需的完整上下文。
#[derive(Clone)]
pub(crate) struct AcceptLoopContext {
    pub(crate) runtime: Arc<MobileCoreRuntime>,
    pub(crate) target: MobileToolTarget,
    pub(crate) service: Arc<PortForwardService>,
    pub(crate) rule_id: Uuid,
    pub(crate) metrics: TunnelLiveMetrics,
    pub(crate) rule_cancel: CancellationToken,
    pub(crate) on_changed: Arc<dyn Fn() + Send + Sync>,
}

/// 在 Tokio 运行时上拉起单条规则的本地 `127.0.0.1:<port>` 监听任务；`rule_cancel` 取消后立即析构 `listener` 释放端口。
pub(crate) fn spawn_tunnel_accept_loop(
    listener: TcpListener,
    ctx: AcceptLoopContext,
) -> JoinHandle<()> {
    let rt_handle = ctx.runtime.tokio_rt.handle().clone();
    let spawn_handle = rt_handle.clone();
    rt_handle.spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                _ = ctx.rule_cancel.cancelled() => break,
                res = listener.accept() => res,
            };
            let (tcp_stream, _) = match accepted {
                Ok(pair) => pair,
                Err(err) => {
                    ctx.metrics
                        .set_error(Some(format!("本地监听接收连接异常：{err}")));
                    (ctx.on_changed)();
                    tokio::select! {
                        _ = ctx.rule_cancel.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_millis(50)) => continue,
                    }
                }
            };

            let conn_ctx = ctx.clone();
            let conn_cancel = ctx.rule_cancel.child_token();

            spawn_handle.spawn(async move {
                conn_ctx
                    .metrics
                    .active_connections
                    .fetch_add(1, Ordering::AcqRel);
                conn_ctx
                    .metrics
                    .total_connections
                    .fetch_add(1, Ordering::Relaxed);
                conn_ctx.metrics.set_error(None);
                (conn_ctx.on_changed)();

                if let Err(err) =
                    handle_single_inbound_tcp(tcp_stream, &conn_ctx, conn_cancel).await
                    && !matches!(err, AppError::Cancelled(_))
                {
                    conn_ctx.metrics.set_error(Some(err.to_string()));
                }

                conn_ctx
                    .metrics
                    .active_connections
                    .fetch_sub(1, Ordering::AcqRel);
                (conn_ctx.on_changed)();
            });
        }
        drop(listener);
    })
}

/// 为单条本地入站 TCP 连接打开 Plane 3 `PortForward` 流，复用 `PortForwardService::open_tunnel` 握手并全双工桥接。
async fn handle_single_inbound_tcp(
    tcp: TcpStream,
    ctx: &AcceptLoopContext,
    cancel: CancellationToken,
) -> Result<(), AppError> {
    let stream = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled("隧道监听已停止".to_owned())),
        res = ctx.runtime.open_tool_bulk_stream(&ctx.target, BulkChannelKind::PortForward) => {
            res.map_err(|e| AppError::Transport(e.to_string()))?
        }
    };

    let handshake = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = stream.close().await;
            return Err(AppError::Cancelled("端口映射握手已取消".to_owned()));
        }
        res = tokio::time::timeout(
            TUNNEL_HANDSHAKE_TIMEOUT,
            ctx.service.open_tunnel(ctx.rule_id, stream.as_ref()),
        ) => res,
    };

    let stream_id = match handshake {
        Ok(Ok(id)) => id,
        Ok(Err(err)) => {
            let _ = stream.close().await;
            return Err(err);
        }
        Err(_) => {
            let _ = stream.close().await;
            return Err(AppError::Timeout(
                "等待远端电脑端口映射 OpenAck 握手超时".to_owned(),
            ));
        }
    };

    bridge_mobile_tcp_and_bulk(tcp, stream, stream_id, ctx, cancel).await;
    Ok(())
}

/// 全双工桥接手机本地 `TcpStream` 与 Plane 3 `BulkStream`，任一侧结束时自动通过 `PortForwardService::close_tunnel` 收尾。
async fn bridge_mobile_tcp_and_bulk(
    tcp: TcpStream,
    bulk: Box<dyn BulkStream>,
    stream_id: u64,
    ctx: &AcceptLoopContext,
    cancel: CancellationToken,
) {
    let _ = tcp.set_nodelay(true);
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let bulk: Arc<dyn BulkStream> = Arc::from(bulk);
    let rt_handle = ctx.runtime.tokio_rt.handle();

    let bridge_cancel = cancel.child_token();
    let drain_guard_cancel = bridge_cancel.child_token();
    let cancel_tx = bridge_cancel.clone();
    let cancel_rx = bridge_cancel.clone();
    let abort_on_tx = bridge_cancel.clone();
    let abort_on_rx = bridge_cancel;
    let drain_tx = drain_guard_cancel.clone();
    let drain_rx = drain_guard_cancel.clone();

    let bulk_tx = Arc::clone(&bulk);
    let svc_tx = Arc::clone(&ctx.service);
    let tx_counter = Arc::clone(&ctx.metrics.bytes_tx);
    let notify_tx = Arc::clone(&ctx.on_changed);
    let drain_rt_tx = rt_handle.clone();

    let uplink = rt_handle.spawn(async move {
        let mut buf = vec![0u8; TUNNEL_BRIDGE_CHUNK_BYTES];
        let mut pending_notify = 0u64;
        let mut last_notify = Instant::now();
        let clean_eof = loop {
            let n = tokio::select! {
                biased;
                _ = cancel_tx.cancelled() => break false,
                res = tcp_read.read(&mut buf) => match res {
                    Ok(0) => break true,
                    Err(_) => break false,
                    Ok(n) => n,
                }
            };
            if bulk_tx
                .send_frame(&BulkFrame::PortForward(PortForwardFrame::Data {
                    stream_id,
                    payload: buf[..n].to_vec(),
                }))
                .await
                .is_err()
            {
                break false;
            }
            tx_counter.fetch_add(n as u64, Ordering::Relaxed);
            pending_notify += n as u64;
            if pending_notify >= TRAFFIC_NOTIFY_BYTES_STEP
                || last_notify.elapsed() >= TRAFFIC_NOTIFY_INTERVAL
            {
                pending_notify = 0;
                last_notify = Instant::now();
                notify_tx();
            }
        };
        let _ = tokio::time::timeout(
            Duration::from_millis(300),
            svc_tx.close_tunnel(stream_id, None, bulk_tx.as_ref()),
        )
        .await;
        let _ = bulk_tx.close().await;
        if clean_eof {
            spawn_half_close_watchdog(&drain_rt_tx, drain_tx, abort_on_tx);
        } else {
            abort_on_tx.cancel();
        }
    });

    let bulk_rx = Arc::clone(&bulk);
    let rx_counter = Arc::clone(&ctx.metrics.bytes_rx);
    let notify_rx = Arc::clone(&ctx.on_changed);
    let drain_rt_rx = rt_handle.clone();

    let downlink = rt_handle.spawn(async move {
        let mut pending_notify = 0u64;
        let mut last_notify = Instant::now();
        let clean_eof = loop {
            let frame = tokio::select! {
                biased;
                _ = cancel_rx.cancelled() => break false,
                res = bulk_rx.recv_frame() => match res {
                    Ok(Some(f)) => f,
                    Ok(None) => break true,
                    Err(_) => break false,
                }
            };
            match frame {
                BulkFrame::PortForward(PortForwardFrame::Data {
                    stream_id: id,
                    payload,
                }) if id == stream_id => {
                    if tcp_write.write_all(&payload).await.is_err() {
                        break false;
                    }
                    let len = payload.len() as u64;
                    rx_counter.fetch_add(len, Ordering::Relaxed);
                    pending_notify += len;
                    if pending_notify >= TRAFFIC_NOTIFY_BYTES_STEP
                        || last_notify.elapsed() >= TRAFFIC_NOTIFY_INTERVAL
                    {
                        pending_notify = 0;
                        last_notify = Instant::now();
                        notify_rx();
                    }
                }
                BulkFrame::PortForward(PortForwardFrame::Close { stream_id: id, .. })
                    if id == stream_id =>
                {
                    break true;
                }
                _ => {}
            }
        };
        let _ = tcp_write.shutdown().await;
        if clean_eof {
            spawn_half_close_watchdog(&drain_rt_rx, drain_rx, abort_on_rx);
        } else {
            abort_on_rx.cancel();
        }
    });

    let _ = tokio::join!(uplink, downlink);
    drain_guard_cancel.cancel();
    let _ = bulk.close().await;
}

/// 单侧正常 EOF 半关闭后启动 5s 有界排空看门狗，确保 `curl`/浏览器半关闭写端后仍能完整接收远端响应。
fn spawn_half_close_watchdog(
    rt_handle: &tokio::runtime::Handle,
    guard: CancellationToken,
    bridge_cancel: CancellationToken,
) {
    rt_handle.spawn(async move {
        tokio::select! {
            _ = guard.cancelled() => {}
            _ = tokio::time::sleep(TUNNEL_HALF_CLOSE_DRAIN) => {
                bridge_cancel.cancel();
            }
        }
    });
}
