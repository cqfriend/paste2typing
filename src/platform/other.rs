use std::sync::mpsc::{self, Receiver};

use crate::hotkey::{HotkeyAction, HotkeySpec};

pub fn check_accessibility_permission() -> bool {
    false
}
pub fn play_notification_sound() {}
pub fn send_newline() {}
pub fn send_tab() {}
pub fn send_char(_ch: char) {}
pub fn activate_window(_hwnd_val: isize) {}

pub struct ForegroundTracker;
impl ForegroundTracker {
    pub fn start() -> Self {
        Self
    }
    pub fn last_window(&self) -> isize {
        0
    }
    pub fn restore_last_window(&self) {}
}

pub struct HotkeyService {
    pub events_rx: Receiver<HotkeyAction>,
    pub warning_rx: Receiver<Option<String>>,
}
impl HotkeyService {
    pub fn start(_paste: HotkeySpec, _simulate: HotkeySpec, _stop: HotkeySpec) -> Self {
        let (_ev_tx, events_rx) = mpsc::channel();
        let (_warn_tx, warning_rx) = mpsc::channel();
        Self {
            events_rx,
            warning_rx,
        }
    }
    pub fn update_hotkeys(&self, _paste: HotkeySpec, _simulate: HotkeySpec, _stop: HotkeySpec) {}
    pub fn unregister_all(&self) {}
}

pub struct SingleInstanceGuard {
    pub is_primary: bool,
}
impl SingleInstanceGuard {
    pub fn acquire() -> Self {
        Self { is_primary: true }
    }
}
