//! 64 KiB 磁盘真流式上传/下载、增量 BLAKE3 强校验与 `<dest>.nndpart` 取消/断网/篡改立即清理测试。
//!
//! @author kongweiguang

use std::time::Duration;

use nndesk_application::{AppError, ports::transport::BulkStream};
use nndesk_domain::{TransferId, TransferState};
use nndesk_mobile_core::tools::transfer_engine::{
    STREAM_CHUNK_BYTES, build_download_part_path, run_streaming_download, run_streaming_upload,
};
use nndesk_protocol::{BulkFrame, FileTransferFrame, bulk::compute_blake3};
use tempfile::tempdir;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio_util::sync::CancellationToken;

struct ChannelBulkStream {
    tx: mpsc::UnboundedSender<BulkFrame>,
    rx: AsyncMutex<mpsc::UnboundedReceiver<BulkFrame>>,
}

impl ChannelBulkStream {
    fn pair() -> (Self, Self) {
        let (tx_a, rx_b) = mpsc::unbounded_channel();
        let (tx_b, rx_a) = mpsc::unbounded_channel();
        (
            Self {
                tx: tx_a,
                rx: AsyncMutex::new(rx_a),
            },
            Self {
                tx: tx_b,
                rx: AsyncMutex::new(rx_b),
            },
        )
    }
}

#[async_trait::async_trait]
impl BulkStream for ChannelBulkStream {
    async fn send_frame(&self, frame: &BulkFrame) -> Result<(), AppError> {
        self.tx
            .send(frame.clone())
            .map_err(|_| AppError::Transport("channel closed".to_owned()))
    }

    async fn recv_frame(&self) -> Result<Option<BulkFrame>, AppError> {
        Ok(self.rx.lock().await.recv().await)
    }

