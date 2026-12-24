//! Plane 3 批量文件传输、增量 BLAKE3 与 WebRTC 15 KiB 分片重组的 `wasm-bindgen` 导出层。
//!
//! 设计原因：从 `wasm_exports.rs` 拆出批量流与分片重组绑定，保持单文件 <= 500 行、高内聚；
//! 文件传输 `Chunk.data` 全程以 `Uint8Array` 二进制直传，杜绝 JSON/Base64 膨胀与 OOM。
//!
//! @author kongweiguang

use js_sys::{Array, Object, Reflect, Uint8Array};
use nndesk_domain::TransferId;
use nndesk_protocol::{
    BulkChannelKind, BulkFrame, FileBrowserFrame, FileTransferFrame, decode_bulk_frame,
};
use wasm_bindgen::prelude::*;

use crate::codec::{
    StreamingBlake3, WebDcReassembler, decode_webrtc_bulk_mux, encode_file_browser_bulk_frame,
    encode_file_chunk_bulk_frame, encode_file_complete_bulk_frame, encode_file_offer_bulk_frame,
    encode_file_transfer_ctrl_frame, encode_webrtc_bulk_mux, parse_transfer_id, split_dc_chunks,
};
use crate::file_transfer_compat::sanitize_resolved_path;

fn js_err(msg: impl Into<String>) -> JsValue {
    JsValue::from_str(&msg.into())
}

/// 将逻辑消息切分为 <=15 KiB 的 WebRTC DataChannel 分片数组（9B 分片头）。
#[wasm_bindgen]
pub fn wasm_split_dc_chunks(kind: u8, msg_id: u32, payload: &[u8]) -> Result<Array, JsValue> {
    let chunks = split_dc_chunks(kind, msg_id, payload).map_err(js_err)?;
    let arr = Array::new_with_length(chunks.len() as u32);
    for (idx, chunk) in chunks.into_iter().enumerate() {
        arr.set(idx as u32, Uint8Array::from(chunk.as_slice()).into());
    }
    Ok(arr)
}

/// 供 JS 持有的有界 WebRTC 分片重组器（按通道实例化，支持查询丢片数以锁 P 帧请求 IDR）。
#[wasm_bindgen]
pub struct WasmDcReassembler {
    inner: WebDcReassembler,
}

impl Default for WasmDcReassembler {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmDcReassembler {
    /// 创建新重组器。
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            inner: WebDcReassembler::new(),
        }
    }

    /// 喂入单个分片；返回 `{ done, kind, payload, dropped_delta }`。
    pub fn push(&mut self, chunk: &[u8]) -> Result<JsValue, JsValue> {
        let step = self.inner.push_chunk(chunk).map_err(js_err)?;
        let obj = Object::new();
        let _ = Reflect::set(
            &obj,
            &"dropped_delta".into(),
            &JsValue::from(step.dropped_delta as f64),
        );
        if let Some((kind, data)) = step.completed {
            let _ = Reflect::set(&obj, &"done".into(), &JsValue::TRUE);
            let _ = Reflect::set(&obj, &"kind".into(), &JsValue::from(kind));
            let _ = Reflect::set(
                &obj,
                &"payload".into(),
                &Uint8Array::from(data.as_slice()).into(),
            );
        } else {
            let _ = Reflect::set(&obj, &"done".into(), &JsValue::FALSE);
        }
        Ok(obj.into())
    }

    /// 清空全部挂起残缺消息。
    pub fn reset(&mut self) {
        self.inner.reset();
    }
}

/// 供 `web/files.js` 流式分块上传/下载使用的增量 BLAKE3 哈希器（恒定 O(1) 内存）。
#[wasm_bindgen]
pub struct WasmBlake3Hasher {
    inner: StreamingBlake3,
}

impl Default for WasmBlake3Hasher {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmBlake3Hasher {
    /// 创建新哈希器。
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            inner: StreamingBlake3::new(),
        }
    }

    /// 喂入一个 64 KiB 分块。
    pub fn update(&mut self, chunk: &[u8]) {
        self.inner.update(chunk);
    }

    /// 返回 64 字符小写十六进制最终摘要。
    pub fn finalize_hex(&self) -> String {
        self.inner.finalize_hex()
    }
}

