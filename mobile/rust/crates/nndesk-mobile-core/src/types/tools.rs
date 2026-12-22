//! 远程持久化终端网格与流式双向文件浏览/传输队列 UniFFI 跨语言 DTO 定义。
//!
//! @author kongweiguang

use nndesk_application::tools::terminal_grid::{TerminalCell, TerminalCellFlags, TerminalColor};
use nndesk_domain::{TerminalSessionInfo, TransferDirection, TransferState};
use nndesk_protocol::{RemoteFsEntry, RemoteFsEntryKind};

/// 远程终端事件推送回调接口（供 `@android-tools` 终端视图实时刷新会话页签与画布）。
#[uniffi::export(with_foreign)]
pub trait MobileTerminalListener: Send + Sync {
    /// 被控端持久化终端会话列表变更（最多 5 个）。
    fn on_sessions_updated(&self, sessions: Vec<MobileTerminalSessionInfo>);

    /// 指定会话收到新 PTY 输出并已完成 `vte` 字符网格更新。
    fn on_grid_updated(&self, session_id: String);

    /// 指定终端子进程退出或报错回执。
    fn on_session_exited(&self, session_id: String, exit_code: i32, reason: Option<String>);
}

/// 双向文件传输任务队列实时回调接口。
#[uniffi::export(with_foreign)]
pub trait MobileTransferListener: Send + Sync {
    /// 上传/下载进度、吞吐率或 BLAKE3 完整性校验状态更新。
    fn on_transfers_updated(&self, items: Vec<MobileTransferItem>);
}

/// 远端命名持久化终端会话摘要。
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileTerminalSessionInfo {
    pub session_id: String,
    pub name: String,
    pub shell: String,
    pub rows: i32,
    pub cols: i32,
    pub created_at_unix_secs: i64,
    pub alive: bool,
}

impl From<&TerminalSessionInfo> for MobileTerminalSessionInfo {
    /// 从领域层 `TerminalSessionInfo` 转换。
    fn from(info: &TerminalSessionInfo) -> Self {
        Self {
            session_id: info.session_id.clone(),
            name: info.name.clone(),
            shell: info.shell.clone(),
            rows: i32::from(info.rows),
            cols: i32::from(info.cols),
            created_at_unix_secs: info.created_at_unix_secs,
            alive: info.alive,
        }
    }
}

/// 终端单元格颜色语义类型（16 色 ANSI 交由 Compose `theme/` 深浅色板解析，避免 Rust 硬编码主题色）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, uniffi::Enum)]
pub enum MobileColorKind {
    #[default]
    Default,
    Ansi16,
    Rgb,
}

/// 终端单元格样式位掩码常量：
/// `1=BOLD, 2=DIM, 4=ITALIC, 8=UNDERLINE, 16=INVERSE, 32=STRIKETHROUGH, 64=WIDE, 128=WIDE_SPACER`。
pub const TERM_FLAG_BOLD: i32 = 1 << 0;
pub const TERM_FLAG_DIM: i32 = 1 << 1;
pub const TERM_FLAG_ITALIC: i32 = 1 << 2;
pub const TERM_FLAG_UNDERLINE: i32 = 1 << 3;
pub const TERM_FLAG_INVERSE: i32 = 1 << 4;
pub const TERM_FLAG_STRIKETHROUGH: i32 = 1 << 5;
pub const TERM_FLAG_WIDE: i32 = 1 << 6;
pub const TERM_FLAG_WIDE_SPACER: i32 = 1 << 7;

/// 终端可见网格单个单元快照。
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileTerminalCell {
    pub text: String,
    pub fg_kind: MobileColorKind,
    pub fg_ansi_index: i32,
    pub fg_r: i32,
    pub fg_g: i32,
    pub fg_b: i32,
    pub bg_kind: MobileColorKind,
    pub bg_ansi_index: i32,
    pub bg_r: i32,
    pub bg_g: i32,
    pub bg_b: i32,
    pub flags_bitmask: i32,
}

impl From<&TerminalCell> for MobileTerminalCell {
    /// 将 `TerminalScreenGrid` 的单元格转换为跨语言扁平结构（`Indexed(16..=255)` 自动展开为精确 RGB）。
    fn from(cell: &TerminalCell) -> Self {
        let (fg_kind, fg_ansi_index, fg_r, fg_g, fg_b) = flatten_terminal_color(cell.fg);
        let (bg_kind, bg_ansi_index, bg_r, bg_g, bg_b) = flatten_terminal_color(cell.bg);
        Self {
            text: cell.ch.to_string(),
            fg_kind,
            fg_ansi_index,
            fg_r,
            fg_g,
            fg_b,
            bg_kind,
            bg_ansi_index,
            bg_r,
            bg_g,
            bg_b,
            flags_bitmask: pack_terminal_cell_flags(cell.flags),
        }
    }
}

