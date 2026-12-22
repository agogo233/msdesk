//! 64 KiB 真流式文件下载落盘、增量 BLAKE3 校验、`<dest>.nndpart` 原子重命名与异常清理子模块。
//!
//! @author kongweiguang

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use chrono::Utc;
use nndesk_application::{AppError, ports::transport::BulkStream};
use nndesk_domain::{TransferDirection, TransferId, TransferState, TransferTask, TransferTaskSpec};
use nndesk_protocol::{BulkFrame, FileTransferFrame};
use tokio::{
    fs::OpenOptions,
    io::{AsyncWriteExt, BufWriter},
};
use tokio_util::sync::CancellationToken;

use crate::tools::transfer_engine::{STREAM_CHUNK_BYTES, compute_throughput_bps};

/// 取消或异常收尾时尽力向对端发送控制帧的最大等待时间，避免断网时阻塞本地临时文件清理。
const BEST_EFFORT_FRAME_TIMEOUT: Duration = Duration::from_millis(300);

struct DownloadPartSpec<'a> {
    offer_id: TransferId,
    total_bytes: u64,
    offer_hash: [u8; 32],
    part_path: &'a Path,
    local_dest_path: &'a Path,
    cancel: &'a CancellationToken,
}

/// 构造下载目标对应的同目录临时文件路径 `<dest>.nndpart`，保证校验后同文件系统原子 `rename`。
pub fn build_download_part_path(local_dest_path: &Path) -> PathBuf {
    let mut raw = local_dest_path.as_os_str().to_os_string();
    raw.push(".nndpart");
    PathBuf::from(raw)
}

/// 64 KiB 磁盘流式下载远端文件至本地指定路径：
/// 先流式写入 `<dest>.nndpart` 临时文件并边收边算增量 BLAKE3，校验一致后原子 `rename`；
/// 任何中途取消、断网、协议错位或哈希不匹配均立即释放文件句柄并删除残缺 `.nndpart`。
pub async fn run_streaming_download<F>(
    stream: &dyn BulkStream,
    preset_id: TransferId,
    remote_file_path: &str,
    local_dest_path: &Path,
    cancel: &CancellationToken,
    mut on_progress: F,
) -> Result<TransferTask, AppError>
where
    F: FnMut(&TransferTask, u64),
{
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled("下载任务在启动前已取消".to_owned()));
    }
    if let Some(parent) = local_dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Storage(format!("创建本地保存目录失败：{e}")))?;
    }

    let part_path = build_download_part_path(local_dest_path);
    let _ = tokio::fs::remove_file(&part_path).await;

    send_cancellable_frame(
        stream,
        &BulkFrame::FileTransfer(FileTransferFrame::DownloadRequest {
            transfer_id: preset_id,
            remote_path: remote_file_path.to_owned(),
            resume_offset: 0,
        }),
        cancel,
        preset_id,
    )
    .await?;

    let (offer_id, file_name, total_bytes, chunk_size, offer_hash) =
        match recv_cancellable_frame(stream, cancel, preset_id).await? {
            Some(BulkFrame::FileTransfer(FileTransferFrame::Offer {
                transfer_id,
                file_name,
                total_bytes,
                chunk_size,
                blake3_hash,
                ..
            })) => (transfer_id, file_name, total_bytes, chunk_size, blake3_hash),
            Some(BulkFrame::FileTransfer(FileTransferFrame::Reject { reason, .. })) => {
                return Err(AppError::PermissionDenied(format!(
                    "远端拒绝下载请求：{reason}"
                )));
            }
            Some(BulkFrame::FileTransfer(FileTransferFrame::Cancel { reason, .. })) => {
                return Err(AppError::Cancelled(reason));
            }
            other => {
                return Err(AppError::Transport(format!(
                    "下载握手期望 Offer，实际收到 {other:?}"
                )));
            }
        };

    let clean_name = Path::new(&file_name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download.bin".to_owned());

    let mut task = TransferTask::new(
        TransferTaskSpec {
            direction: TransferDirection::Download,
            file_name: clean_name,
            local_path: local_dest_path.to_string_lossy().into_owned(),
            remote_path: remote_file_path.to_owned(),
            total_bytes,
            chunk_size: chunk_size.clamp(1, STREAM_CHUNK_BYTES as u32),
            expected_blake3: (offer_hash != [0u8; 32]).then_some(offer_hash),
        },
        Utc::now(),
    )?;
    task.id = offer_id;

    let spec = DownloadPartSpec {
        offer_id,
        total_bytes,
        offer_hash,
        part_path: &part_path,
        local_dest_path,
        cancel,
    };
    let outcome = receive_download_into_part(stream, &mut task, spec, &mut on_progress).await;
    if outcome.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
    }
    outcome.map(|()| task)
}

