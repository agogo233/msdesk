//! 64 KiB 真流式分块上传与远端目录浏览 RPC 引擎（下载落盘委托给 `transfer_download`）：
//! 全程使用固定 64 KiB 缓冲区流式读取磁盘并增量计算 `blake3::Hasher`，内存占用恒定 `< 2 MiB`。
//!
//! @author kongweiguang

use std::{
    path::Path,
    time::{Duration, Instant},
};

use chrono::Utc;
use nndesk_application::{AppError, ports::transport::BulkStream};
use nndesk_domain::{
    DEFAULT_TRANSFER_CHUNK_SIZE, TransferDirection, TransferId, TransferState, TransferTask,
    TransferTaskSpec,
};
use nndesk_protocol::{BulkFrame, FileBrowserFrame, FileTransferFrame, RemoteFsEntryKind};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

pub use crate::tools::transfer_download::{build_download_part_path, run_streaming_download};
use crate::{
    error::MobileError,
    tools::transfer_download::{
        recv_cancellable_frame, send_cancel_best_effort, send_cancellable_frame,
    },
    types::{MobileFsDirectoryListing, MobileFsEntry},
};

/// 移动端真流式文件传输固定分块大小（64 KiB）。
pub const STREAM_CHUNK_BYTES: usize = DEFAULT_TRANSFER_CHUNK_SIZE as usize;

/// 通过单次 Plane 3 `FileBrowser` 子流执行目录浏览或创建目录 RPC（10s 超时保护）。
pub(crate) async fn execute_browser_rpc(
    transport: &dyn nndesk_application::ports::transport::PeerTransport,
    request: FileBrowserFrame,
) -> Result<FileBrowserFrame, MobileError> {
    let stream = transport
        .open_bulk_stream(nndesk_application::BulkChannelKind::FileBrowser)
        .await?;
    stream.send_frame(&BulkFrame::FileBrowser(request)).await?;
    let reply = tokio::time::timeout(Duration::from_secs(10), stream.recv_frame())
        .await
        .map_err(|_| MobileError::Timeout {
            reason: "等待远端文件目录响应超时".to_owned(),
        })??;
    let _ = stream.close().await;
    match reply {
        Some(BulkFrame::FileBrowser(frame)) => Ok(frame),
        other => Err(MobileError::Protocol {
            reason: format!("远端目录通道返回意外消息：{other:?}"),
        }),
    }
}

