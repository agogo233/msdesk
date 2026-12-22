//! 移动端双向文件浏览与传输任务队列客户端（`MobileFileTransferClient`）：
//! 暴露给 Android 工具层的远端目录导航、新建文件夹与流式任务入队/取消/重试 UniFFI 接口。
//!
//! @author kongweiguang

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::Utc;
use nndesk_domain::{TransferState, TransferTask};
use nndesk_protocol::FileBrowserFrame;
use tokio_util::sync::CancellationToken;

use crate::{
    error::MobileError,
    runtime::MobileCoreRuntime,
    tools::transfer_engine::{execute_browser_rpc, parse_dir_listing_frame},
    types::{
        MobileFsDirectoryListing, MobileToolTarget, MobileTransferItem, MobileTransferListener,
    },
};

#[derive(Clone)]
pub(crate) struct TrackedTransferEntry {
    pub(crate) task: TransferTask,
    pub(crate) bytes_per_sec: u64,
    pub(crate) cancel_token: CancellationToken,
    pub(crate) retry_spec: RetryTransferSpec,
}

#[derive(Clone)]
pub(crate) enum RetryTransferSpec {
    Upload {
        local_file_path: String,
        display_file_name: Option<String>,
        remote_dir_path: String,
    },
    Download {
        remote_file_path: String,
        local_dest_path: String,
    },
}

/// 移动端流式双向文件浏览与传输客户端对象（UniFFI 导出）。
#[derive(uniffi::Object)]
pub struct MobileFileTransferClient {
    pub(crate) runtime: Arc<MobileCoreRuntime>,
    pub(crate) target: MobileToolTarget,
    pub(crate) listener: Arc<dyn MobileTransferListener>,
    pub(crate) entries: Arc<Mutex<BTreeMap<String, TrackedTransferEntry>>>,
    pub(crate) client_cancel: CancellationToken,
    pub(crate) closed: AtomicBool,
}

impl MobileFileTransferClient {
    /// 构造新的文件传输客户端实例，持有根级 `CancellationToken` 以统管全部在途流任务。
    pub(crate) fn new_instance(
        runtime: Arc<MobileCoreRuntime>,
        target: MobileToolTarget,
        listener: Arc<dyn MobileTransferListener>,
    ) -> Self {
        Self {
            runtime,
            target,
            listener,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            client_cancel: CancellationToken::new(),
            closed: AtomicBool::new(false),
        }
    }
}

impl Drop for MobileFileTransferClient {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.client_cancel.cancel();
        self.cancel_all_inflight();
    }
}

