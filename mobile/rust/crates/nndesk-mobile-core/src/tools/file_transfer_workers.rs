//! `MobileFileTransferClient` 后台上传/下载工作协程、闪断传输句柄自动刷新、队列排序快照与无锁状态回调。
//!
//! @author kongweiguang

use std::{
    cmp::Reverse,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use chrono::Utc;
use nndesk_application::{AppError, BulkChannelKind, ports::transport::BulkStream};
use nndesk_domain::{TransferDirection, TransferId, TransferState, TransferTask, TransferTaskSpec};
use tokio_util::sync::CancellationToken;

use crate::{
    error::MobileError,
    runtime::MobileCoreRuntime,
    tools::{
        file_transfer_client::{MobileFileTransferClient, RetryTransferSpec, TrackedTransferEntry},
        transfer_engine::{
            STREAM_CHUNK_BYTES, join_remote_file_path, run_streaming_download, run_streaming_upload,
        },
    },
    types::{
        MobileToolTarget, MobileTransferDirection, MobileTransferItem, MobileTransferListener,
        MobileTransferState,
    },
};

impl MobileFileTransferClient {
    /// 打开双向文件浏览与传输客户端并预先核验连接可达。
    pub(crate) async fn open(
        runtime: Arc<MobileCoreRuntime>,
        target: MobileToolTarget,
        listener: Arc<dyn MobileTransferListener>,
    ) -> Result<Arc<Self>, MobileError> {
        let _ = runtime.resolve_tool_transport(&target).await?;
        Ok(Arc::new(Self::new_instance(runtime, target, listener)))
    }

    /// 创建或按既有 `preset_id` 重试入队流式上传任务（重试复用原 `TransferId` 以衔接被控端 `.{id}.nndesk.part` 断点续传）。
    pub(crate) async fn enqueue_upload_with_id(
        self: Arc<Self>,
        preset_id: Option<TransferId>,
        local_file_path: String,
        display_file_name: Option<String>,
        remote_dir_path: String,
    ) -> Result<String, MobileError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(MobileError::Cancelled {
                reason: "文件传输客户端已关闭".to_owned(),
            });
        }
        let path_buf = PathBuf::from(local_file_path.trim());
        let meta = std::fs::metadata(&path_buf)
            .map_err(|err| MobileError::storage(format!("无法访问待上传文件：{err}")))?;
        let file_name = display_file_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                path_buf
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .ok_or_else(|| MobileError::invalid_arg("无法解析上传文件名"))?;

        let remote_full = join_remote_file_path(&remote_dir_path, &file_name);
        let mut task = TransferTask::new(
            TransferTaskSpec {
                direction: TransferDirection::Upload,
                file_name: file_name.clone(),
                local_path: local_file_path.trim().to_owned(),
                remote_path: remote_full.clone(),
                total_bytes: meta.len(),
                chunk_size: STREAM_CHUNK_BYTES as u32,
                expected_blake3: None,
            },
            Utc::now(),
        )?;
        if let Some(id) = preset_id {
            task.id = id;
        }
        let tid = task.id;
        let tid_str = tid.to_string();
        let cancel_token = self.client_cancel.child_token();

        self.insert_tracked_entry(
            tid_str.clone(),
            TrackedTransferEntry {
                task,
                bytes_per_sec: 0,
                cancel_token: cancel_token.clone(),
                retry_spec: RetryTransferSpec::Upload {
                    local_file_path: local_file_path.trim().to_owned(),
                    display_file_name,
                    remote_dir_path,
                },
            },
        );

        let client = Arc::clone(&self);
        let key = tid_str.clone();
        self.runtime.tokio_rt.spawn(async move {
            client
                .drive_upload_worker(key, tid, path_buf, file_name, remote_full, cancel_token)
                .await;
        });
        Ok(tid_str)
    }

    /// 创建或按既有 `preset_id` 重试入队流式下载任务。
    pub(crate) async fn enqueue_download_with_id(
        self: Arc<Self>,
        preset_id: Option<TransferId>,
        remote_file_path: String,
        local_dest_path: String,
    ) -> Result<String, MobileError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(MobileError::Cancelled {
                reason: "文件传输客户端已关闭".to_owned(),
            });
        }
        let clean_remote = remote_file_path.trim().to_owned();
        let clean_local = local_dest_path.trim().to_owned();
        if clean_remote.is_empty() || clean_local.is_empty() {
            return Err(MobileError::invalid_arg("远端路径与本地保存路径均不能为空"));
        }
        let guess_name = clean_remote
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin")
            .to_owned();

        let mut task = TransferTask::new(
            TransferTaskSpec {
                direction: TransferDirection::Download,
                file_name: guess_name,
                local_path: clean_local.clone(),
                remote_path: clean_remote.clone(),
                total_bytes: 0,
                chunk_size: STREAM_CHUNK_BYTES as u32,
                expected_blake3: None,
            },
            Utc::now(),
        )?;
        if let Some(id) = preset_id {
            task.id = id;
        }
        let tid = task.id;
        let tid_str = tid.to_string();
        let cancel_token = self.client_cancel.child_token();

        self.insert_tracked_entry(
            tid_str.clone(),
            TrackedTransferEntry {
                task,
                bytes_per_sec: 0,
                cancel_token: cancel_token.clone(),
                retry_spec: RetryTransferSpec::Download {
                    remote_file_path: clean_remote.clone(),
                    local_dest_path: clean_local.clone(),
                },
            },
        );

        let client = Arc::clone(&self);
        let key = tid_str.clone();
        self.runtime.tokio_rt.spawn(async move {
            client
                .drive_download_worker(
                    key,
                    tid,
                    clean_remote,
                    PathBuf::from(clean_local),
                    cancel_token,
                )
                .await;
        });
        Ok(tid_str)
    }

    pub(crate) fn insert_tracked_entry(&self, key: String, entry: TrackedTransferEntry) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key, entry);
        self.notify_queue_changed();
    }

    pub(crate) fn cancel_all_inflight(&self) {
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        for entry in guard.values() {
            entry.cancel_token.cancel();
        }
    }

    pub(crate) fn collect_transfer_items(&self) -> Vec<MobileTransferItem> {
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut items: Vec<&TrackedTransferEntry> = guard.values().collect();
        items.sort_by_key(|a| Reverse(a.task.created_at));
        items
            .into_iter()
            .map(|entry| {
                let t = &entry.task;
                let blake3_hex = t
                    .verified_blake3
                    .or(t.expected_blake3)
                    .map(|digest| blake3::Hash::from_bytes(digest).to_hex().to_string());
                MobileTransferItem {
                    transfer_id: t.id.to_string(),
                    direction: MobileTransferDirection::from(t.direction),
                    file_name: t.file_name.clone(),
                    local_path: t.local_path.clone(),
                    remote_path: t.remote_path.clone(),
                    total_bytes: t.total_bytes.min(i64::MAX as u64) as i64,
                    transferred_bytes: t.transferred_bytes.min(i64::MAX as u64) as i64,
                    bytes_per_sec: entry.bytes_per_sec.min(i64::MAX as u64) as i64,
                    progress_ratio: t.progress_ratio(),
                    state: MobileTransferState::from(t.state),
                    blake3_hex,
                    blake3_verified: t.verified_blake3.is_some(),
                    error_message: t.error_message.clone(),
                }
            })
            .collect()
    }

    pub(crate) fn notify_queue_changed(&self) {
        let snapshot = self.collect_transfer_items();
        self.listener.on_transfers_updated(snapshot);
    }

    pub(crate) async fn drive_upload_worker(
        &self,
        key: String,
        tid: TransferId,
        local_path: PathBuf,
        file_name: String,
        remote_full: String,
        cancel_token: CancellationToken,
    ) {
        let outcome = execute_transfer_with_one_reconnect(
            &cancel_token,
            |force_refresh| self.open_transfer_stream(force_refresh),
            |stream| {
                let lp = local_path.clone();
                let fname = file_name.clone();
                let rfull = remote_full.clone();
                let key_ref = key.clone();
                let cancel_ref = cancel_token.clone();
                async move {
                    let res = run_streaming_upload(
                        stream.as_ref(),
                        tid,
                        &lp,
                        fname,
                        rfull,
                        &cancel_ref,
                        |updated, bps| self.record_task_step(&key_ref, updated.clone(), bps),
                    )
                    .await;
                    let _ = stream.close().await;
                    res
                }
            },
        )
        .await;
        self.finalize_worker_outcome(&key, outcome);
    }

    pub(crate) async fn drive_download_worker(
        &self,
        key: String,
        tid: TransferId,
        remote_path: String,
        local_dest: PathBuf,
        cancel_token: CancellationToken,
    ) {
        let outcome = execute_transfer_with_one_reconnect(
            &cancel_token,
            |force_refresh| self.open_transfer_stream(force_refresh),
            |stream| {
                let rpath = remote_path.clone();
                let ldest = local_dest.clone();
                let key_ref = key.clone();
                let cancel_ref = cancel_token.clone();
                async move {
                    let res = run_streaming_download(
                        stream.as_ref(),
                        tid,
                        &rpath,
                        &ldest,
                        &cancel_ref,
                        |updated, bps| self.record_task_step(&key_ref, updated.clone(), bps),
                    )
                    .await;
                    let _ = stream.close().await;
                    res
                }
            },
        )
        .await;
        self.finalize_worker_outcome(&key, outcome);
    }

    async fn open_transfer_stream(
        &self,
        force_refresh: bool,
    ) -> Result<Box<dyn BulkStream>, AppError> {
        if force_refresh {
            let fresh = self
                .runtime
                .refresh_tool_transport(&self.target)
                .await
                .map_err(|e| AppError::Transport(e.to_string()))?;
            fresh.open_bulk_stream(BulkChannelKind::FileTransfer).await
        } else {
            self.runtime
                .open_tool_bulk_stream(&self.target, BulkChannelKind::FileTransfer)
                .await
                .map_err(|e| AppError::Transport(e.to_string()))
        }
    }

    fn record_task_step(&self, key: &str, updated: TransferTask, bps: u64) {
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.get_mut(key) {
                entry.task = updated;
                entry.bytes_per_sec = bps;
            }
        }
        self.notify_queue_changed();
    }

    fn finalize_worker_outcome(&self, key: &str, outcome: Result<TransferTask, AppError>) {
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.get_mut(key) {
                entry.bytes_per_sec = 0;
                match outcome {
                    Ok(done_task) => entry.task = done_task,
                    Err(AppError::Cancelled(_)) => {
                        let _ = entry
                            .task
                            .transition_to(TransferState::Cancelled, Utc::now());
                    }
                    Err(err) => {
                        let _ = entry.task.mark_failed(err.to_string(), Utc::now());
                    }
                }
            }
        }
        self.notify_queue_changed();
    }
}

