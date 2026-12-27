use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateMutexW, GetCurrentProcessId, GetCurrentThreadId,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey, VkKeyScanW, INPUT, INPUT_0,
    INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VK_RETURN,
    VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, IsIconic,
    IsWindow, PostThreadMessageW, RegisterWindowMessageW, SendMessageTimeoutW, SetForegroundWindow,
    ShowWindow, TranslateMessage, EVENT_SYSTEM_FOREGROUND, HWND_BROADCAST, MB_OK, MSG,
    SMTO_ABORTIFHUNG, SW_RESTORE, SW_SHOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_HOTKEY, WM_QUIT, WM_USER,
};

use crate::hotkey::{HotkeyAction, HotkeySpec};
use crate::models::MOD_NOREPEAT;

const HOTKEY_ID_PASTE: i32 = 9001;
const HOTKEY_ID_SIMULATE: i32 = 9002;
const HOTKEY_ID_STOP: i32 = 9003;

const WM_APP_REGISTER: u32 = WM_USER + 10;
const WM_APP_UNREGISTER: u32 = WM_USER + 11;

static LAST_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);
static SELF_PID: AtomicU32 = AtomicU32::new(0);

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[allow(dead_code)]
pub fn check_accessibility_permission() -> bool {
    true
}

pub fn play_notification_sound() {
    unsafe {
        MessageBeep(MB_OK);
    }
}

/// 模拟回车键
pub fn send_newline() {
    unsafe {
        let scan = MapVirtualKeyW(VK_RETURN as u32, MAPVK_VK_TO_VSC) as u16;
        send_vk_with_scan(VK_RETURN, scan, false);
        send_vk_with_scan(VK_RETURN, scan, true);
    }
}

/// 模拟 Tab 键
pub fn send_tab() {
    unsafe {
        let scan = MapVirtualKeyW(VK_TAB as u32, MAPVK_VK_TO_VSC) as u16;
        send_vk_with_scan(VK_TAB, scan, false);
        send_vk_with_scan(VK_TAB, scan, true);
    }
}

/// 模拟单个 Unicode 字符：优先走物理键位扫描码（兼容远程桌面/终端/游戏），失败则回退到 KEYEVENTF_UNICODE
pub fn send_char(ch: char) {
    let mut utf16_buf = [0u16; 2];
    let encoded = ch.encode_utf16(&mut utf16_buf);

    if encoded.len() == 1 && try_send_physical_char(encoded[0]) {
        return;
    }

    for &code_unit in encoded.iter() {
        send_unicode_unit(code_unit);
    }
}

fn try_send_physical_char(utf16: u16) -> bool {
    unsafe {
        let vk_scan = VkKeyScanW(utf16);
        if vk_scan == -1 {
            return false;
        }
        let vk = (vk_scan & 0xFF) as u16;
        let shift_state = (vk_scan >> 8) & 0xFF;
        // 若包含 Ctrl/Alt 等复杂组合状态，交给 Unicode 回退更安全
        if (shift_state & !1) != 0 {
            return false;
        }
        let needs_shift = (shift_state & 1) != 0;
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;

        if needs_shift {
            let shift_scan = MapVirtualKeyW(VK_SHIFT as u32, MAPVK_VK_TO_VSC) as u16;
            send_vk_with_scan(VK_SHIFT, shift_scan, false);
            thread::sleep(Duration::from_millis(2));
        }

        send_vk_with_scan(vk, scan, false);
        thread::sleep(Duration::from_millis(2));
        send_vk_with_scan(vk, scan, true);

        if needs_shift {
            thread::sleep(Duration::from_millis(2));
            let shift_scan = MapVirtualKeyW(VK_SHIFT as u32, MAPVK_VK_TO_VSC) as u16;
            send_vk_with_scan(VK_SHIFT, shift_scan, true);
        }
        true
    }
}

