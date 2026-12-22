//! 首次启动官方托管云默认服务端地址注入行为外置集成测试：
//! - 无持久化 `ui_preferences.json`（真正首次启动）时，`server_url` 取编译期注入的默认值；
//! - 已有持久化配置（含显式清空为纯离线 LAN 模式）时保持原值，绝不被默认值覆盖。
//!
//! @author kongweiguang

use nndesk_desktop::desktop_prefs::{DEFAULT_SERVER_URL, DesktopPrefsManager};

#[test]
fn first_run_without_persisted_prefs_uses_compile_time_default_server_url() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 无 ui_preferences.json（首次启动）时，server_url 应等于编译期注入的默认值；
    // 本地构建未注入 NNDESK_DEFAULT_SERVER_URL 时该常量为空串，断言与常量恒等以保证 CI 注入时同样成立。
    let prefs = DesktopPrefsManager::load_with_isolation(dir.path(), true).ui_preferences();
    assert_eq!(prefs.server_url, DEFAULT_SERVER_URL);
    assert!(
        !DesktopPrefsManager::load_with_isolation(dir.path(), true)
            .has_explicit_ui_preferences(),
        "首次启动（无持久化偏好文件）不应标记为已显式保存"
    );
}

#[test]
fn existing_persisted_empty_server_url_is_preserved_not_overwritten() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 已持久化且显式清空 server_url（纯离线 LAN 模式）时，不得被编译期默认值覆盖。
    let json = r#"{
        "prevent_sleep": false,
        "clipboard_assist_auto_detect": true,
        "allow_same_account_control": true,
        "assist_auth_mode": "pin_only",
        "allow_assist_file_transfer": true,
        "mac_win": "command",
        "mac_alt": "option",
        "mac_ctrl": "control",
        "server_url": ""
    }"#;
    std::fs::write(dir.path().join("ui_preferences.json"), json).expect("write prefs");
    let prefs = DesktopPrefsManager::load_with_isolation(dir.path(), true).ui_preferences();
    assert_eq!(
        prefs.server_url, "",
        "已持久化的空 server_url（纯离线模式）必须保留为空，不得被默认地址覆盖"
    );
    assert!(
        DesktopPrefsManager::load_with_isolation(dir.path(), true).has_explicit_ui_preferences(),
        "存在持久化偏好文件时应标记为已显式保存"
    );
}

#[test]
fn existing_persisted_server_url_is_preserved_not_overwritten() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 已持久化的自定义 server_url（用户自部署服务器）必须原样保留。
    let custom = "https://selfhost.example.com";
    let json = format!(
        r#"{{
        "prevent_sleep": false,
        "clipboard_assist_auto_detect": true,
        "allow_same_account_control": true,
        "assist_auth_mode": "pin_only",
        "allow_assist_file_transfer": true,
        "mac_win": "command",
        "mac_alt": "option",
        "mac_ctrl": "control",
        "server_url": "{custom}"
    }}"#
    );
    std::fs::write(dir.path().join("ui_preferences.json"), json).expect("write prefs");
    let prefs = DesktopPrefsManager::load_with_isolation(dir.path(), true).ui_preferences();
    assert_eq!(
        prefs.server_url, custom,
        "已持久化的自定义 server_url 必须原样保留，不得被默认地址覆盖"
    );
}