    async fn close(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn streaming_upload_and_download_use_64kib_chunks_and_atomically_rename_nndpart() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dir = tempdir().expect("tempdir");
        // 350 KiB (> 5 * 64 KiB) 测试多块流式读写
        let raw_data: Vec<u8> = (0..358_400).map(|i| ((i * 7 + 13) % 251) as u8).collect();
        let expected_hash = compute_blake3(&raw_data);
        let upload_src = dir.path().join("recording.mp4");
        tokio::fs::write(&upload_src, &raw_data).await.unwrap();

        // 1. 验证 64KiB 真流式上传
        let (up_client, up_host) = ChannelBulkStream::pair();
        let host_up_job = tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::Offer {
                transfer_id,
                total_bytes,
                chunk_size,
                ..
            })) = up_host.recv_frame().await.unwrap()
            else {
                panic!("expected upload Offer");
            };
            assert_eq!(chunk_size as usize, STREAM_CHUNK_BYTES);
            up_host
                .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Accept {
                    transfer_id,
                    resume_offset: 0,
                }))
                .await
                .unwrap();

            let mut max_chunk = 0usize;
            let mut collected = Vec::with_capacity(total_bytes as usize);
            loop {
                match up_host.recv_frame().await.unwrap().unwrap() {
                    BulkFrame::FileTransfer(FileTransferFrame::Chunk { offset, data, .. }) => {
                        assert_eq!(offset as usize, collected.len());
                        assert!(data.len() <= STREAM_CHUNK_BYTES);
                        max_chunk = max_chunk.max(data.len());
                        collected.extend_from_slice(&data);
                    }
                    BulkFrame::FileTransfer(FileTransferFrame::Complete {
                        blake3_hash, ..
                    }) => {
                        assert_eq!(blake3_hash, expected_hash);
                        up_host
                            .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Ack {
                                transfer_id,
                                next_offset: collected.len() as u64,
                            }))
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected upload frame: {other:?}"),
                }
            }
            assert_eq!(max_chunk, STREAM_CHUNK_BYTES);
            collected
        });

        let cancel = CancellationToken::new();
        let up_task = run_streaming_upload(
            &up_client,
            TransferId::new(),
            &upload_src,
            "recording.mp4".to_owned(),
            "D:\\Uploads\\recording.mp4".to_owned(),
            &cancel,
            |_, _| {},
        )
        .await
        .expect("streaming upload");
        assert_eq!(up_task.state, TransferState::Completed);
        assert_eq!(up_task.verified_blake3, Some(expected_hash));
        let received_up = host_up_job.await.unwrap();
        assert_eq!(received_up, raw_data);

        // 1b. 验证复用原 transfer_id 断点续传上传（主机返回 resume_offset = 131_072，客户端跳过前两块并算出一致全量 BLAKE3）
        let resumed_tid = TransferId::new();
        let (res_client, res_host) = ChannelBulkStream::pair();
        let prefix_snapshot = raw_data[..131_072].to_vec();
        let host_resume_job = tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::Offer { transfer_id, .. })) =
                res_host.recv_frame().await.unwrap()
            else {
                panic!("expected resumed Offer");
            };
            assert_eq!(transfer_id, resumed_tid);
            res_host
                .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Accept {
                    transfer_id,
                    resume_offset: 131_072,
                }))
                .await
                .unwrap();

            let mut assembled = prefix_snapshot;
            loop {
                match res_host.recv_frame().await.unwrap().unwrap() {
                    BulkFrame::FileTransfer(FileTransferFrame::Chunk { offset, data, .. }) => {
                        assert_eq!(offset as usize, assembled.len());
                        assembled.extend_from_slice(&data);
                    }
                    BulkFrame::FileTransfer(FileTransferFrame::Complete {
                        blake3_hash, ..
                    }) => {
                        assert_eq!(blake3_hash, expected_hash);
                        res_host
                            .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Ack {
                                transfer_id,
                                next_offset: assembled.len() as u64,
                            }))
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected resumed upload frame: {other:?}"),
                }
            }
            assembled
        });

        let resumed_done = run_streaming_upload(
            &res_client,
            resumed_tid,
            &upload_src,
            "recording.mp4".to_owned(),
            "D:\\Uploads\\recording.mp4".to_owned(),
            &cancel,
            |_, _| {},
        )
        .await
        .expect("resumed upload");
        assert_eq!(resumed_done.id, resumed_tid);
        assert_eq!(resumed_done.verified_blake3, Some(expected_hash));
        assert_eq!(host_resume_job.await.unwrap(), raw_data);

        // 2. 验证 64KiB 真流式下载：先写 <dest>.nndpart，校验一致后原子 rename 为 <dest>
        let dest_path = dir.path().join("downloads").join("movie.mp4");
        let part_path = build_download_part_path(&dest_path);
        assert!(part_path.to_string_lossy().ends_with("movie.mp4.nndpart"));

        let (dl_client, dl_host) = ChannelBulkStream::pair();
        let data_for_host = raw_data.clone();
        let part_check = part_path.clone();
        let dest_check = dest_path.clone();
        let host_dl_job = tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::DownloadRequest {
                transfer_id,
                resume_offset,
                ..
            })) = dl_host.recv_frame().await.unwrap()
            else {
                panic!("expected DownloadRequest");
            };
            assert_eq!(resume_offset, 0);
            dl_host
                .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Offer {
                    transfer_id,
                    file_name: "movie.mp4".to_owned(),
                    remote_path: "D:\\Videos\\movie.mp4".to_owned(),
                    total_bytes: data_for_host.len() as u64,
                    chunk_size: STREAM_CHUNK_BYTES as u32,
                    blake3_hash: [0u8; 32],
                }))
                .await
                .unwrap();
            let _ = dl_host.recv_frame().await.unwrap();

            for (idx, chunk) in data_for_host.chunks(STREAM_CHUNK_BYTES).enumerate() {
                dl_host
                    .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                        transfer_id,
                        offset: (idx * STREAM_CHUNK_BYTES) as u64,
                        data: chunk.to_vec(),
                    }))
                    .await
                    .unwrap();
                if idx == 1 {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    assert!(part_check.exists(), ".nndpart must exist during download");
                    assert!(
                        !dest_check.exists(),
                        "final dest must not exist before verification"
                    );
                }
            }
            dl_host
                .send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Complete {
                    transfer_id,
                    blake3_hash: expected_hash,
                }))
                .await
                .unwrap();
            let ack = dl_host.recv_frame().await.unwrap();
            assert!(matches!(
                ack,
                Some(BulkFrame::FileTransfer(FileTransferFrame::Ack { .. }))
            ));
        });

        let dl_task = run_streaming_download(
            &dl_client,
            TransferId::new(),
            "D:\\Videos\\movie.mp4",
            &dest_path,
            &cancel,
            |_, _| {},
        )
        .await
        .expect("streaming download");
        host_dl_job.await.unwrap();

        assert_eq!(dl_task.state, TransferState::Completed);
        assert_eq!(dl_task.verified_blake3, Some(expected_hash));
        assert!(
            !part_path.exists(),
            ".nndpart must be renamed away on success"
        );
        let saved_bytes = tokio::fs::read(&dest_path).await.unwrap();
        assert_eq!(saved_bytes, raw_data);
    });
}

