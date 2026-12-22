//! 移动端 USB HID Usage 0x07 规范键名查表、可打印 ASCII 字符转 HID 组合键与可靠按键事件序列展开纯函数。
//!
//! @author kongweiguang

use nndesk_protocol::{
    KeyState, ModifierFlags, ReliableInputEvent,
    hid::{HID_KEY_TABLE, usage},
};

use crate::types::MobileAsciiHidCombo;

/// 按标准规范键名（如 `"escape"`, `"tab"`, `"f1"`, `"control_left"`, `"arrow_up"`）查询 USB HID Usage ID。
#[uniffi::export]
pub fn lookup_hid_usage_by_name(key_name: String) -> Option<i32> {
    let normalized = key_name.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "esc" | "escape" => return Some(i32::from(usage::ESCAPE)),
        "tab" => return Some(i32::from(usage::TAB)),
        "enter" | "return" => return Some(i32::from(usage::ENTER)),
        "backspace" => return Some(i32::from(usage::BACKSPACE)),
        "space" => return Some(i32::from(usage::SPACE)),
        "ctrl" | "control" | "ctrl_left" => return Some(i32::from(usage::CONTROL_LEFT)),
        "alt" | "alt_left" => return Some(i32::from(usage::ALT_LEFT)),
        "shift" | "shift_left" => return Some(i32::from(usage::SHIFT_LEFT)),
        "win" | "meta" | "super" | "cmd" => return Some(i32::from(usage::META_LEFT)),
        "up" | "arrow_up" => return Some(i32::from(usage::ARROW_UP)),
        "down" | "arrow_down" => return Some(i32::from(usage::ARROW_DOWN)),
        "left" | "arrow_left" => return Some(i32::from(usage::ARROW_LEFT)),
        "right" | "arrow_right" => return Some(i32::from(usage::ARROW_RIGHT)),
        "del" | "delete" => return Some(i32::from(usage::DELETE)),
        "ins" | "insert" => return Some(i32::from(usage::INSERT)),
        "home" => return Some(i32::from(usage::HOME)),
        "end" => return Some(i32::from(usage::END)),
        "pgup" | "page_up" => return Some(i32::from(usage::PAGE_UP)),
        "pgdn" | "page_down" => return Some(i32::from(usage::PAGE_DOWN)),
        _ => {}
    }
    HID_KEY_TABLE
        .iter()
        .find(|entry| entry.canonical_name.eq_ignore_ascii_case(&normalized))
        .map(|entry| i32::from(entry.hid))
}

/// 将单个可打印 ASCII 字符映射为标准美式键盘的 `(hid_usage, with_shift)`，供移动端软键盘与符号条直发 HID 事件。
#[uniffi::export]
pub fn ascii_char_to_hid_combo(ch: String) -> Option<MobileAsciiHidCombo> {
    let mut chars = ch.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let (hid, shift) = match c {
        'a'..='z' => (usage::A + (c as u16 - b'a' as u16), false),
        'A'..='Z' => (usage::A + (c as u16 - b'A' as u16), true),
        '1'..='9' => (usage::DIGIT_1 + (c as u16 - b'1' as u16), false),
        '0' => (usage::DIGIT_0, false),
        '!' => (0x1E, true),
        '@' => (0x1F, true),
        '#' => (0x20, true),
        '$' => (0x21, true),
        '%' => (0x22, true),
        '^' => (0x23, true),
        '&' => (0x24, true),
        '*' => (0x25, true),
        '(' => (0x26, true),
        ')' => (0x27, true),
        '\n' | '\r' => (usage::ENTER, false),
        '\t' => (usage::TAB, false),
        ' ' => (usage::SPACE, false),
        '-' => (0x2D, false),
        '_' => (0x2D, true),
        '=' => (0x2E, false),
        '+' => (0x2E, true),
        '[' => (0x2F, false),
        '{' => (0x2F, true),
        ']' => (0x30, false),
        '}' => (0x30, true),
        '\\' => (0x31, false),
        '|' => (0x31, true),
        ';' => (0x33, false),
        ':' => (0x33, true),
        '\'' => (0x34, false),
        '"' => (0x34, true),
        '`' => (usage::GRAVE, false),
        '~' => (usage::GRAVE, true),
        ',' => (0x36, false),
        '<' => (0x36, true),
        '.' => (0x37, false),
        '>' => (0x37, true),
        '/' => (0x38, false),
        '?' => (0x38, true),
        _ => return None,
    };
    Some(MobileAsciiHidCombo {
        hid_usage: i32::from(hid),
        with_shift: shift,
    })
}

/// 根据 USB HID Usage Page 0x07 键码构造携带精确 Windows PS/2 Set-1 扫描码的 `ReliableInputEvent::Key`。
pub fn build_hid_key_event(
    hid_usage: u16,
    pressed: bool,
    modifiers_mask: u8,
) -> ReliableInputEvent {
    let scancode = HID_KEY_TABLE
        .iter()
        .find(|entry| entry.hid == hid_usage)
        .and_then(|entry| entry.win)
        .map(|win| win.to_wire_scancode())
        .unwrap_or(0);
    ReliableInputEvent::Key {
        scancode,
        hid_usage: Some(hid_usage),
        state: if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        },
        modifiers: ModifierFlags(modifiers_mask & 0x0F),
    }
}

/// 将一组组合键（如 `[CONTROL_LEFT, C]` 或 `[ALT_LEFT, TAB]`）展开为严格的先顺序按下、后逆序抬起可靠事件序列。
pub fn expand_key_combo_events(hid_usages: &[i32]) -> Vec<ReliableInputEvent> {
    let valid: Vec<u16> = hid_usages
        .iter()
        .copied()
        .filter(|&u| (1..=0xFF).contains(&u))
        .map(|u| u as u16)
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }
    let mut events = Vec::with_capacity(valid.len() * 2);
    let mut active_mods = 0u8;
    for &hid in &valid {
        active_mods |= hid_modifier_bit(hid);
        events.push(build_hid_key_event(hid, true, active_mods));
    }
    for &hid in valid.iter().rev() {
        active_mods &= !hid_modifier_bit(hid);
        events.push(build_hid_key_event(hid, false, active_mods));
    }
    events
}

fn hid_modifier_bit(hid: u16) -> u8 {
    match hid {
        usage::SHIFT_LEFT | usage::SHIFT_RIGHT => ModifierFlags::SHIFT,
        usage::CONTROL_LEFT | usage::CONTROL_RIGHT => ModifierFlags::CTRL,
        usage::ALT_LEFT | usage::ALT_RIGHT => ModifierFlags::ALT,
        usage::META_LEFT | usage::META_RIGHT => ModifierFlags::META,
        _ => 0,
    }
}
