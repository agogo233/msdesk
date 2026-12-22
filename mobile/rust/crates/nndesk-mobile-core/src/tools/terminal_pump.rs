//! 远程终端 Plane 3 双向批量流后台数据泵、闪断无损重附着与 `vte` 屏幕网格增量喂入分发。
//!
//! @author kongweiguang

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use nndesk_application::{
    BulkChannelKind,
    ports::transport::BulkStream,
    tools::terminal_grid::{DEFAULT_SCROLLBACK_LINES, TerminalScreenGrid},
};
use nndesk_domain::TerminalSessionInfo;
use nndesk_protocol::{BulkFrame, RemoteTerminalFrame};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    runtime::MobileCoreRuntime,
    types::{MobileTerminalListener, MobileTerminalSessionInfo, MobileToolTarget},
};

pub(crate) struct TerminalSharedState {
    pub(crate) sessions: Vec<TerminalSessionInfo>,
    pub(crate) grids: BTreeMap<String, TerminalScreenGrid>,
}

/// 启动远程终端批量流收发泵：断流时自动每隔 600ms 重连并重发 `Attach` 无损恢复 `1MB` 服务端历史缓冲。
pub(crate) fn spawn_terminal_pump(
    runtime: Arc<MobileCoreRuntime>,
    target: MobileToolTarget,
    mut stream: Box<dyn BulkStream>,
    mut cmd_rx: mpsc::UnboundedReceiver<RemoteTerminalFrame>,
    state: Arc<Mutex<TerminalSharedState>>,
    listener: Arc<dyn MobileTerminalListener>,
    cancel: CancellationToken,
) {
    let rt_handle = runtime.tokio_rt.handle().clone();
    rt_handle.spawn(async move {
        loop {
            let broken = loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        let _ = stream.close().await;
                        return;
                    }
                    maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                        Some(frame) => {
                            if stream.send_frame(&BulkFrame::RemoteTerminal(frame)).await.is_err() {
                                break true;
                            }
                        }
                        None => {
                            let _ = stream.close().await;
                            return;
                        }
                    },
                    inbound = stream.recv_frame() => match inbound {
                        Ok(Some(BulkFrame::RemoteTerminal(frame))) => {
                            dispatch_inbound_terminal(&state, &listener, frame);
                        }
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => break true,
                    }
                }
            };

            let _ = stream.close().await;
            if !broken || cancel.is_cancelled() {
                break;
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(600)) => {}
            }
            let Ok(transport) = runtime.resolve_tool_transport(&target).await else {
                continue;
            };
            let Ok(reopened) = transport
                .open_bulk_stream(BulkChannelKind::RemoteTerminal)
                .await
            else {
                continue;
            };
            stream = reopened;
            let _ = stream
                .send_frame(&BulkFrame::RemoteTerminal(
                    RemoteTerminalFrame::ListSessions,
                ))
                .await;
            let active_list: Vec<(String, u16, u16)> = {
                let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
                for grid in guard.grids.values_mut() {
                    grid.reset();
                }
                guard
                    .sessions
                    .iter()
                    .filter(|s| s.alive)
                    .map(|s| (s.session_id.clone(), s.rows, s.cols))
                    .collect()
            };
            for (sid, rows, cols) in active_list {
                let _ = stream
                    .send_frame(&BulkFrame::RemoteTerminal(RemoteTerminalFrame::Attach {
                        session_id: sid,
                        rows,
                        cols,
                    }))
                    .await;
            }
        }
    });
}

fn dispatch_inbound_terminal(
    state: &Mutex<TerminalSharedState>,
    listener: &Arc<dyn MobileTerminalListener>,
    frame: RemoteTerminalFrame,
) {
    match frame {
        RemoteTerminalFrame::SessionsListed { sessions, .. } => {
            let ui_list: Vec<MobileTerminalSessionInfo> = sessions
                .iter()
                .map(MobileTerminalSessionInfo::from)
                .collect();
            {
                let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
                for item in &sessions {
                    guard
                        .grids
                        .entry(item.session_id.clone())
                        .or_insert_with(|| {
                            TerminalScreenGrid::new(item.rows, item.cols, DEFAULT_SCROLLBACK_LINES)
                        });
                }
                guard.sessions = sessions;
            }
            listener.on_sessions_updated(ui_list);
        }
        RemoteTerminalFrame::Stdout {
            session_id,
            is_replay,
            data,
        } => {
            {
                let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
                let grid = guard
                    .grids
                    .entry(session_id.clone())
                    .or_insert_with(|| TerminalScreenGrid::new(24, 80, DEFAULT_SCROLLBACK_LINES));
                if is_replay && grid.scrollback_len() == 0 {
                    grid.set_scroll_offset(0);
                }
                grid.feed_bytes(&data);
            }
            listener.on_grid_updated(session_id);
        }
        RemoteTerminalFrame::Exit {
            session_id,
            exit_code,
            reason,
        } => {
            {
                let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(s) = guard
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    s.alive = false;
                }
            }
            listener.on_session_exited(session_id, exit_code, reason);
        }
        _ => {}
    }
}
