//! W3C `KeyboardEvent.code` → USB HID Usage Page 0x07 与 Windows PS/2 Set-1 扫描码映射桥。
//!
//! 设计原因：完全复用 `nndesk-protocol::hid` 唯一跨平台键码枢纽，杜绝在 JS 层手写第二套容易
//! 漂移的扫描码表；同时根据本地浏览器 OS 与远端被控 OS（如 Windows 控 macOS 或 macOS 控 Windows）
//! 通过 `ModifierMappingPolicy` 自动处理 `Ctrl`/`Cmd` 互换，确保快捷键体验与桌面端完全一致。
//!
//! @author kongweiguang

use nndesk_domain::DeviceOs;
use nndesk_protocol::hid::{
    MacKeyMapping, ModifierMappingPolicy, hid_to_win_scancode, key_name_to_hid,
};
use nndesk_protocol::{KeyState, ModifierFlags, ReliableInputEvent};

/// 将 W3C `KeyboardEvent.code` 规范化为 `nndesk_protocol::hid::key_name_to_hid` 可识别的键名，
/// 返回对应的 USB HID Usage ID。
///
/// 约束：浏览器 `KeyboardEvent.code` 以 `KeyA`、`Digit1`、`ArrowUp`、`ControlLeft` 等物理键位命名，
/// 物理键位不受当前系统输入法或键盘布局影响，因此必须优先使用 `event.code` 而非 `event.key`。
pub fn dom_code_to_hid(code: &str) -> Option<u16> {
    if let Some(letter) = code.strip_prefix("Key")
        && letter.len() == 1
        && letter.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return key_name_to_hid(letter);
    }
    if let Some(digit) = code.strip_prefix("Digit")
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return key_name_to_hid(digit);
    }

    let mapped = match code {
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" | "IntlYen" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Backquote" => "`",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "IntlBackslash" => "intlbackslash",
        "Space" => "space",
        "Enter" => "enter",
        "Escape" => "escape",
        "Backspace" => "backspace",
        "Tab" => "tab",
        "CapsLock" => "capslock",
        "NumLock" => "numlock",
        "ScrollLock" => "scrolllock",
        "PrintScreen" => "printscreen",
        "Pause" => "pause",
        "Insert" => "insert",
        "Delete" => "delete",
        "Home" => "home",
        "End" => "end",
        "PageUp" => "pageup",
        "PageDown" => "pagedown",
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        "ContextMenu" => "contextmenu",
        "ControlLeft" => "controlleft",
        "ControlRight" => "controlright",
        "ShiftLeft" => "shiftleft",
        "ShiftRight" => "shiftright",
        "AltLeft" => "altleft",
        "AltRight" => "altright",
        "MetaLeft" | "OSLeft" => "metaleft",
        "MetaRight" | "OSRight" => "metaright",
        "Numpad0" => "numpad0",
        "Numpad1" => "numpad1",
        "Numpad2" => "numpad2",
        "Numpad3" => "numpad3",
        "Numpad4" => "numpad4",
        "Numpad5" => "numpad5",
        "Numpad6" => "numpad6",
        "Numpad7" => "numpad7",
        "Numpad8" => "numpad8",
        "Numpad9" => "numpad9",
        "NumpadDecimal" => "numpaddecimal",
        "NumpadDivide" => "numpaddivide",
        "NumpadMultiply" => "numpadmultiply",
        "NumpadSubtract" => "numpadsubtract",
        "NumpadAdd" => "numpadadd",
        "NumpadEnter" => "numpadenter",
        "NumpadEqual" => "numpadequal",
        "AudioVolumeMute" => "audiovolumemute",
        "AudioVolumeUp" => "audiovolumeup",
        "AudioVolumeDown" => "audiovolumedown",
        other => other,
    };
    key_name_to_hid(mapped)
}

/// 构造发往远端的 `ReliableInputEvent::Key`：将浏览器物理键位转换为目标 OS 适配后的 HID 与 Set-1 扫描码。
///
/// 取舍：当 `swap_ctrl_cmd == true` 且本地与远端 OS 跨 Windows/Linux ↔ macOS 时自动应用
/// `ModifierMappingPolicy::for_os_pair` 重映射修饰键与标志位；若键位无法识别则返回 `None`，
/// 调用方直接忽略而非发送 0 键码污染远端输入队列。
pub fn build_key_event(
    dom_code: &str,
    pressed: bool,
    modifier_bits: u8,
    local_os: DeviceOs,
    remote_os: DeviceOs,
    swap_ctrl_cmd: bool,
) -> Option<ReliableInputEvent> {
    let raw_hid = dom_code_to_hid(dom_code)?;
    let policy = if swap_ctrl_cmd {
        ModifierMappingPolicy::for_os_pair(local_os, remote_os, MacKeyMapping::ctrl_command_swap())
    } else {
        ModifierMappingPolicy::Identity
    };
    let remapped_hid = policy.remap_hid_usage(raw_hid);
    let remapped_mods = policy.remap_modifier_flags(ModifierFlags(modifier_bits));
    let scancode = hid_to_win_scancode(remapped_hid)
        .map(|sc| sc.to_wire_scancode())
        .unwrap_or(0);

    Some(ReliableInputEvent::Key {
        scancode,
        hid_usage: Some(remapped_hid),
        state: if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        },
        modifiers: remapped_mods,
    })
}

/// 将字符串形式的 OS 标识（如 `"windows"` / `"macos"` / `"linux"`）解析为领域 `DeviceOs`。
pub fn parse_device_os(raw: &str) -> DeviceOs {
    match raw.trim().to_ascii_lowercase().as_str() {
        "windows" | "win" => DeviceOs::Windows,
        "macos" | "mac" | "darwin" => DeviceOs::MacOs,
        "linux" => DeviceOs::Linux,
        _ => DeviceOs::Unknown,
    }
}