#[uniffi::export]
impl MobileFileTransferClient {
    /// 列出远端电脑“此电脑”盘符与桌面/文档/下载快捷根目录。
    pub async fn list_remote_roots(
        self: Arc<Self>,
    ) -> Result<MobileFsDirectoryListing, MobileError> {
        let c = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move {
                let transport = c.runtime.resolve_tool_transport(&c.target).await?;
                let frame = match execute_browser_rpc(
                    transport.as_ref(),
                    FileBrowserFrame::ListRoots,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(_) => {
                        let fresh = c.runtime.refresh_tool_transport(&c.target).await?;
                        execute_browser_rpc(fresh.as_ref(), FileBrowserFrame::ListRoots).await?
                    }
                };
                parse_dir_listing_frame(frame)
            })
            .await
    }

    /// 列出远端指定目录的直接子项（文件夹优先排序，空串等价于 `list_remote_roots`）。
    pub async fn list_remote_dir(
        self: Arc<Self>,
        path: String,
    ) -> Result<MobileFsDirectoryListing, MobileError> {
        if path.trim().is_empty() {
            return self.list_remote_roots().await;
        }
        let c = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move {
                let req = FileBrowserFrame::ListDir {
                    path: path.trim().to_owned(),
                };
                let transport = c.runtime.resolve_tool_transport(&c.target).await?;
                let frame = match execute_browser_rpc(transport.as_ref(), req.clone()).await {
                    Ok(reply) => reply,
                    Err(_) => {
                        let fresh = c.runtime.refresh_tool_transport(&c.target).await?;
                        execute_browser_rpc(fresh.as_ref(), req).await?
                    }
                };
                parse_dir_listing_frame(frame)
            })
            .await
    }

    /// 在远端指定父目录下创建新文件夹并返回新文件夹完整路径。
    pub async fn create_remote_dir(
        self: Arc<Self>,
        parent_path: String,
        name: String,
    ) -> Result<String, MobileError> {
        let clean_parent = parent_path.trim().to_owned();
        let clean_name = validate_folder_name(&name)?;
        if clean_parent.is_empty() {
            return Err(MobileError::invalid_arg(
                "请先进入具体磁盘或文件夹后再新建目录",
            ));
        }
        let c = Arc::clone(&self);
        self.runtime
            .spawn_on_tokio(async move {
                let req = FileBrowserFrame::CreateDir {
                    parent_path: clean_parent,
                    name: clean_name,
                };
                let transport = c.runtime.resolve_tool_transport(&c.target).await?;
                let reply = match execute_browser_rpc(transport.as_ref(), req.clone()).await {
                    Ok(r) => r,
                    Err(_) => {
                        let fresh = c.runtime.refresh_tool_transport(&c.target).await?;
                        execute_browser_rpc(fresh.as_ref(), req).await?
                    }
                };
                match reply {
                    FileBrowserFrame::OpResult { ok: true, path, .. } => Ok(path),
                    FileBrowserFrame::OpResult {
                        ok: false, error, ..
                    } => Err(MobileError::Storage {
                        reason: error.unwrap_or_else(|| "远端新建文件夹失败".to_owned()),
                    }),
                    other => Err(MobileError::Protocol {
                        reason: format!("新建目录返回意外帧：{other:?}"),
                    }),
                }
            })
            .await
    }

    /// 将手机本地文件加入 64 KiB 真流式上传队列，立即返回 `transfer_id` 并在后台边传边算 BLAKE3。
    pub async fn enqueue_upload(
        self: Arc<Self>,
        local_file_path: String,
        display_file_name: Option<String>,
        remote_dir_path: String,
    ) -> Result<String, MobileError> {
        self.enqueue_upload_with_id(None, local_file_path, display_file_name, remote_dir_path)
            .await
    }

    /// 将远端文件加入 64 KiB 真流式下载队列，立即返回 `transfer_id`（先落盘 `.nndpart`，校验通过后原子 `rename`）。
    pub async fn enqueue_download(
        self: Arc<Self>,
        remote_file_path: String,
        local_dest_path: String,
    ) -> Result<String, MobileError> {
        self.enqueue_download_with_id(None, remote_file_path, local_dest_path)
            .await
    }

    /// 取消进行中或排队中的传输任务（0ms 唤醒后台协程并立即清理残缺 `.nndpart`）。
    pub fn cancel_transfer(&self, transfer_id: String) {
        let mut updated = false;
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.get_mut(transfer_id.trim()) {
                entry.cancel_token.cancel();
                if entry
                    .task
                    .transition_to(TransferState::Cancelled, Utc::now())
                    .is_ok()
                {
                    entry.bytes_per_sec = 0;
                    updated = true;
                }
            }
        }
        if updated {
            self.notify_queue_changed();
        }
    }

    /// 一键重试已失败或已取消的传输任务：复用原 `transfer_id` 使被控端命中 `.{id}.nndesk.part` 真断点续传且零孤儿残留。
    pub async fn retry_transfer(
        self: Arc<Self>,
        transfer_id: String,
    ) -> Result<String, MobileError> {
        let (orig_id, spec) = {
            let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let existing = guard
                .get(transfer_id.trim())
                .ok_or_else(|| MobileError::NotFound {
                    reason: format!("未找到传输任务 {transfer_id}"),
                })?
                .clone();
            if !matches!(
                existing.task.state,
                TransferState::Failed | TransferState::Cancelled
            ) {
                return Err(MobileError::Conflict {
                    reason: "仅失败或已取消的任务支持重试".to_owned(),
                });
            }
            existing.cancel_token.cancel();
            (existing.task.id, existing.retry_spec)
        };
        match spec {
            RetryTransferSpec::Upload {
                local_file_path,
                display_file_name,
                remote_dir_path,
            } => {
                self.enqueue_upload_with_id(
                    Some(orig_id),
                    local_file_path,
                    display_file_name,
                    remote_dir_path,
                )
                .await
            }
            RetryTransferSpec::Download {
                remote_file_path,
                local_dest_path,
            } => {
                self.enqueue_download_with_id(Some(orig_id), remote_file_path, local_dest_path)
                    .await
            }
        }
    }

    /// 清空全部已完成或已取消的历史任务记录。
    pub fn clear_completed_transfers(&self) {
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            guard.retain(|_, entry| {
                !matches!(
                    entry.task.state,
                    TransferState::Completed | TransferState::Cancelled
                )
            });
        }
        self.notify_queue_changed();
    }

    /// 读取当前传输队列快照（按创建时间倒序）。
    pub fn list_transfers(&self) -> Vec<MobileTransferItem> {
        self.collect_transfer_items()
    }

    /// 关闭文件传输客户端并中止进行中任务。
    pub async fn close_client(self: Arc<Self>) {
        self.closed.store(true, Ordering::Release);
        self.client_cancel.cancel();
        self.cancel_all_inflight();
    }
}

fn validate_folder_name(raw: &str) -> Result<String, MobileError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.len() > 255 {
        return Err(MobileError::invalid_arg("文件夹名称无效"));
    }
    if trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return Err(MobileError::invalid_arg("文件夹名称包含非法字符"));
    }
    Ok(trimmed.to_owned())
}
