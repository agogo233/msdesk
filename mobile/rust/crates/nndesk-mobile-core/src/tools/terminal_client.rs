//! 移动端 Plane 3 命名持久化远程终端客户端（`MobileTerminalClient`）：
//! 暴露给 `@android-tools` 终端页的最多 5 个持久化会话管理与 0ms 屏幕网格快照查询接口。
//!
//! @author kongweiguang

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use nndesk_application::{
    BulkChannelKind,
    tools::terminal_grid::{DEFAULT_SCROLLBACK_LINES, TerminalScreenGrid},
};
use nndesk_domain::{MAX_PERSISTENT_TERMINAL_SESSIONS, validate_terminal_dimensions};
use nndesk_protocol::{BulkFrame, RemoteTerminalFrame};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    error::MobileError,
    runtime::MobileCoreRuntime,
    tools::terminal_pump::{TerminalSharedState, spawn_terminal_pump},
    types::{
        MobileTerminalCell, MobileTerminalGridSnapshot, MobileTerminalListener,
        MobileTerminalSessionInfo, MobileToolTarget,
    },
};

/// 移动端持久化远程终端客户端对象（UniFFI 导出）。
#[derive(uniffi::Object)]
pub struct MobileTerminalClient {
    listener: Arc<dyn MobileTerminalListener>,
    state: Arc<Mutex<TerminalSharedState>>,
    cmd_tx: mpsc::UnboundedSender<RemoteTerminalFrame>,
    cancel: CancellationToken,
}

impl Drop for MobileTerminalClient {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[uniffi::export]
impl MobileTerminalClient {
    /// 读取被控端当前全部持久化终端会话列表。
    pub fn list_sessions(&self) -> Vec<MobileTerminalSessionInfo> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sessions
            .iter()
            .map(MobileTerminalSessionInfo::from)
            .collect()
    }