/// 将 `TerminalColor` 展开为 `(Kind, ansi_idx, r, g, b)`，使 `0..=15` 走 UI 主题色板、`16..=255` 走标准 xterm RGB。
fn flatten_terminal_color(color: TerminalColor) -> (MobileColorKind, i32, i32, i32, i32) {
    match color {
        TerminalColor::Default => (MobileColorKind::Default, 0, 0, 0, 0),
        TerminalColor::Ansi(idx) => (MobileColorKind::Ansi16, i32::from(idx & 0x0F), 0, 0, 0),
        TerminalColor::Indexed(idx) => match TerminalColor::indexed_to_rgb(idx) {
            Some((r, g, b)) => (
                MobileColorKind::Rgb,
                0,
                i32::from(r),
                i32::from(g),
                i32::from(b),
            ),
            None => (MobileColorKind::Ansi16, i32::from(idx & 0x0F), 0, 0, 0),
        },
        TerminalColor::Rgb(r, g, b) => (
            MobileColorKind::Rgb,
            0,
            i32::from(r),
            i32::from(g),
            i32::from(b),
        ),
    }
}

/// 将 `TerminalCellFlags` 打包为紧凑整数位掩码，减少跨语言结构体布尔字段开销。
fn pack_terminal_cell_flags(flags: TerminalCellFlags) -> i32 {
    let mut mask = 0;
    if flags.bold {
        mask |= TERM_FLAG_BOLD;
    }
    if flags.dim {
        mask |= TERM_FLAG_DIM;
    }
    if flags.italic {
        mask |= TERM_FLAG_ITALIC;
    }
    if flags.underline {
        mask |= TERM_FLAG_UNDERLINE;
    }
    if flags.inverse {
        mask |= TERM_FLAG_INVERSE;
    }
    if flags.strikethrough {
        mask |= TERM_FLAG_STRIKETHROUGH;
    }
    if flags.wide {
        mask |= TERM_FLAG_WIDE;
    }
    if flags.wide_spacer {
        mask |= TERM_FLAG_WIDE_SPACER;
    }
    mask
}

/// 单个终端会话的当前可见屏幕网格快照（按行主序展平 `cells`，长度为 `rows * cols`）。
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileTerminalGridSnapshot {
    pub session_id: String,
    pub rows: i32,
    pub cols: i32,
    pub cursor_row: i32,
    pub cursor_col: i32,
    pub cursor_visible: bool,
    pub is_alternate_screen: bool,
    pub scroll_offset: i32,
    pub scrollback_len: i32,
    pub title: Option<String>,
    pub cells: Vec<MobileTerminalCell>,
}

/// 远端文件浏览器条目类型。
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileFsEntryKind {
    Drive,
    Directory,
    File,
}

impl From<RemoteFsEntryKind> for MobileFsEntryKind {
    /// 从协议层 `RemoteFsEntryKind` 映射。
    fn from(value: RemoteFsEntryKind) -> Self {
        match value {
            RemoteFsEntryKind::Drive => Self::Drive,
            RemoteFsEntryKind::Directory => Self::Directory,
            RemoteFsEntryKind::File => Self::File,
        }
    }
}

/// 远端目录单条文件/文件夹项。
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileFsEntry {
    pub name: String,
    pub path: String,
    pub kind: MobileFsEntryKind,
    pub size_bytes: i64,
    pub modified_unix_secs: i64,
}

impl From<RemoteFsEntry> for MobileFsEntry {
    /// 从协议层 `RemoteFsEntry` 映射（目录优先排序在客户端统一保障）。
    fn from(entry: RemoteFsEntry) -> Self {
        Self {
            name: entry.name,
            path: entry.path,
            kind: MobileFsEntryKind::from(entry.kind),
            size_bytes: entry.size_bytes.min(i64::MAX as u64) as i64,
            modified_unix_secs: entry.modified_unix_secs,
        }
    }
}

/// 远端目录列举快照。
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileFsDirectoryListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<MobileFsEntry>,
}

/// 文件传输方向。
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileTransferDirection {
    Upload,
    Download,
}

impl From<TransferDirection> for MobileTransferDirection {
    /// 从领域层 `TransferDirection` 转换。
    fn from(value: TransferDirection) -> Self {
        match value {
            TransferDirection::Upload => Self::Upload,
            TransferDirection::Download => Self::Download,
        }
    }
}

/// 文件传输任务状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileTransferState {
    Queued,
    InProgress,
    Paused,
    Verifying,
    Completed,
    Cancelled,
    Failed,
}

impl From<TransferState> for MobileTransferState {
    /// 从领域层 `TransferState` 转换。
    fn from(value: TransferState) -> Self {
        match value {
            TransferState::Queued => Self::Queued,
            TransferState::InProgress => Self::InProgress,
            TransferState::Paused => Self::Paused,
            TransferState::Verifying => Self::Verifying,
            TransferState::Completed => Self::Completed,
            TransferState::Cancelled => Self::Cancelled,
            TransferState::Failed => Self::Failed,
        }
    }
}

/// 传输任务队列单条实时状态。
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MobileTransferItem {
    pub transfer_id: String,
    pub direction: MobileTransferDirection,
    pub file_name: String,
    pub local_path: String,
    pub remote_path: String,
    pub total_bytes: i64,
    pub transferred_bytes: i64,
    pub bytes_per_sec: i64,
    pub progress_ratio: f32,
    pub state: MobileTransferState,
    pub blake3_hex: Option<String>,
    pub blake3_verified: bool,
    pub error_message: Option<String>,
}
