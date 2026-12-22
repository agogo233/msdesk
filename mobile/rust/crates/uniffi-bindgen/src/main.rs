//! NNDesk 移动端 UniFFI Kotlin/Swift 绑定代码生成 CLI 入口，锁定工作区同一 `uniffi` 版本。
//!
//! @author kongweiguang

/// 启动 UniFFI 官方命令行绑定生成器，根据编译产出的动态库提取元数据并生成目标语言源码。
fn main() {
    uniffi::uniffi_bindgen_main()
}