async fn receive_download_into_part<F>(
    stream: &dyn BulkStream,
    task: &mut TransferTask,
    spec: DownloadPartSpec<'_>,
    on_progress: &mut F,
) -> Result<(), AppError>
where
    F: FnMut(&TransferTask, u64),
{
    let file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(spec.part_path)
        .await
        .map_err(|e| AppError::Storage(format!("创建临时下载文件失败：{e}")))?;
    let mut writer = BufWriter::with_capacity(STREAM_CHUNK_BYTES, file);
    let mut hasher = blake3::Hasher::new();

    send_cancellable_frame(
        stream,
        &BulkFrame::FileTransfer(FileTransferFrame::Accept {
            transfer_id: spec.offer_id,
            resume_offset: 0,
        }),
        spec.cancel,
        spec.offer_id,
    )
    .await?;

    task.transition_to(TransferState::InProgress, Utc::now())?;
    on_progress(task, 0);

    let started = Instant::now();
    let mut received = 0u64;
    loop {
        let Some(frame) = recv_cancellable_frame(stream, spec.cancel, spec.offer_id).await? else {
            return Err(AppError::Transport("文件下载流提前中断".to_owned()));
        };
        match frame {
            BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                transfer_id,
                offset,
                data,
            }) if transfer_id == spec.offer_id => {
                let end_offset = offset.checked_add(data.len() as u64);
                if offset != received || end_offset.is_none_or(|end| end > spec.total_bytes) {
                    let reason = format!(
                        "下载分块偏移非法：期望 {received}..={}，收到 {offset} (+{})",
                        spec.total_bytes,
                        data.len()
                    );
                    send_reject_best_effort(stream, spec.offer_id, &reason).await;
                    return Err(AppError::Transport(reason));
                }
                for piece in data.chunks(STREAM_CHUNK_BYTES) {
                    writer
                        .write_all(piece)
                        .await
                        .map_err(|e| AppError::Storage(format!("写入下载临时文件失败：{e}")))?;
                    hasher.update(piece);
                }
                received = end_offset.unwrap_or(received);
                task.record_progress(received, Utc::now())?;
                on_progress(task, compute_throughput_bps(received, started));
            }
            BulkFrame::FileTransfer(FileTransferFrame::Complete {
                transfer_id,
                blake3_hash: tail_hash,
            }) if transfer_id == spec.offer_id => {
                writer
                    .flush()
                    .await
                    .map_err(|e| AppError::Storage(format!("刷新下载文件缓冲失败：{e}")))?;
                writer
                    .get_ref()
                    .sync_data()
                    .await
                    .map_err(|e| AppError::Storage(format!("同步下载临时文件至磁盘失败：{e}")))?;
                drop(writer);

                task.expected_blake3 = Some(tail_hash);
                task.transition_to(TransferState::Verifying, Utc::now())?;
                on_progress(task, 0);

                if spec.offer_hash != [0u8; 32] && spec.offer_hash != tail_hash {
                    let reason = "下载首尾 BLAKE3 摘要声明不一致".to_owned();
                    send_reject_best_effort(stream, spec.offer_id, &reason).await;
                    return Err(AppError::Transport(reason));
                }
                let actual_hash = *hasher.finalize().as_bytes();
                if let Err(err) = task.finish_verification(actual_hash, Utc::now()) {
                    send_reject_best_effort(stream, spec.offer_id, &err.to_string()).await;
                    return Err(AppError::from(err));
                }

                tokio::fs::rename(spec.part_path, spec.local_dest_path)
                    .await
                    .map_err(|e| AppError::Storage(format!("原子重命名下载文件失败：{e}")))?;
                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    stream.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Ack {
                        transfer_id: spec.offer_id,
                        next_offset: spec.total_bytes,
                    })),
                )
                .await;
                on_progress(task, 0);
                return Ok(());
            }
            BulkFrame::FileTransfer(FileTransferFrame::Cancel { reason, .. }) => {
                return Err(AppError::Cancelled(reason));
            }
            BulkFrame::FileTransfer(FileTransferFrame::Reject { reason, .. }) => {
                return Err(AppError::PermissionDenied(format!(
                    "远端中止了文件下载：{reason}"
                )));
            }
            _ => {}
        }
    }
}

pub(crate) async fn send_cancellable_frame(
    stream: &dyn BulkStream,
    frame: &BulkFrame,
    cancel: &CancellationToken,
    transfer_id: TransferId,
) -> Result<(), AppError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let reason = "用户取消了文件传输任务".to_owned();
            send_cancel_best_effort(stream, transfer_id, &reason).await;
            Err(AppError::Cancelled(reason))
        }
        res = stream.send_frame(frame) => res,
    }
}

pub(crate) async fn recv_cancellable_frame(
    stream: &dyn BulkStream,
    cancel: &CancellationToken,
    transfer_id: TransferId,
) -> Result<Option<BulkFrame>, AppError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let reason = "用户取消了文件传输任务".to_owned();
            send_cancel_best_effort(stream, transfer_id, &reason).await;
            Err(AppError::Cancelled(reason))
        }
        res = stream.recv_frame() => res,
    }
}

pub(crate) async fn send_cancel_best_effort(
    stream: &dyn BulkStream,
    transfer_id: TransferId,
    reason: &str,
) {
    let _ = tokio::time::timeout(
        BEST_EFFORT_FRAME_TIMEOUT,
        stream.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Cancel {
            transfer_id,
            reason: reason.to_owned(),
        })),
    )
    .await;
}

async fn send_reject_best_effort(stream: &dyn BulkStream, transfer_id: TransferId, reason: &str) {
    let _ = tokio::time::timeout(
        BEST_EFFORT_FRAME_TIMEOUT,
        stream.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Reject {
            transfer_id,
            reason: reason.to_owned(),
        })),
    )
    .await;
}
