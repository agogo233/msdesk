//! Plane 3 文件传输协议兼容性辅助逻辑（跨平台纯 Rust，宿主端可单测）。
//!
//! 设计原因：从已超过 500 行的 `src/codec.rs` 独立拆分，集中承载新增线缆变体向 JS 投影前的
//! 路径安全校验规则，避免在仅 `wasm32` 编译的 `src/wasm_bulk_exports.rs` 中内联业务约束。
//!
//! @author kongweiguang

use nndesk_protocol::MAX_APP_PATH_BYTES;

/// 对齐主仓上传确认的路径校验规则，在构造 JS 字符串前拦截空值、超长与控制字符，
/// 非法路径降级忽略而不中断合法的断点续传。
pub fn sanitize_resolved_path(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_APP_PATH_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
}