fn send_vk_with_scan(vk: u16, scan: u16, is_key_up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if is_key_up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_unicode_unit(unit: u16) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

/// 唤醒并还原目标窗口（使用 AttachThreadInput 绕过前台锁定限制）
pub fn activate_window(hwnd_val: isize) {
    if hwnd_val == 0 {
        return;
    }
    let hwnd = hwnd_val as HWND;
    unsafe {
        if IsWindow(hwnd) == 0 {
            return;
        }
        ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });

        let current_fg = GetForegroundWindow();
        if current_fg == hwnd {
            return;
        }

        let app_thread = GetCurrentThreadId();
        let fg_thread = GetWindowThreadProcessId(current_fg, ptr::null_mut());

        let attached = fg_thread != 0 && fg_thread != app_thread
            && AttachThreadInput(fg_thread, app_thread, 1) != 0;

        SetForegroundWindow(hwnd);

        if attached {
            AttachThreadInput(fg_thread, app_thread, 0);
        }
    }
}

/// 追踪最近一个非本进程的前台窗口，以便在隐藏主窗口后把焦点归还给用户正在使用的目标窗口
pub struct ForegroundTracker {
    thread_id: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
}

impl ForegroundTracker {
    pub fn start() -> Self {
        let self_pid = unsafe { GetCurrentProcessId() };
        SELF_PID.store(self_pid, Ordering::SeqCst);

        // 记录启动时刻的前台窗口
        unsafe {
            remember_hwnd(GetForegroundWindow());
        }

        let thread_id = Arc::new(AtomicU32::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let tid_clone = thread_id.clone();

        thread::Builder::new()
            .name("p2t-fg-tracker".into())
            .spawn(move || unsafe {
                tid_clone.store(GetCurrentThreadId(), Ordering::SeqCst);

                let hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    ptr::null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if !hook.is_null() {
                    UnhookWinEvent(hook);
                }
            })
            .ok();

        Self { thread_id, running }
    }

    pub fn last_window(&self) -> isize {
        LAST_FOREGROUND_HWND.load(Ordering::SeqCst)
    }

    pub fn restore_last_window(&self) {
        let target = self.last_window();
        if target != 0 {
            activate_window(target);
        }
    }
}

impl Drop for ForegroundTracker {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != 0 {
        // OBJID_WINDOW == 0
        return;
    }
    remember_hwnd(hwnd);
}

unsafe fn remember_hwnd(hwnd: HWND) {
    if hwnd.is_null() || IsWindow(hwnd) == 0 {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    let self_pid = SELF_PID.load(Ordering::SeqCst);
    if pid == 0 || pid == self_pid {
        return;
    }
    LAST_FOREGROUND_HWND.store(hwnd as isize, Ordering::SeqCst);
}

/// 全局快捷键消息线程，支持运行时动态重绑与录制时临时注销
pub struct HotkeyService {
    pub events_rx: Receiver<HotkeyAction>,
    pub warning_rx: Receiver<Option<String>>,
    thread_id: Arc<AtomicU32>,
    pending_specs: Arc<std::sync::Mutex<(HotkeySpec, HotkeySpec, HotkeySpec)>>,
}

impl HotkeyService {
    pub fn start(
        paste: HotkeySpec,
        simulate: HotkeySpec,
        stop: HotkeySpec,
    ) -> Self {
        let (ev_tx, ev_rx): (Sender<HotkeyAction>, Receiver<HotkeyAction>) = mpsc::channel();
        let (warn_tx, warn_rx): (Sender<Option<String>>, Receiver<Option<String>>) = mpsc::channel();

        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_clone = thread_id.clone();

        let pending_specs = Arc::new(std::sync::Mutex::new((paste, simulate, stop)));
        let specs_clone = pending_specs.clone();

        thread::Builder::new()
            .name("p2t-hotkeys".into())
            .spawn(move || unsafe {
                tid_clone.store(GetCurrentThreadId(), Ordering::SeqCst);

                let register_now = || {
                    unregister_all();
                    let (p, s, st) = *specs_clone.lock().unwrap();
                    let mut failed = Vec::new();

                    if p.vk != 0
                        && RegisterHotKey(
                            ptr::null_mut(),
                            HOTKEY_ID_PASTE,
                            p.modifiers | MOD_NOREPEAT,
                            p.vk as u32,
                        ) == 0
                    {
                        failed.push("剪贴板模拟输入");
                    }
                    if s.vk != 0
                        && RegisterHotKey(
                            ptr::null_mut(),
                            HOTKEY_ID_SIMULATE,
                            s.modifiers | MOD_NOREPEAT,
                            s.vk as u32,
                        ) == 0
                    {
                        failed.push("模拟输入选中项");
                    }
                    if st.vk != 0
                        && RegisterHotKey(
                            ptr::null_mut(),
                            HOTKEY_ID_STOP,
                            st.modifiers | MOD_NOREPEAT,
                            st.vk as u32,
                        ) == 0
                    {
                        failed.push("紧急停止");
                    }

                    if failed.is_empty() {
                        let _ = warn_tx.send(None);
                    } else {
                        let _ = warn_tx.send(Some(format!(
                            "以下快捷键绑定失败（可能与其他软件冲突）：{}",
                            failed.join("、")
                        )));
                    }
                };

                register_now();

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    match msg.message {
                        WM_HOTKEY => match msg.wParam as i32 {
                            HOTKEY_ID_PASTE => {
                                let _ = ev_tx.send(HotkeyAction::PasteAndType);
                            }
                            HOTKEY_ID_SIMULATE => {
                                let _ = ev_tx.send(HotkeyAction::SimulateSelected);
                            }
                            HOTKEY_ID_STOP => {
                                let _ = ev_tx.send(HotkeyAction::Stop);
                            }
                            _ => {}
                        },
                        WM_APP_REGISTER => {
                            register_now();
                        }
                        WM_APP_UNREGISTER => {
                            unregister_all();
                        }
                        _ => {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }

                unregister_all();
            })
            .ok();

        Self {
            events_rx: ev_rx,
            warning_rx: warn_rx,
            thread_id,
            pending_specs,
        }
    }

    pub fn update_hotkeys(&self, paste: HotkeySpec, simulate: HotkeySpec, stop: HotkeySpec) {
        if let Ok(mut guard) = self.pending_specs.lock() {
            *guard = (paste, simulate, stop);
        }
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_APP_REGISTER, 0, 0);
            }
        }
    }