    /// 读取指定终端会话当前视口可见行列字符与颜色属性快照。
    pub fn grid_snapshot(&self, session_id: String) -> Option<MobileTerminalGridSnapshot> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let grid = guard.grids.get(session_id.trim())?;
        let rows = grid.rows();
        let cols = grid.cols();
        let cursor = grid.cursor();
        let mut cells = Vec::with_capacity(usize::from(rows) * usize::from(cols));
        for r in 0..rows {
            if let Some(row_slice) = grid.visible_row(r) {
                cells.extend(row_slice.iter().map(MobileTerminalCell::from));
            }
        }
        Some(MobileTerminalGridSnapshot {
            session_id,
            rows: i32::from(rows),
            cols: i32::from(cols),
            cursor_row: i32::from(cursor.row),
            cursor_col: i32::from(cursor.col),
            cursor_visible: cursor.visible,
            is_alternate_screen: grid.is_alternate_screen(),
            scroll_offset: grid.scroll_offset() as i32,
            scrollback_len: grid.scrollback_len() as i32,
            title: grid.title().map(str::to_owned),
            cells,
        })
    }

    /// 提取长按拖拽选区的纯文本内容供一键复制。
    pub fn extract_selection_text(
        &self,
        session_id: String,
        start_row: i32,
        start_col: i32,
        end_row: i32,
        end_col: i32,
    ) -> String {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(grid) = guard.grids.get(session_id.trim()) else {
            return String::new();
        };
        grid.extract_selection_text(
            start_row.max(0) as u16,
            start_col.max(0) as u16,
            end_row.max(0) as u16,
            end_col.max(0) as u16,
        )
    }

    /// 0ms 非阻塞写入原始标准输入字节流（同时将滚屏位置归底）。
    pub fn send_stdin(&self, session_id: String, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        if let Some(grid) = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .grids
            .get_mut(session_id.trim())
        {
            grid.set_scroll_offset(0);
        }
        let _ = self.cmd_tx.send(RemoteTerminalFrame::Stdin {
            session_id: session_id.trim().to_owned(),
            data,
        });
    }

    /// 0ms 非阻塞发送 UTF-8 文本或 ANSI 快捷转义序列。
    pub fn send_text(&self, session_id: String, text: String) {
        self.send_stdin(session_id, text.into_bytes());
    }

    /// 0ms 非阻塞调整指定终端会话的行列尺寸。
    pub fn resize_session(&self, session_id: String, rows: i32, cols: i32) {
        let r = rows.clamp(1, 500) as u16;
        let c = cols.clamp(2, 1000) as u16;
        if validate_terminal_dimensions(r, c).is_err() {
            return;
        }
        let sid = session_id.trim().to_owned();
        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let grid = guard
                .grids
                .entry(sid.clone())
                .or_insert_with(|| TerminalScreenGrid::new(r, c, DEFAULT_SCROLLBACK_LINES));
            grid.resize(r, c);
        }
        let _ = self.cmd_tx.send(RemoteTerminalFrame::Resize {
            session_id: sid.clone(),
            rows: r,
            cols: c,
        });
        self.listener.on_grid_updated(sid);
    }

    /// 按行增量上下回溯历史滚屏。
    pub fn scroll_by(&self, session_id: String, delta_lines: i32) {
        let sid = session_id.trim().to_owned();
        let changed = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(grid) = guard.grids.get_mut(&sid) {
                grid.scroll_by(delta_lines);
                true
            } else {
                false
            }
        };
        if changed {
            self.listener.on_grid_updated(sid);
        }
    }

    /// 一键跳回终端最新输出底部。
    pub fn scroll_to_bottom(&self, session_id: String) {
        let sid = session_id.trim().to_owned();
        let changed = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(grid) = guard.grids.get_mut(&sid) {
                grid.set_scroll_offset(0);
                true
            } else {
                false
            }
        };
        if changed {
            self.listener.on_grid_updated(sid);
        }
    }

    /// 新建命名持久化终端会话（受控上限 5 个）。
    pub async fn open_session(
        self: Arc<Self>,
        name: String,
        shell: Option<String>,
        rows: i32,
        cols: i32,
    ) -> Result<String, MobileError> {
        let r = rows.clamp(1, 500) as u16;
        let c = cols.clamp(2, 1000) as u16;
        validate_terminal_dimensions(r, c)?;
        {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let alive_count = guard.sessions.iter().filter(|s| s.alive).count();
            if alive_count >= MAX_PERSISTENT_TERMINAL_SESSIONS {
                return Err(MobileError::Conflict {
                    reason: format!(
                        "持久化终端会话已达上限（最多 {} 个），请先关闭闲置标签",
                        MAX_PERSISTENT_TERMINAL_SESSIONS
                    ),
                });
            }
        }
        let session_id = format!("term-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let clean_name = if name.trim().is_empty() {
            "终端".to_owned()
        } else {
            name.trim().chars().take(32).collect()
        };
        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.grids.insert(
                session_id.clone(),
                TerminalScreenGrid::new(r, c, DEFAULT_SCROLLBACK_LINES),
            );
        }
        let clean_shell = shell.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let _ = self.cmd_tx.send(RemoteTerminalFrame::Open {
            session_id: session_id.clone(),
            name: clean_name,
            shell: clean_shell,
            rows: r,
            cols: c,
        });
        let _ = self.cmd_tx.send(RemoteTerminalFrame::ListSessions);
        Ok(session_id)
    }

    /// 附着既有持久化终端会话并接收服务端历史缓冲回放。
    pub async fn attach_session(
        self: Arc<Self>,
        session_id: String,
        rows: i32,
        cols: i32,
    ) -> Result<(), MobileError> {
        let r = rows.clamp(1, 500) as u16;
        let c = cols.clamp(2, 1000) as u16;
        validate_terminal_dimensions(r, c)?;
        let sid = session_id.trim().to_owned();
        if sid.is_empty() {
            return Err(MobileError::invalid_arg("终端会话 ID 不能为空"));
        }
        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let grid = guard
                .grids
                .entry(sid.clone())
                .or_insert_with(|| TerminalScreenGrid::new(r, c, DEFAULT_SCROLLBACK_LINES));
            grid.reset();
            grid.resize(r, c);
        }
        let _ = self.cmd_tx.send(RemoteTerminalFrame::Attach {
            session_id: sid,
            rows: r,
            cols: c,
        });
        Ok(())
    }

    /// 重命名持久化终端会话标签。
    pub async fn rename_session(
        self: Arc<Self>,
        session_id: String,
        new_name: String,
    ) -> Result<(), MobileError> {
        let sid = session_id.trim().to_owned();
        let name = new_name.trim().to_owned();
        if sid.is_empty() || name.is_empty() {
            return Err(MobileError::invalid_arg("会话 ID 与新名称均不能为空"));
        }
        let _ = self.cmd_tx.send(RemoteTerminalFrame::Rename {
            session_id: sid,
            new_name: name,
        });
        let _ = self.cmd_tx.send(RemoteTerminalFrame::ListSessions);
        Ok(())
    }

    /// 终止并销毁指定远端持久化终端会话。
    pub async fn kill_session(self: Arc<Self>, session_id: String) -> Result<(), MobileError> {
        let sid = session_id.trim().to_owned();
        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.grids.remove(&sid);
            guard.sessions.retain(|s| s.session_id != sid);
        }
        let _ = self
            .cmd_tx
            .send(RemoteTerminalFrame::Kill { session_id: sid });
        let _ = self.cmd_tx.send(RemoteTerminalFrame::ListSessions);
        Ok(())
    }

    /// 关闭本地终端桥接流（远端未 Kill 的持久化 PTY 会话继续后台保活）。
    pub async fn close_client(self: Arc<Self>) {
        self.cancel.cancel();
    }
}

impl MobileTerminalClient {
    pub(crate) async fn open(
        runtime: Arc<MobileCoreRuntime>,
        target: MobileToolTarget,
        listener: Arc<dyn MobileTerminalListener>,
    ) -> Result<Arc<Self>, MobileError> {
        let transport = runtime.resolve_tool_transport(&target).await?;
        let stream = transport
            .open_bulk_stream(BulkChannelKind::RemoteTerminal)
            .await?;

        stream
            .send_frame(&BulkFrame::RemoteTerminal(
                RemoteTerminalFrame::ListSessions,
            ))
            .await?;

        let mut initial_sessions = Vec::new();
        let mut initial_grids = BTreeMap::new();
        if let Ok(Ok(Some(BulkFrame::RemoteTerminal(RemoteTerminalFrame::SessionsListed {
            sessions,
            ..
        })))) = tokio::time::timeout(Duration::from_secs(4), stream.recv_frame()).await
        {
            for item in &sessions {
                initial_grids.insert(
                    item.session_id.clone(),
                    TerminalScreenGrid::new(item.rows, item.cols, DEFAULT_SCROLLBACK_LINES),
                );
            }
            initial_sessions = sessions;
        }

        let state = Arc::new(Mutex::new(TerminalSharedState {
            sessions: initial_sessions.clone(),
            grids: initial_grids,
        }));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();

        listener.on_sessions_updated(
            initial_sessions
                .iter()
                .map(MobileTerminalSessionInfo::from)
                .collect(),
        );

        spawn_terminal_pump(
            runtime,
            target,
            stream,
            cmd_rx,
            Arc::clone(&state),
            Arc::clone(&listener),
            cancel.child_token(),
        );

        Ok(Arc::new(Self {
            listener,
            state,
            cmd_tx,
            cancel,
        }))
    }
}
