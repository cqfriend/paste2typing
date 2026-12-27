use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 软件显示名称
pub const APP_NAME: &str = "模拟输入助手";

/// Win32-compatible modifier bit flags (shared with C# settings.json).
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;
/// Win32 RegisterHotKey 专用标志，非 Windows 目标不使用
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub const MOD_NOREPEAT: u32 = 0x4000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppSettings {
    pub paste_hotkey_vk: i32,
    pub paste_hotkey_modifiers: u32,
    pub simulate_hotkey_vk: i32,
    pub simulate_hotkey_modifiers: u32,
    pub stop_hotkey_vk: i32,
    pub stop_hotkey_modifiers: u32,
    pub key_interval_ms: u32,
    pub global_delay_sec: f64,
    pub max_history_count: usize,
    pub is_dark_mode: bool,
    pub auto_start_with_windows: bool,
    pub play_notification_sound: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            paste_hotkey_vk: 0x79, // F10
            paste_hotkey_modifiers: 0,
            simulate_hotkey_vk: 0x7A, // F11
            simulate_hotkey_modifiers: 0,
            stop_hotkey_vk: 0x7B, // F12
            stop_hotkey_modifiers: 0,
            key_interval_ms: 50,
            global_delay_sec: 1.0,
            max_history_count: 100,
            is_dark_mode: true,
            auto_start_with_windows: false,
            play_notification_sound: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HistoryItem {
    pub id: String,
    pub index: usize,
    pub content: String,
    pub timestamp: DateTime<Local>,
    pub is_favorite: bool,
}

impl Default for HistoryItem {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            index: 1,
            content: String::new(),
            timestamp: Local::now(),
            is_favorite: false,
        }
    }
}

impl HistoryItem {
    pub fn new(content: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            index: 1,
            content,
            timestamp: Local::now(),
            is_favorite: false,
        }
    }

    pub fn formatted_time(&self) -> String {
        self.timestamp.format("%H:%M:%S").to_string()
    }

    pub fn preview_text(&self, max_chars: usize) -> String {
        let flat = self.content.replace('\r', " ").replace('\n', " ");
        truncate_chars(&flat, max_chars)
    }

    pub fn char_count(&self) -> usize {
        self.content.chars().count()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CommonTextItem {
    pub id: String,
    pub index: usize,
    pub content: String,
    pub category: String,
    pub created_at: DateTime<Local>,
}

impl Default for CommonTextItem {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            index: 1,
            content: String::new(),
            category: "常用".to_string(),
            created_at: Local::now(),
        }
    }
}

impl CommonTextItem {
    pub fn new(category: String, content: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            index: 1,
            content,
            category,
            created_at: Local::now(),
        }
    }

    pub fn preview_text(&self, max_chars: usize) -> String {
        let flat = self.content.replace('\r', " ").replace('\n', " ");
        truncate_chars(&flat, max_chars)
    }

    pub fn char_count(&self) -> usize {
        self.content.chars().count()
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}