/// 解析 `FileBrowserFrame::DirListing` 并保证盘符与文件夹排在普通文件之前。
pub(crate) fn parse_dir_listing_frame(
    frame: FileBrowserFrame,
) -> Result<MobileFsDirectoryListing, MobileError> {
    match frame {
        FileBrowserFrame::DirListing {
            path,
            parent,
            mut entries,
            error,
        } => {
            if let Some(err_msg) = error {
                return Err(MobileError::Storage { reason: err_msg });
            }
            entries.sort_by(|a, b| {
                fs_kind_rank(a.kind)
                    .cmp(&fs_kind_rank(b.kind))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            Ok(MobileFsDirectoryListing {
                path,
                parent,
                entries: entries.into_iter().map(MobileFsEntry::from).collect(),
            })
        }
        other => Err(MobileError::Protocol {
            reason: format!("期望 DirListing，实际收到 {other:?}"),
        }),
    }
}

fn fs_kind_rank(kind: RemoteFsEntryKind) -> u8 {
    match kind {
        RemoteFsEntryKind::Drive => 0,
        RemoteFsEntryKind::Directory => 1,
        RemoteFsEntryKind::File => 2,
    }
}

/// 拼接远端父目录与子文件名（自动适配 Windows `\` 与类 Unix `/` 路径风格）。
pub(crate) fn join_remote_file_path(dir: &str, file_name: &str) -> String {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return format!("/incoming/{file_name}");
    }
    let sep = if trimmed.contains('\\') { '\\' } else { '/' };
    if trimmed.ends_with(['/', '\\']) {
        format!("{trimmed}{file_name}")
    } else {
        format!("{trimmed}{sep}{file_name}")
    }
}

/// 64 KiB 磁盘流式上传手机文件至远端目录：单缓冲区循环读取，增量计算 BLAKE3 并等待接收端终验 `Ack`。
pub async fn run_streaming_upload<F>(
    stream: &dyn BulkStream,
    transfer_id: TransferId,
    local_path: &Path,
    file_name: String,
    remote_path: String,
    cancel: &CancellationToken,
    mut on_progress: F,
) -> Result<TransferTask, AppError>
where
    F: FnMut(&TransferTask, u64),
{
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled("上传任务在启动前已取消".to_owned()));
    }
    let mut file = tokio::fs::File::open(local_path)
        .await
        .map_err(|err| AppError::Storage(format!("打开本地待上传文件失败：{err}")))?;
    let total_bytes = file
        .metadata()
        .await
        .map_err(|err| AppError::Storage(format!("读取本地文件大小失败：{err}")))?
        .len();

    let mut task = TransferTask::new(
        TransferTaskSpec {
            direction: TransferDirection::Upload,
            file_name: file_name.clone(),
            local_path: local_path.to_string_lossy().into_owned(),
            remote_path: remote_path.clone(),
            total_bytes,
            chunk_size: STREAM_CHUNK_BYTES as u32,
            expected_blake3: None,
        },
        Utc::now(),
    )?;
    task.id = transfer_id;
    on_progress(&task, 0);

    send_cancellable_frame(
        stream,
        &BulkFrame::FileTransfer(FileTransferFrame::Offer {
            transfer_id,
            file_name,
            remote_path,
            total_bytes,
            chunk_size: STREAM_CHUNK_BYTES as u32,
            blake3_hash: [0u8; 32],
        }),
        cancel,
        transfer_id,
    )
    .await?;

    let resume_offset = match recv_cancellable_frame(stream, cancel, transfer_id).await? {
        Some(BulkFrame::FileTransfer(FileTransferFrame::Accept {
            transfer_id: ack_id,
            resume_offset,
        })) if ack_id == transfer_id => resume_offset.min(total_bytes),
        Some(BulkFrame::FileTransfer(FileTransferFrame::Reject { reason, .. })) => {
            return Err(AppError::PermissionDenied(format!(
                "远端拒绝接收：{reason}"
            )));
        }
        Some(BulkFrame::FileTransfer(FileTransferFrame::Cancel { reason, .. })) => {
            return Err(AppError::Cancelled(reason));
        }
        other => {
            return Err(AppError::Transport(format!(
                "上传握手收到非预期帧：{other:?}"
            )));
        }
    };

    task.transition_to(TransferState::InProgress, Utc::now())?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];

    if resume_offset > 0 {
        let mut skipped = 0u64;
        while skipped < resume_offset {
            if cancel.is_cancelled() {
                send_cancel_best_effort(stream, transfer_id, "用户取消了上传任务").await;
                return Err(AppError::Cancelled("用户取消了上传任务".to_owned()));
            }
            let to_read = ((resume_offset - skipped) as usize).min(buf.len());
            let n = file
                .read(&mut buf[..to_read])
                .await
                .map_err(|e| AppError::Storage(format!("读取断点前缀失败：{e}")))?;
            if n == 0 {
                return Err(AppError::Storage(
                    "待上传本地文件在读取续传前缀期间被截断".to_owned(),
                ));
            }
            hasher.update(&buf[..n]);
            skipped += n as u64;
        }
        task.record_progress(skipped, Utc::now())?;
        on_progress(&task, 0);
    }

    let started = Instant::now();
    let mut offset = task.transferred_bytes;
    while offset < total_bytes {
        if cancel.is_cancelled() {
            let reason = "用户取消了上传任务".to_owned();
            send_cancel_best_effort(stream, transfer_id, &reason).await;
            return Err(AppError::Cancelled(reason));
        }
        let to_read = ((total_bytes - offset) as usize).min(buf.len());
        let n = file
            .read(&mut buf[..to_read])
            .await
            .map_err(|e| AppError::Storage(format!("读取本地文件分块失败：{e}")))?;
        if n == 0 {
            let reason = format!("本地文件在上传期间被截断：期望 {total_bytes}，实际 {offset}");
            send_cancel_best_effort(stream, transfer_id, &reason).await;
            return Err(AppError::Storage(reason));
        }
        hasher.update(&buf[..n]);
        send_cancellable_frame(
            stream,
            &BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                transfer_id,
                offset,
                data: buf[..n].to_vec(),
            }),
            cancel,
            transfer_id,
        )
        .await?;
        offset += n as u64;
        task.record_progress(offset, Utc::now())?;
        let bps = compute_throughput_bps(offset.saturating_sub(resume_offset), started);
        on_progress(&task, bps);
    }

    let final_hash = *hasher.finalize().as_bytes();
    task.expected_blake3 = Some(final_hash);
    task.transition_to(TransferState::Verifying, Utc::now())?;
    on_progress(&task, 0);

    send_cancellable_frame(
        stream,
        &BulkFrame::FileTransfer(FileTransferFrame::Complete {
            transfer_id,
            blake3_hash: final_hash,
        }),
        cancel,
        transfer_id,
    )
    .await?;

    match recv_cancellable_frame(stream, cancel, transfer_id).await? {
        Some(BulkFrame::FileTransfer(FileTransferFrame::Ack {
            transfer_id: ack_id,
            next_offset,
        })) if ack_id == transfer_id && next_offset == total_bytes => {
            task.finish_verification(final_hash, Utc::now())?;
            on_progress(&task, 0);
            Ok(task)
        }
        Some(BulkFrame::FileTransfer(FileTransferFrame::Reject { reason, .. })) => Err(
            AppError::Transport(format!("远端 BLAKE3 校验未通过：{reason}")),
        ),
        Some(BulkFrame::FileTransfer(FileTransferFrame::Cancel { reason, .. })) => {
            Err(AppError::Cancelled(reason))
        }
        other => Err(AppError::Transport(format!(
            "等待上传最终确认收到非预期帧：{other:?}"
        ))),
    }
}

pub(crate) fn compute_throughput_bps(delta_bytes: u64, started: Instant) -> u64 {
    let secs = started.elapsed().as_secs_f64();
    if secs <= 0.005 {
        0
    } else {
        (delta_bytes as f64 / secs) as u64
    }
}