/// 编码 Plane 3 文件 `Offer` 帧。
#[wasm_bindgen]
pub fn wasm_encode_file_offer(
    transfer_id: &str,
    file_name: String,
    remote_path: String,
    total_bytes: f64,
    chunk_size: u32,
    blake3_hex: &str,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_file_offer_bulk_frame(
        transfer_id,
        file_name,
        remote_path,
        total_bytes as u64,
        chunk_size,
        blake3_hex,
    )
    .map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 编码 Plane 3 单个 `64 KiB` 文件 `Chunk` 帧（零 JSON/Base64 拷贝膨胀）。
#[wasm_bindgen]
pub fn wasm_encode_file_chunk(
    transfer_id: &str,
    offset: f64,
    data: &[u8],
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_file_chunk_bulk_frame(transfer_id, offset as u64, data).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 编码 Plane 3 文件 `Complete` 帧。
#[wasm_bindgen]
pub fn wasm_encode_file_complete(
    transfer_id: &str,
    blake3_hex: &str,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_file_complete_bulk_frame(transfer_id, blake3_hex).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 编码 Plane 3 文件控制帧：`Accept` / `Ack` / `Reject` / `Cancel` / `DownloadRequest`。
#[wasm_bindgen]
pub fn wasm_encode_file_ctrl(
    action: &str,
    transfer_id: &str,
    offset_or_zero: f64,
    text_arg: String,
) -> Result<Uint8Array, JsValue> {
    let id = parse_transfer_id(transfer_id).map_err(js_err)?;
    let frame = match action {
        "accept" => FileTransferFrame::Accept {
            transfer_id: id,
            resume_offset: offset_or_zero as u64,
        },
        "ack" => FileTransferFrame::Ack {
            transfer_id: id,
            next_offset: offset_or_zero as u64,
        },
        "reject" => FileTransferFrame::Reject {
            transfer_id: id,
            reason: text_arg,
        },
        "cancel" => FileTransferFrame::Cancel {
            transfer_id: id,
            reason: text_arg,
        },
        "download_request" => FileTransferFrame::DownloadRequest {
            transfer_id: id,
            remote_path: text_arg,
            resume_offset: offset_or_zero as u64,
        },
        other => return Err(js_err(format!("未知文件控制动作：{other}"))),
    };
    let bytes = encode_file_transfer_ctrl_frame(frame).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 编码 Plane 3 远端文件浏览器请求帧（`list_roots` / `list_dir` / `create_dir`）。
#[wasm_bindgen]
pub fn wasm_encode_file_browser(
    action: &str,
    path: String,
    name: String,
) -> Result<Uint8Array, JsValue> {
    let frame = match action {
        "list_roots" => FileBrowserFrame::ListRoots,
        "list_dir" => FileBrowserFrame::ListDir { path },
        "create_dir" => FileBrowserFrame::CreateDir {
            parent_path: path,
            name,
        },
        other => return Err(js_err(format!("未知文件浏览动作：{other}"))),
    };
    let bytes = encode_file_browser_bulk_frame(frame).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 解码 Plane 3 `BulkFrame`（文件块 `Chunk.data` 以 `Uint8Array` 原样返回，不做 Array 逐元素装箱）。
#[wasm_bindgen]
pub fn wasm_decode_bulk_frame(framed: &[u8]) -> Result<JsValue, JsValue> {
    let frame = decode_bulk_frame(framed).map_err(|e| js_err(e.to_string()))?;
    bulk_frame_to_js(frame)
}

/// 包装 WebRTC `nndesk-bulk` 复用前缀 `[1B BulkChannelKind][4B BE stream_id]` + 已编码 `BulkFrame`。
#[wasm_bindgen]
pub fn wasm_wrap_webrtc_bulk(
    channel_kind: u8,
    stream_id: u32,
    framed_bulk: &[u8],
) -> Result<Uint8Array, JsValue> {
    let kind = BulkChannelKind::from_byte(channel_kind).map_err(|e| js_err(e.to_string()))?;
    let frame = decode_bulk_frame(framed_bulk).map_err(|e| js_err(e.to_string()))?;
    let muxed = encode_webrtc_bulk_mux(kind, stream_id, &frame).map_err(js_err)?;
    Ok(Uint8Array::from(muxed.as_slice()))
}

/// 解包 WebRTC `nndesk-bulk` 复用载荷，返回 `{ channel_kind, stream_id, frame }`。
#[wasm_bindgen]
pub fn wasm_unwrap_webrtc_bulk(muxed: &[u8]) -> Result<JsValue, JsValue> {
    let (kind, stream_id, frame) = decode_webrtc_bulk_mux(muxed).map_err(js_err)?;
    let obj = Object::new();
    let _ = Reflect::set(&obj, &"channel_kind".into(), &JsValue::from(kind as u8));
    let _ = Reflect::set(&obj, &"stream_id".into(), &JsValue::from(stream_id));
    let _ = Reflect::set(&obj, &"frame".into(), &bulk_frame_to_js(frame)?);
    Ok(obj.into())
}

/// 统一写入 `Accept` 与 `AcceptWithPath` 的 JS 对象契约字段，避免双变体字段名或类型漂移；
/// 仅在路径通过 `sanitize_resolved_path` 校验后才写入 `resolved_path` 自有属性，非法值直接省略。
fn set_accept_fields(
    obj: &Object,
    transfer_id: TransferId,
    resume_offset: u64,
    resolved_path: Option<&str>,
) {
    let _ = Reflect::set(obj, &"type".into(), &"accept".into());
    let _ = Reflect::set(
        obj,
        &"transfer_id".into(),
        &transfer_id.0.to_string().into(),
    );
    let _ = Reflect::set(
        obj,
        &"resume_offset".into(),
        &JsValue::from(resume_offset as f64),
    );
    if let Some(path) = resolved_path {
        let _ = Reflect::set(obj, &"resolved_path".into(), &path.into());
    }
}

/// 将 `BulkFrame` 转换为高效 JS 对象，确保文件传输 `Chunk` 与 `blake3_hash` 零冗余开销。
fn bulk_frame_to_js(frame: BulkFrame) -> Result<JsValue, JsValue> {
    if let BulkFrame::FileTransfer(ft) = frame {
        let obj = Object::new();
        let _ = Reflect::set(&obj, &"plane".into(), &"file_transfer".into());
        match ft {
            FileTransferFrame::Offer {
                transfer_id,
                file_name,
                remote_path,
                total_bytes,
                chunk_size,
                blake3_hash,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"offer".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"file_name".into(), &file_name.into());
                let _ = Reflect::set(&obj, &"remote_path".into(), &remote_path.into());
                let _ = Reflect::set(
                    &obj,
                    &"total_bytes".into(),
                    &JsValue::from(total_bytes as f64),
                );
                let _ = Reflect::set(&obj, &"chunk_size".into(), &JsValue::from(chunk_size));
                let _ = Reflect::set(&obj, &"blake3_hex".into(), &hex::encode(blake3_hash).into());
            }
            FileTransferFrame::Accept {
                transfer_id,
                resume_offset,
            } => {
                set_accept_fields(&obj, transfer_id, resume_offset, None);
            }
            FileTransferFrame::AcceptWithPath {
                transfer_id,
                resume_offset,
                resolved_path,
            } => {
                set_accept_fields(
                    &obj,
                    transfer_id,
                    resume_offset,
                    sanitize_resolved_path(&resolved_path),
                );
            }
            FileTransferFrame::Reject {
                transfer_id,
                reason,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"reject".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"reason".into(), &reason.into());
            }
            FileTransferFrame::Chunk {
                transfer_id,
                offset,
                data,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"chunk".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"offset".into(), &JsValue::from(offset as f64));
                let _ = Reflect::set(
                    &obj,
                    &"data".into(),
                    &Uint8Array::from(data.as_slice()).into(),
                );
            }
            FileTransferFrame::Ack {
                transfer_id,
                next_offset,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"ack".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(
                    &obj,
                    &"next_offset".into(),
                    &JsValue::from(next_offset as f64),
                );
            }
            FileTransferFrame::Complete {
                transfer_id,
                blake3_hash,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"complete".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"blake3_hex".into(), &hex::encode(blake3_hash).into());
            }
            FileTransferFrame::Cancel {
                transfer_id,
                reason,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"cancel".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"reason".into(), &reason.into());
            }
            FileTransferFrame::DownloadRequest {
                transfer_id,
                remote_path,
                resume_offset,
            } => {
                let _ = Reflect::set(&obj, &"type".into(), &"download_request".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
                let _ = Reflect::set(&obj, &"remote_path".into(), &remote_path.into());
                let _ = Reflect::set(
                    &obj,
                    &"resume_offset".into(),
                    &JsValue::from(resume_offset as f64),
                );
            }
            FileTransferFrame::StreamRangeRequest { transfer_id, .. } => {
                let _ = Reflect::set(&obj, &"type".into(), &"stream_range_request".into());
                let _ = Reflect::set(
                    &obj,
                    &"transfer_id".into(),
                    &transfer_id.0.to_string().into(),
                );
            }
        }
        return Ok(obj.into());
    }
    serde_wasm_bindgen::to_value(&frame).map_err(|e| js_err(e.to_string()))
}