    pub fn unregister_all(&self) {
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_APP_UNREGISTER, 0, 0);
            }
        }
    }
}

unsafe fn unregister_all() {
    UnregisterHotKey(ptr::null_mut(), HOTKEY_ID_PASTE);
    UnregisterHotKey(ptr::null_mut(), HOTKEY_ID_SIMULATE);
    UnregisterHotKey(ptr::null_mut(), HOTKEY_ID_STOP);
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
    }
}

/// 单实例互斥锁守卫
pub struct SingleInstanceGuard {
    handle: *mut core::ffi::c_void,
    pub is_primary: bool,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Self {
        let mutex_name = to_wide_null("Global\\Paste2Typing_Rust_SingleInstance_Mutex");
        let msg_name = to_wide_null("Paste2Typing_Rust_ActivateExisting");
        unsafe {
            let handle = CreateMutexW(ptr::null(), 1, mutex_name.as_ptr());
            let is_primary = GetLastError() != ERROR_ALREADY_EXISTS;
            if !is_primary {
                let msg_id = RegisterWindowMessageW(msg_name.as_ptr());
                if msg_id != 0 {
                    let mut result: usize = 0;
                    SendMessageTimeoutW(
                        HWND_BROADCAST,
                        msg_id,
                        0 as WPARAM,
                        0 as LPARAM,
                        SMTO_ABORTIFHUNG,
                        1500,
                        &mut result,
                    );
                }
            }
            Self { handle, is_primary }
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}