#[test]
fn streaming_download_immediately_deletes_nndpart_on_cancel_disconnect_or_hash_mismatch() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dir = tempdir().expect("tempdir");

        // 场景 A：下载中途阻塞等待下一块时用户取消 -> 立即唤醒并删除 .nndpart
        let dest_cancel = dir.path().join("cancel_case.bin");
        let part_cancel = build_download_part_path(&dest_cancel);
        let (c1, h1) = ChannelBulkStream::pair();
        let cancel_tok = CancellationToken::new();
        let cancel_trigger = cancel_tok.clone();

        tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::DownloadRequest {
                transfer_id,
                ..
            })) = h1.recv_frame().await.unwrap()
            else {
                return;
            };
            h1.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Offer {
                transfer_id,
                file_name: "cancel_case.bin".to_owned(),
                remote_path: "/tmp/cancel_case.bin".to_owned(),
                total_bytes: 200_000,
                chunk_size: STREAM_CHUNK_BYTES as u32,
                blake3_hash: [0u8; 32],
            }))
            .await
            .unwrap();
            let _ = h1.recv_frame().await;
            h1.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                transfer_id,
                offset: 0,
                data: vec![0xAA; 65_536],
            }))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            cancel_trigger.cancel();
            // 保持 h1 存活验证客户端即使在 recv_frame 挂起时也能被 CancellationToken 立即唤醒
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let res_cancel = run_streaming_download(
            &c1,
            TransferId::new(),
            "/tmp/cancel_case.bin",
            &dest_cancel,
            &cancel_tok,
            |_, _| {},
        )
        .await;
        assert!(matches!(res_cancel, Err(AppError::Cancelled(_))));
        assert!(
            !part_cancel.exists(),
            "cancelled .nndpart must be deleted immediately"
        );
        assert!(!dest_cancel.exists());

        // 场景 B：下载中途断网（对端流关闭 EOF）-> 立即删除残缺 .nndpart
        let dest_drop = dir.path().join("drop_case.bin");
        let part_drop = build_download_part_path(&dest_drop);
        let (c2, h2) = ChannelBulkStream::pair();
        tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::DownloadRequest {
                transfer_id,
                ..
            })) = h2.recv_frame().await.unwrap()
            else {
                return;
            };
            h2.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Offer {
                transfer_id,
                file_name: "drop_case.bin".to_owned(),
                remote_path: "/tmp/drop_case.bin".to_owned(),
                total_bytes: 131_072,
                chunk_size: STREAM_CHUNK_BYTES as u32,
                blake3_hash: [0u8; 32],
            }))
            .await
            .unwrap();
            let _ = h2.recv_frame().await;
            h2.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                transfer_id,
                offset: 0,
                data: vec![0x55; 65_536],
            }))
            .await
            .unwrap();
            drop(h2);
        });

        let res_drop = run_streaming_download(
            &c2,
            TransferId::new(),
            "/tmp/drop_case.bin",
            &dest_drop,
            &CancellationToken::new(),
            |_, _| {},
        )
        .await;
        assert!(res_drop.is_err());
        assert!(
            !part_drop.exists(),
            "disconnected .nndpart must be deleted immediately"
        );
        assert!(!dest_drop.exists());

        // 场景 C：BLAKE3 完整性校验不匹配 -> 回发 Reject 并立即删除 .nndpart
        let dest_corrupt = dir.path().join("corrupt_case.bin");
        let part_corrupt = build_download_part_path(&dest_corrupt);
        let (c3, h3) = ChannelBulkStream::pair();
        let reject_watcher = tokio::spawn(async move {
            let Some(BulkFrame::FileTransfer(FileTransferFrame::DownloadRequest {
                transfer_id,
                ..
            })) = h3.recv_frame().await.unwrap()
            else {
                panic!("expected DownloadRequest");
            };
            h3.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Offer {
                transfer_id,
                file_name: "corrupt_case.bin".to_owned(),
                remote_path: "/tmp/corrupt_case.bin".to_owned(),
                total_bytes: 1024,
                chunk_size: STREAM_CHUNK_BYTES as u32,
                blake3_hash: [0u8; 32],
            }))
            .await
            .unwrap();
            let _ = h3.recv_frame().await;
            h3.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Chunk {
                transfer_id,
                offset: 0,
                data: vec![0x11; 1024],
            }))
            .await
            .unwrap();
            h3.send_frame(&BulkFrame::FileTransfer(FileTransferFrame::Complete {
                transfer_id,
                blake3_hash: [0xFF; 32], // 故意伪造错误哈希
            }))
            .await
            .unwrap();
            h3.recv_frame().await.unwrap()
        });

        let res_corrupt = run_streaming_download(
            &c3,
            TransferId::new(),
            "/tmp/corrupt_case.bin",
            &dest_corrupt,
            &CancellationToken::new(),
            |_, _| {},
        )
        .await;
        assert!(res_corrupt.is_err());
        assert!(
            !part_corrupt.exists(),
            "corrupted .nndpart must be deleted immediately"
        );
        assert!(!dest_corrupt.exists());
        let reply = reject_watcher.await.unwrap();
        assert!(matches!(
            reply,
            Some(BulkFrame::FileTransfer(FileTransferFrame::Reject { .. }))
        ));
    });
}