/// 判断文件传输失败是否属于可自动驱逐旧连接并同 `transfer_id` 续传一次的底层网络中断/超时。
pub fn is_recoverable_transport_error(err: &AppError, cancel: &CancellationToken) -> bool {
    !cancel.is_cancelled() && matches!(err, AppError::Transport(_) | AppError::Timeout(_))
}

/// 执行单条流式传输：当首次尝试遭遇底层网络断流/超时（如旧轻量连接路径失效）且未被用户取消时，
/// 自动以 `force_refresh = true` 驱逐重建连接并复用同一 `TransferId` 无缝续传一次。
pub async fn execute_transfer_with_one_reconnect<OpenFn, OpenFut, RunFn, RunFut>(
    cancel: &CancellationToken,
    mut open_stream: OpenFn,
    mut run_transfer: RunFn,
) -> Result<TransferTask, AppError>
where
    OpenFn: FnMut(bool) -> OpenFut,
    OpenFut: std::future::Future<Output = Result<Box<dyn BulkStream>, AppError>>,
    RunFn: FnMut(Box<dyn BulkStream>) -> RunFut,
    RunFut: std::future::Future<Output = Result<TransferTask, AppError>>,
{
    let first_attempt = match open_stream(false).await {
        Ok(stream) => run_transfer(stream).await,
        Err(err) => Err(err),
    };
    match first_attempt {
        Ok(done) => Ok(done),
        Err(first_err) if is_recoverable_transport_error(&first_err, cancel) => {
            let fresh_stream = open_stream(true).await?;
            run_transfer(fresh_stream).await
        }
        Err(err) => Err(err),
    }
}
