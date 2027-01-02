//! macOS 平台适配层，功能与 Windows 实现对齐。
//!
//! - 键盘输入对可打印 ASCII 字符优先使用真实物理虚拟键码（含 Shift 的 `kCGEventFlagsChanged` 事件），
//!   兼容 ESXi / VMRC / VNC 等远程控制台，非 ASCII 字符回退到 `CGEventKeyboardSetUnicodeString`；
//! - 全局热键通过 HID 级 `CGEventTap` 监听，支持运行时动态重绑与录制时临时注销；
//! - 前台窗口追踪通过轮询 `NSWorkspace.frontmostApplication` 记录最近一个非本进程应用，
//!   并通过 `NSRunningApplication.activateWithOptions:` 归还焦点；
//! - 单实例通过 `flock` 文件锁保证，重复启动时唤醒已运行的实例；
//! - 在 macOS 上运行前，用户需要在「系统设置 → 隐私与安全性 → 辅助功能 / 输入监控」中授权本应用。

use std::ffi::{c_char, c_void, CStr, CString};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::hotkey::{HotkeyAction, HotkeySpec};
use crate::models::{APP_NAME, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};

type CGEventRef = *mut c_void;
type CGEventSourceRef = *mut c_void;
type CGKeyCode = u16;
type UniChar = u16;
type CGEventFlags = u64;
type CGEventMask = u64;
type CGEventType = u32;
type CGEventTapProxy = u32;
type CGEventField = u32;
type CFAllocatorRef = *mut c_void;
type CFMachPortRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFRunLoopTimerRef = *mut c_void;

#[repr(C)]
struct CFRunLoopTimerContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}
type CFStringRef = *const c_void;
type CFDictionaryRef = *const c_void;

type CGEventTapCallBack =
    unsafe extern "C" fn(CGEventTapProxy, CGEventType, CGEventRef, *mut c_void) -> CGEventRef;
type CFRunLoopTimerCallBack = unsafe extern "C" fn(CFRunLoopTimerRef, *mut c_void);

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
const K_CG_EVENT_KEY_DOWN: CGEventType = 10;
const K_CG_EVENT_FLAGS_CHANGED: CGEventType = 12;
const K_CG_EVENT_SOURCE_STATE_PRIVATE: i32 = -1;
const K_CG_EVENT_MASK_KEY_DOWN: CGEventMask = 1 << K_CG_EVENT_KEY_DOWN;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;
const K_CG_KEYBOARD_EVENT_KEYCODE: CGEventField = 9;

// CGEventTypes.h / IOLLEvent.h 中的修饰键掩码
const K_NX_DEVICE_LSHIFT_KEY_MASK: CGEventFlags = 0x0000_0002;
const K_CG_EVENT_FLAG_MASK_SHIFT: CGEventFlags = 0x0002_0000;
const K_CG_EVENT_FLAG_MASK_CONTROL: CGEventFlags = 0x0004_0000;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: CGEventFlags = 0x0008_0000;
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x0010_0000;

const KEY_RETURN: CGKeyCode = 0x24;
const KEY_TAB: CGKeyCode = 0x30;
const KEY_SHIFT: CGKeyCode = 0x38;

const NS_APPLICATION_ACTIVATE_ALL_WINDOWS: u64 = 1 << 0;
const NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS: u64 = 1 << 1;

const FLOCK_EX: i32 = 0x02;
const FLOCK_NB: i32 = 0x04;
const FLOCK_UN: i32 = 0x08;

static LAST_FOREGROUND_PID: AtomicIsize = AtomicIsize::new(0);
static SELF_PID: AtomicIsize = AtomicIsize::new(0);
static FG_TRACKER_STOP: AtomicBool = AtomicBool::new(false);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventSetType(event: CGEventRef, event_type: CGEventType);
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const UniChar,
    );
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: CGEventMask,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetFlags(event: CGEventRef) -> CGEventFlags;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFMachPortCreateRunLoopSource(
        allocator: CFAllocatorRef,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    static kCFBooleanTrue: CFDictionaryRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopTimerCreate(
        allocator: CFAllocatorRef,
        fire_date: f64,
        interval: f64,
        flags: u32,
        order: isize,
        callout: CFRunLoopTimerCallBack,
        context: *const CFRunLoopTimerContext,
    ) -> CFRunLoopTimerRef;
    fn CFRunLoopAddTimer(rl: CFRunLoopRef, timer: CFRunLoopTimerRef, mode: CFStringRef);
    fn CFRunLoopRemoveTimer(rl: CFRunLoopRef, timer: CFRunLoopTimerRef, mode: CFStringRef);
    fn CFRunLoopTimerInvalidate(timer: CFRunLoopTimerRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    static kCFRunLoopCommonModes: CFStringRef;
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    fn NSBeep();
}

#[allow(clashing_extern_declarations)]
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    #[link_name = "objc_msgSend"]
    fn msg_send_ptr(obj: *mut c_void, sel: *mut c_void) -> *mut c_void;
    #[link_name = "objc_msgSend"]
    fn msg_send_isize(obj: *mut c_void, sel: *mut c_void) -> isize;
    #[link_name = "objc_msgSend"]
    fn msg_send_isize_ret_ptr(obj: *mut c_void, sel: *mut c_void, arg: isize) -> *mut c_void;
    #[link_name = "objc_msgSend"]
    fn msg_send_ptr_ret_ptr(obj: *mut c_void, sel: *mut c_void, arg: *mut c_void) -> *mut c_void;
    #[link_name = "objc_msgSend"]
    fn msg_send_u64_void(obj: *mut c_void, sel: *mut c_void, arg: u64);
}

#[link(name = "System")]
extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

fn sel(name: &'static [u8]) -> *mut c_void {
    unsafe { sel_registerName(name.as_ptr() as *const c_char) }
}

fn cls(name: &'static [u8]) -> *mut c_void {
    unsafe { objc_getClass(name.as_ptr() as *const c_char) }
}

unsafe fn nsstring_to_string(ns_string: *mut c_void) -> Option<String> {
    if ns_string.is_null() {
        return None;
    }
    let ptr = msg_send_ptr(ns_string, sel(b"UTF8String\0")) as *const c_char;
    if ptr.is_null() {
        None
    } else {
        Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
    }
}

unsafe fn frontmost_app() -> Option<*mut c_void> {
    let workspace = msg_send_ptr(cls(b"NSWorkspace\0"), sel(b"sharedWorkspace\0"));
    if workspace.is_null() {
        return None;
    }
    let app = msg_send_ptr(workspace, sel(b"frontmostApplication\0"));
    if app.is_null() {
        None
    } else {
        Some(app)
    }
}

unsafe fn process_id(app: *mut c_void) -> i32 {
    msg_send_isize(app, sel(b"processIdentifier\0")) as i32
}

struct ReadySignal {
    done: Mutex<bool>,
    cv: Condvar,
}

impl ReadySignal {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn notify(&self) {
        *self.done.lock().unwrap() = true;
        self.cv.notify_all();
    }

    fn wait(&self) {
        let done = self.done.lock().unwrap();
        if !*done {
            let _unused = self
                .cv
                .wait_timeout(done, Duration::from_millis(2000))
                .map(|(guard, _)| guard);
        }
    }
}

pub fn check_accessibility_permission() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// 是否具备合成按键 / 消耗型事件监听权限（macOS 27「设备控制和数据访问」）
pub fn check_post_event_permission() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

/// 是否具备输入监控权限
pub fn check_listen_event_permission() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

unsafe fn accessibility_prompt_options() -> CFDictionaryRef {
    let keys: [*const c_void; 1] = [kAXTrustedCheckOptionPrompt];
    let values: [*const c_void; 1] = [kCFBooleanTrue];
    CFDictionaryCreate(
        std::ptr::null_mut(),
        keys.as_ptr(),
        values.as_ptr(),
        1,
        &raw const kCFTypeDictionaryKeyCallBacks,
        &raw const kCFTypeDictionaryValueCallBacks,
    )
}

/// 触发系统授权弹窗，把应用登记到「设备控制和数据访问 / 辅助功能」与「输入监控」列表。
/// macOS 27 起 PostEvent / 消耗型事件监听由 CGRequestPostEventAccess 触发登记，
/// 仅调用 AXIsProcessTrustedWithOptions 可能不会把应用加入列表。
pub fn request_accessibility_permission() -> bool {
    unsafe {
        if AXIsProcessTrusted() && CGPreflightPostEventAccess() {
            return true;
        }
        let options = accessibility_prompt_options();
        let _ = AXIsProcessTrustedWithOptions(options);
        if !options.is_null() {
            CFRelease(options);
        }
        let _ = CGRequestPostEventAccess();
        let _ = CGRequestListenEventAccess();
        AXIsProcessTrusted() || CGPreflightPostEventAccess()
    }
}

/// 打开「系统设置 → 隐私与安全性 → 设备控制和数据访问 / 辅助功能」
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility")
        .status();
}

/// 打开「系统设置 → 隐私与安全性 → 输入监控」
pub fn open_input_monitoring_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ListenEvent")
        .status();
}

pub fn play_notification_sound() {
    unsafe {
        NSBeep();
    }
}

/// 模拟回车键
pub fn send_newline() {
    send_cg_key(KEY_RETURN);
}

/// 模拟 Tab 键
pub fn send_tab() {
    send_cg_key(KEY_TAB);
}

/// 将标准 US ANSI 可打印 ASCII 字符映射为 (CGKeyCode, 是否需要 Shift)
fn ascii_to_cg_keycode(ch: char) -> Option<(CGKeyCode, bool)> {
    let pair = match ch {
        ' ' => (0x31, false),
        'a' => (0x00, false),
        'A' => (0x00, true),
        'b' => (0x0B, false),
        'B' => (0x0B, true),
        'c' => (0x08, false),
        'C' => (0x08, true),
        'd' => (0x02, false),
        'D' => (0x02, true),
        'e' => (0x0E, false),
        'E' => (0x0E, true),
        'f' => (0x03, false),
        'F' => (0x03, true),
        'g' => (0x05, false),
        'G' => (0x05, true),
        'h' => (0x04, false),
        'H' => (0x04, true),
        'i' => (0x22, false),
        'I' => (0x22, true),
        'j' => (0x26, false),
        'J' => (0x26, true),
        'k' => (0x28, false),
        'K' => (0x28, true),
        'l' => (0x25, false),
        'L' => (0x25, true),
        'm' => (0x2E, false),
        'M' => (0x2E, true),
        'n' => (0x2D, false),
        'N' => (0x2D, true),
        'o' => (0x1F, false),
        'O' => (0x1F, true),
        'p' => (0x23, false),
        'P' => (0x23, true),
        'q' => (0x0C, false),
        'Q' => (0x0C, true),
        'r' => (0x0F, false),
        'R' => (0x0F, true),
        's' => (0x01, false),
        'S' => (0x01, true),
        't' => (0x11, false),
        'T' => (0x11, true),
        'u' => (0x20, false),
        'U' => (0x20, true),
        'v' => (0x09, false),
        'V' => (0x09, true),
        'w' => (0x0D, false),
        'W' => (0x0D, true),
        'x' => (0x07, false),
        'X' => (0x07, true),
        'y' => (0x10, false),
        'Y' => (0x10, true),
        'z' => (0x06, false),
        'Z' => (0x06, true),
        '0' => (0x1D, false),
        ')' => (0x1D, true),
        '1' => (0x12, false),
        '!' => (0x12, true),
        '2' => (0x13, false),
        '@' => (0x13, true),
        '3' => (0x14, false),
        '#' => (0x14, true),
        '4' => (0x15, false),
        '$' => (0x15, true),
        '5' => (0x17, false),
        '%' => (0x17, true),
        '6' => (0x16, false),
        '^' => (0x16, true),
        '7' => (0x1A, false),
        '&' => (0x1A, true),
        '8' => (0x1C, false),
        '*' => (0x1C, true),
        '9' => (0x19, false),
        '(' => (0x19, true),
        '-' => (0x1B, false),
        '_' => (0x1B, true),
        '=' => (0x18, false),
        '+' => (0x18, true),
        '[' => (0x21, false),
        '{' => (0x21, true),
        ']' => (0x1E, false),
        '}' => (0x1E, true),
        '\\' => (0x2A, false),
        '|' => (0x2A, true),
        ';' => (0x29, false),
        ':' => (0x29, true),
        '\'' => (0x27, false),
        '"' => (0x27, true),
        ',' => (0x2B, false),
        '<' => (0x2B, true),
        '.' => (0x2F, false),
        '>' => (0x2F, true),
        '/' => (0x2C, false),
        '?' => (0x2C, true),
        '`' => (0x32, false),
        '~' => (0x32, true),
        _ => return None,
    };
    Some(pair)
}

/// 模拟单个字符：可打印 ASCII 走真实物理键位（兼容 ESXi / VNC / 虚拟机控制台），其余字符回退到 Unicode 注入
pub fn send_char(ch: char) {
    if let Some((key_code, needs_shift)) = ascii_to_cg_keycode(ch) {
        send_cg_key_with_shift(key_code, needs_shift);
        return;
    }
    send_unicode_char(ch);
}

fn send_unicode_char(ch: char) {
    let mut buf = [0u16; 2];
    let encoded = ch.encode_utf16(&mut buf);
    unsafe {
        let source = CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_PRIVATE);
        let down = CGEventCreateKeyboardEvent(source, 0, true);
        if !down.is_null() {
            CGEventSetFlags(down, 0);
            CGEventKeyboardSetUnicodeString(down, encoded.len(), encoded.as_ptr());
            CGEventPost(K_CG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        thread::sleep(Duration::from_millis(2));
        let up = CGEventCreateKeyboardEvent(source, 0, false);
        if !up.is_null() {
            CGEventSetFlags(up, 0);
            CGEventKeyboardSetUnicodeString(up, encoded.len(), encoded.as_ptr());
            CGEventPost(K_CG_HID_EVENT_TAP, up);
            CFRelease(up);
        }
        if !source.is_null() {
            CFRelease(source as *const c_void);
        }
    }
}

unsafe fn send_modifier_flags_changed(
    source: CGEventSourceRef,
    key_code: CGKeyCode,
    key_down: bool,
    flags: CGEventFlags,
) {
    let ev = CGEventCreateKeyboardEvent(source, key_code, key_down);
    if !ev.is_null() {
        CGEventSetType(ev, K_CG_EVENT_FLAGS_CHANGED);
        CGEventSetFlags(ev, flags);
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
        CFRelease(ev);
    }
}

fn send_cg_key_with_shift(key_code: CGKeyCode, needs_shift: bool) {
    unsafe {
        let source = CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_PRIVATE);
        let shift_flags = K_CG_EVENT_FLAG_MASK_SHIFT | K_NX_DEVICE_LSHIFT_KEY_MASK;
        let key_flags = if needs_shift { shift_flags } else { 0 };

        if needs_shift {
            send_modifier_flags_changed(source, KEY_SHIFT, true, shift_flags);
            thread::sleep(Duration::from_millis(2));
        }

        let down = CGEventCreateKeyboardEvent(source, key_code, true);
        if !down.is_null() {
            CGEventSetFlags(down, key_flags);
            CGEventPost(K_CG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        thread::sleep(Duration::from_millis(2));
        let up = CGEventCreateKeyboardEvent(source, key_code, false);
        if !up.is_null() {
            CGEventSetFlags(up, key_flags);
            CGEventPost(K_CG_HID_EVENT_TAP, up);
            CFRelease(up);
        }

        if needs_shift {
            thread::sleep(Duration::from_millis(2));
            send_modifier_flags_changed(source, KEY_SHIFT, false, 0);
        }

        if !source.is_null() {
            CFRelease(source as *const c_void);
        }
    }
}

fn send_cg_key(key_code: CGKeyCode) {
    send_cg_key_with_shift(key_code, false);
}

/// 激活目标应用（Windows 侧参数为 HWND，macOS 侧为进程 PID）
pub fn activate_window(pid_val: isize) {
    if pid_val == 0 {
        return;
    }
    unsafe {
        let app = msg_send_isize_ret_ptr(
            cls(b"NSRunningApplication\0"),
            sel(b"runningApplicationWithProcessIdentifier:\0"),
            pid_val,
        );
        if app.is_null() {
            return;
        }
        msg_send_u64_void(
            app,
            sel(b"activateWithOptions:\0"),
            NS_APPLICATION_ACTIVATE_ALL_WINDOWS | NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS,
        );
    }
}

unsafe fn remember_frontmost() {
    let Some(app) = frontmost_app() else { return };
    let pid = process_id(app);
    if pid <= 0 || pid as isize == SELF_PID.load(Ordering::SeqCst) {
        return;
    }
    LAST_FOREGROUND_PID.store(pid as isize, Ordering::SeqCst);
}

/// 追踪最近一个非本进程的前台应用，以便在隐藏主窗口后把焦点归还给用户正在使用的目标窗口
pub struct ForegroundTracker {
    run_loop: Arc<Mutex<Option<usize>>>,
    ready: Arc<ReadySignal>,
    thread: Option<JoinHandle<()>>,
}

impl ForegroundTracker {
    pub fn start() -> Self {
        SELF_PID.store(std::process::id() as isize, Ordering::SeqCst);
        FG_TRACKER_STOP.store(false, Ordering::SeqCst);
        unsafe {
            remember_frontmost();
        }

        let run_loop = Arc::new(Mutex::new(None));
        let ready = Arc::new(ReadySignal::new());
        let rl_clone = run_loop.clone();
        let ready_clone = ready.clone();

        let thread = thread::Builder::new()
            .name("p2t-fg-tracker".into())
            .spawn(move || unsafe {
                let rl = CFRunLoopGetCurrent();
                *rl_clone.lock().unwrap() = Some(rl as usize);

                let timer = CFRunLoopTimerCreate(
                    std::ptr::null_mut(),
                    0.0,
                    0.25,
                    0,
                    0,
                    fg_timer_callback,
                    std::ptr::null_mut(),
                );
                if !timer.is_null() {
                    let mode = kCFRunLoopCommonModes;
                    CFRunLoopAddTimer(rl, timer, mode);
                    ready_clone.notify();
                    CFRunLoopRun();
                    CFRunLoopRemoveTimer(rl, timer, mode);
                    CFRunLoopTimerInvalidate(timer);
                    CFRelease(timer as *const c_void);
                } else {
                    ready_clone.notify();
                }
                *rl_clone.lock().unwrap() = None;
            })
            .ok();

        let tracker = Self {
            run_loop,
            ready,
            thread,
        };
        tracker.ready.wait();
        tracker
    }

    pub fn last_window(&self) -> isize {
        LAST_FOREGROUND_PID.load(Ordering::SeqCst)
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
        FG_TRACKER_STOP.store(true, Ordering::SeqCst);
        self.ready.wait();
        if let Some(rl) = *self.run_loop.lock().unwrap() {
            unsafe {
                CFRunLoopStop(rl as CFRunLoopRef);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "C" fn fg_timer_callback(_timer: CFRunLoopTimerRef, _info: *mut c_void) {
    if FG_TRACKER_STOP.load(Ordering::SeqCst) {
        return;
    }
    remember_frontmost();
}

fn cg_flags_to_mods(flags: CGEventFlags) -> u32 {
    let mut mods = 0u32;
    if flags & K_CG_EVENT_FLAG_MASK_SHIFT != 0 {
        mods |= MOD_SHIFT;
    }
    if flags & K_CG_EVENT_FLAG_MASK_CONTROL != 0 {
        mods |= MOD_CONTROL;
    }
    if flags & K_CG_EVENT_FLAG_MASK_ALTERNATE != 0 {
        mods |= MOD_ALT;
    }
    if flags & K_CG_EVENT_FLAG_MASK_COMMAND != 0 {
        mods |= MOD_WIN;
    }
    mods
}

/// 将 Win32 兼容 VK 码映射为 macOS 虚拟键码（与 settings.json / 录制逻辑保持一致）
fn vk_to_cg_keycode(vk: i32) -> Option<CGKeyCode> {
    let code = match vk {
        0x30 => 0x1D, // 0
        0x31 => 0x12, // 1
        0x32 => 0x13, // 2
        0x33 => 0x14, // 3
        0x34 => 0x15, // 4
        0x35 => 0x17, // 5
        0x36 => 0x16, // 6
        0x37 => 0x1A, // 7
        0x38 => 0x1C, // 8
        0x39 => 0x19, // 9
        0x41 => 0x00, // A
        0x42 => 0x0B, // B
        0x43 => 0x08, // C
        0x44 => 0x02, // D
        0x45 => 0x0E, // E
        0x46 => 0x03, // F
        0x47 => 0x05, // G
        0x48 => 0x04, // H
        0x49 => 0x22, // I
        0x4A => 0x26, // J
        0x4B => 0x28, // K
        0x4C => 0x25, // L
        0x4D => 0x2E, // M
        0x4E => 0x2D, // N
        0x4F => 0x1F, // O
        0x50 => 0x23, // P
        0x51 => 0x0C, // Q
        0x52 => 0x0F, // R
        0x53 => 0x01, // S
        0x54 => 0x11, // T
        0x55 => 0x20, // U
        0x56 => 0x09, // V
        0x57 => 0x0D, // W
        0x58 => 0x07, // X
        0x59 => 0x10, // Y
        0x5A => 0x06, // Z
        0x60 => 0x52, // Num0
        0x61 => 0x53, // Num1
        0x62 => 0x54, // Num2
        0x63 => 0x55, // Num3
        0x64 => 0x56, // Num4
        0x65 => 0x57, // Num5
        0x66 => 0x58, // Num6
        0x67 => 0x59, // Num7
        0x68 => 0x5B, // Num8
        0x69 => 0x5C, // Num9
        0x70 => 0x7A, // F1
        0x71 => 0x78, // F2
        0x72 => 0x63, // F3
        0x73 => 0x76, // F4
        0x74 => 0x60, // F5
        0x75 => 0x61, // F6
        0x76 => 0x62, // F7
        0x77 => 0x64, // F8
        0x78 => 0x65, // F9
        0x79 => 0x6D, // F10
        0x7A => 0x67, // F11
        0x7B => 0x6F, // F12
        0x7C => 0x69, // F13
        0x7D => 0x6B, // F14
        0x7E => 0x71, // F15
        0x7F => 0x6A, // F16
        0x80 => 0x40, // F17
        0x81 => 0x4F, // F18
        0x82 => 0x50, // F19
        0x83 => 0x5A, // F20
        0x08 => 0x33, // Backspace
        0x09 => KEY_TAB,
        0x0D => KEY_RETURN,
        0x1B => 0x35, // Esc
        0x20 => 0x31, // Space
        0x21 => 0x74, // PageUp
        0x22 => 0x79, // PageDown
        0x23 => 0x77, // End
        0x24 => 0x73, // Home
        0x25 => 0x7B, // ←
        0x26 => 0x7E, // ↑
        0x27 => 0x7C, // →
        0x28 => 0x7D, // ↓
        0x2D => 0x72, // Insert (Fn+Help)
        0x2E => 0x75, // Delete (ForwardDelete)
        0x6A => 0x43, // Num*
        0x6B => 0x45, // Num+
        0x6C => 0x41, // Num,
        0x6D => 0x4E, // Num-
        0x6E => 0x41, // Num.
        0x6F => 0x4B, // Num/
        0x90 => 0x47, // NumLock (KeypadClear)
        0xBA => 0x29, // ;
        0xBB => 0x18, // =
        0xBC => 0x2B, // ,
        0xBD => 0x1B, // -
        0xBE => 0x2F, // .
        0xBF => 0x2C, // /
        0xC0 => 0x32, // `
        0xDB => 0x21, // [
        0xDC => 0x2A, // \
        0xDD => 0x1E, // ]
        0xDE => 0x27, // '
        _ => return None,
    };
    Some(code)
}

fn macos_permission_message() -> String {
    format!("尚未授予 macOS 设备控制和数据访问权限：请点击左侧「请求授权」或「打开设置」，在「隐私与安全性 → 设备控制和数据访问（辅助功能）」中允许 {APP_NAME}，并在「输入监控」中一并授权；授权后快捷键会自动生效，无需重启")
}

struct HotkeyState {
    specs: Mutex<(HotkeySpec, HotkeySpec, HotkeySpec)>,
    enabled: AtomicBool,
    tap_ready: AtomicBool,
    tap: AtomicUsize,
    source: AtomicUsize,
    ev_tx: Sender<HotkeyAction>,
    warn_tx: Sender<Option<String>>,
}

/// 安装 HID 事件监听。不预先用 AXIsProcessTrusted 拦截：
/// macOS 27 的「设备控制和数据访问」需要在实际请求 PostEvent / 创建消耗型事件监听时
/// 由系统弹出授权并把应用写入列表。
unsafe fn try_install_event_tap(rl: CFRunLoopRef, state: &HotkeyState) {
    if state.tap_ready.load(Ordering::SeqCst) {
        return;
    }
    let user_info = state as *const HotkeyState as *mut c_void;
    let tap = CGEventTapCreate(
        K_CG_HID_EVENT_TAP,
        K_CG_HEAD_INSERT_EVENT_TAP,
        K_CG_EVENT_TAP_OPTION_DEFAULT,
        K_CG_EVENT_MASK_KEY_DOWN,
        hotkey_tap_callback,
        user_info,
    );
    if tap.is_null() {
        return;
    }
    let source = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0);
    if source.is_null() {
        CFRelease(tap as *const c_void);
        return;
    }
    let mode = kCFRunLoopCommonModes;
    CFRunLoopAddSource(rl, source, mode);
    CGEventTapEnable(tap, true);
    state.tap.store(tap as usize, Ordering::SeqCst);
    state.source.store(source as usize, Ordering::SeqCst);
    state.tap_ready.store(true, Ordering::SeqCst);
    let _ = state.warn_tx.send(None);
}

unsafe extern "C" fn hotkey_retry_callback(_timer: CFRunLoopTimerRef, info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let state = &*(info as *const HotkeyState);
    if state.tap_ready.load(Ordering::SeqCst) {
        return;
    }
    // 授权弹窗显示期间避免反复尝试创建 tap，待 PostEvent / 辅助功能权限就绪后再安装
    if !check_post_event_permission() && !check_accessibility_permission() {
        return;
    }
    try_install_event_tap(CFRunLoopGetCurrent(), state);
}

/// 全局快捷键服务，支持运行时动态重绑与录制时临时注销
pub struct HotkeyService {
    pub events_rx: Receiver<HotkeyAction>,
    pub warning_rx: Receiver<Option<String>>,
    state: Arc<HotkeyState>,
    run_loop: Arc<Mutex<Option<usize>>>,
    ready: Arc<ReadySignal>,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyService {
    pub fn start(
        paste: HotkeySpec,
        simulate: HotkeySpec,
        stop: HotkeySpec,
    ) -> Self {
        let (ev_tx, events_rx) = mpsc::channel();
        let (warn_tx, warning_rx) = mpsc::channel();

        let state = Arc::new(HotkeyState {
            specs: Mutex::new((paste, simulate, stop)),
            enabled: AtomicBool::new(true),
            tap_ready: AtomicBool::new(false),
            tap: AtomicUsize::new(0),
            source: AtomicUsize::new(0),
            ev_tx,
            warn_tx,
        });
        let run_loop: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));
        let ready = Arc::new(ReadySignal::new());

        let state_clone = state.clone();
        let rl_clone = run_loop.clone();
        let ready_clone = ready.clone();

        let thread = thread::Builder::new()
            .name("p2t-hotkeys".into())
            .spawn(move || unsafe {
                let rl = CFRunLoopGetCurrent();
                *rl_clone.lock().unwrap() = Some(rl as usize);
                let mode = kCFRunLoopCommonModes;
                let state_ptr = Arc::as_ptr(&state_clone) as *mut c_void;

                // 低频定时器：未授权时持续等待，用户授权后自动挂载事件监听，无需重启应用
                let timer_context = CFRunLoopTimerContext {
                    version: 0,
                    info: state_ptr,
                    retain: std::ptr::null(),
                    release: std::ptr::null(),
                    copy_description: std::ptr::null(),
                };
                let retry_timer = CFRunLoopTimerCreate(
                    std::ptr::null_mut(),
                    0.0,
                    0.5,
                    0,
                    0,
                    hotkey_retry_callback,
                    &timer_context,
                );
                if !retry_timer.is_null() {
                    CFRunLoopAddTimer(rl, retry_timer, mode);
                }

                // 首次直接尝试创建消耗型事件监听，触发 macOS 27 的权限登记弹窗
                try_install_event_tap(rl, &state_clone);
                if !state_clone.tap_ready.load(Ordering::SeqCst) {
                    let _ = state_clone
                        .warn_tx
                        .send(Some(macos_permission_message()));
                }
                ready_clone.notify();

                CFRunLoopRun();

                let tap = state_clone.tap.swap(0, Ordering::SeqCst) as CFMachPortRef;
                let source = state_clone.source.swap(0, Ordering::SeqCst) as CFRunLoopSourceRef;
                if !tap.is_null() {
                    CGEventTapEnable(tap, false);
                }
                if !source.is_null() {
                    CFRunLoopRemoveSource(rl, source, mode);
                    CFRelease(source as *const c_void);
                }
                if !tap.is_null() {
                    CFRelease(tap as *const c_void);
                }
                if !retry_timer.is_null() {
                    CFRunLoopRemoveTimer(rl, retry_timer, mode);
                    CFRunLoopTimerInvalidate(retry_timer);
                    CFRelease(retry_timer as *const c_void);
                }
                *rl_clone.lock().unwrap() = None;
            })
            .ok();

        let service = Self {
            events_rx,
            warning_rx,
            state,
            run_loop,
            ready,
            thread,
        };
        service.ready.wait();
        service
    }

    pub fn update_hotkeys(&self, paste: HotkeySpec, simulate: HotkeySpec, stop: HotkeySpec) {
        if let Ok(mut guard) = self.state.specs.lock() {
            *guard = (paste, simulate, stop);
        }
        self.state.enabled.store(true, Ordering::SeqCst);
        if self.state.tap_ready.load(Ordering::SeqCst) {
            let _ = self.state.warn_tx.send(None);
        }
    }

    pub fn unregister_all(&self) {
        self.state.enabled.store(false, Ordering::SeqCst);
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.state.enabled.store(false, Ordering::SeqCst);
        self.ready.wait();
        if let Some(rl) = *self.run_loop.lock().unwrap() {
            unsafe {
                CFRunLoopStop(rl as CFRunLoopRef);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "C" fn hotkey_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    let state = &*(user_info as *const HotkeyState);

    if matches!(
        event_type,
        K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT | K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    ) {
        let tap = state.tap.load(Ordering::SeqCst) as CFMachPortRef;
        if !tap.is_null() {
            CGEventTapEnable(tap, true);
        }
        return event;
    }

    if event_type != K_CG_EVENT_KEY_DOWN || !state.enabled.load(Ordering::SeqCst) {
        return event;
    }

    let keycode = CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as CGKeyCode;
    let mods = cg_flags_to_mods(CGEventGetFlags(event));

    let (paste, simulate, stop) = match state.specs.lock() {
        Ok(guard) => *guard,
        Err(_) => return event,
    };
    let known_mods = MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN;
    let action = [
        (paste, HotkeyAction::PasteAndType),
        (simulate, HotkeyAction::SimulateSelected),
        (stop, HotkeyAction::Stop),
    ]
    .into_iter()
    .find(|(spec, _)| {
        spec.vk != 0
            && (spec.modifiers & known_mods) == mods
            && vk_to_cg_keycode(spec.vk) == Some(keycode)
    })
    .map(|(_, action)| action);

    if let Some(action) = action {
        let _ = state.ev_tx.send(action);
        // 拦截按键，避免热键继续传递给其他应用（与 Windows RegisterHotKey 行为一致）
        return std::ptr::null_mut();
    }
    event
}

fn activate_existing_instance() {
    unsafe {
        let main_bundle = msg_send_ptr(cls(b"NSBundle\0"), sel(b"mainBundle\0"));
        if main_bundle.is_null() {
            return;
        }
        let Some(bundle_id) = nsstring_to_string(msg_send_ptr(main_bundle, sel(b"bundleIdentifier\0")))
        else {
            return;
        };
        let Ok(c_bundle_id) = CString::new(bundle_id) else {
            return;
        };
        let ns_bundle_id = msg_send_isize_ret_ptr(
            cls(b"NSString\0"),
            sel(b"stringWithUTF8String:\0"),
            c_bundle_id.as_ptr() as isize,
        );
        if ns_bundle_id.is_null() {
            return;
        }
        let apps = msg_send_ptr_ret_ptr(
            cls(b"NSRunningApplication\0"),
            sel(b"runningApplicationsWithBundleIdentifier:\0"),
            ns_bundle_id,
        );
        if apps.is_null() || msg_send_isize(apps, sel(b"count\0")) <= 0 {
            return;
        }
        let app = msg_send_isize_ret_ptr(apps, sel(b"objectAtIndex:\0"), 0);
        if !app.is_null() {
            msg_send_u64_void(
                app,
                sel(b"activateWithOptions:\0"),
                NS_APPLICATION_ACTIVATE_ALL_WINDOWS | NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS,
            );
        }
    }
}

/// 单实例文件锁守卫，重复启动时唤醒已运行的实例
pub struct SingleInstanceGuard {
    file: Option<File>,
    pub is_primary: bool,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Self {
        let path = std::env::temp_dir().join("paste2typing_rust_single_instance.lock");
        let Ok(file) = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
        else {
            return Self {
                file: None,
                is_primary: true,
            };
        };
        let is_primary = unsafe { flock(file.as_raw_fd(), FLOCK_EX | FLOCK_NB) } == 0;
        if !is_primary {
            activate_existing_instance();
        }
        Self {
            file: Some(file),
            is_primary,
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            unsafe {
                flock(file.as_raw_fd(), FLOCK_UN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_to_cg_keycode_covers_defaults_and_common_keys() {
        // 默认快捷键 F10 / F11 / F12
        assert_eq!(vk_to_cg_keycode(0x79), Some(0x6D));
        assert_eq!(vk_to_cg_keycode(0x7A), Some(0x67));
        assert_eq!(vk_to_cg_keycode(0x7B), Some(0x6F));
        // 字母、数字与功能键
        assert_eq!(vk_to_cg_keycode(0x41), Some(0x00)); // A
        assert_eq!(vk_to_cg_keycode(0x5A), Some(0x06)); // Z
        assert_eq!(vk_to_cg_keycode(0x30), Some(0x1D)); // 0
        assert_eq!(vk_to_cg_keycode(0x39), Some(0x19)); // 9
        assert_eq!(vk_to_cg_keycode(0x70), Some(0x7A)); // F1
        assert_eq!(vk_to_cg_keycode(0x83), Some(0x5A)); // F20
        assert_eq!(vk_to_cg_keycode(0x0D), Some(KEY_RETURN));
        assert_eq!(vk_to_cg_keycode(0x09), Some(KEY_TAB));
        assert_eq!(vk_to_cg_keycode(0x9999), None);
    }

    #[test]
    fn platform_services_start_and_drop_cleanly() {
        let guard = SingleInstanceGuard::acquire();
        // 应用正在运行时 is_primary 会是 false，这里只校验加锁/释放流程不崩溃
        let _ = guard.is_primary;
        let fg = ForegroundTracker::start();
        let _ = fg.last_window();
        let hotkeys = HotkeyService::start(
            HotkeySpec { vk: 0x79, modifiers: 0 },
            HotkeySpec { vk: 0x7A, modifiers: 0 },
            HotkeySpec { vk: 0x7B, modifiers: 0 },
        );
        hotkeys.update_hotkeys(
            HotkeySpec { vk: 0x79, modifiers: MOD_WIN },
            HotkeySpec { vk: 0x7A, modifiers: 0 },
            HotkeySpec { vk: 0x7B, modifiers: 0 },
        );
        hotkeys.unregister_all();
        drop(hotkeys);
        drop(fg);
        drop(guard);
    }

    #[test]
    fn accessibility_prompt_options_are_valid() {
        unsafe {
            let options = accessibility_prompt_options();
            assert!(!options.is_null());
            CFRelease(options);
        }
    }

    #[test]
    fn ascii_to_cg_keycode_covers_all_printable_ascii_uniquely() {
        let mut seen = std::collections::HashSet::new();
        for b in 0x20u8..=0x7Eu8 {
            let ch = b as char;
            let mapped = ascii_to_cg_keycode(ch);
            assert!(mapped.is_some(), "missing mapping for {:?}", ch);
            assert!(
                seen.insert(mapped.unwrap()),
                "duplicate mapping {:?} for {:?}",
                mapped,
                ch
            );
        }
        assert_eq!(seen.len(), 95);

        assert_eq!(ascii_to_cg_keycode('a'), Some((0x00, false)));
        assert_eq!(ascii_to_cg_keycode('A'), Some((0x00, true)));
        assert_eq!(ascii_to_cg_keycode('0'), Some((0x1D, false)));
        assert_eq!(ascii_to_cg_keycode(')'), Some((0x1D, true)));
        assert_eq!(ascii_to_cg_keycode('1'), Some((0x12, false)));
        assert_eq!(ascii_to_cg_keycode('!'), Some((0x12, true)));
        assert_eq!(ascii_to_cg_keycode(' '), Some((0x31, false)));
        assert_eq!(ascii_to_cg_keycode('-'), Some((0x1B, false)));
        assert_eq!(ascii_to_cg_keycode('_'), Some((0x1B, true)));
        assert_eq!(ascii_to_cg_keycode('/'), Some((0x2C, false)));
        assert_eq!(ascii_to_cg_keycode('?'), Some((0x2C, true)));
        assert_eq!(ascii_to_cg_keycode('`'), Some((0x32, false)));
        assert_eq!(ascii_to_cg_keycode('~'), Some((0x32, true)));
        assert_eq!(ascii_to_cg_keycode('\\'), Some((0x2A, false)));
        assert_eq!(ascii_to_cg_keycode('|'), Some((0x2A, true)));
        assert_eq!(ascii_to_cg_keycode('\''), Some((0x27, false)));
        assert_eq!(ascii_to_cg_keycode('"'), Some((0x27, true)));
    }

    #[test]
    fn ascii_to_cg_keycode_rejects_control_and_non_ascii() {
        for ch in ['\n', '\t', '\0', '\x7F', '中', 'é', '🚀'] {
            assert_eq!(ascii_to_cg_keycode(ch), None, "unexpected mapping for {:?}", ch);
        }
    }

    #[test]
    fn private_event_source_creates_and_releases() {
        unsafe {
            let source = CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_PRIVATE);
            assert!(!source.is_null());
            CFRelease(source as *const c_void);
        }
    }

    #[test]
    fn cg_flags_to_mods_maps_independent_modifier_bits() {
        assert_eq!(cg_flags_to_mods(0), 0);
        assert_eq!(cg_flags_to_mods(K_CG_EVENT_FLAG_MASK_SHIFT), MOD_SHIFT);
        assert_eq!(cg_flags_to_mods(K_CG_EVENT_FLAG_MASK_CONTROL), MOD_CONTROL);
        assert_eq!(cg_flags_to_mods(K_CG_EVENT_FLAG_MASK_ALTERNATE), MOD_ALT);
        assert_eq!(cg_flags_to_mods(K_CG_EVENT_FLAG_MASK_COMMAND), MOD_WIN);
        assert_eq!(
            cg_flags_to_mods(
                K_CG_EVENT_FLAG_MASK_SHIFT
                    | K_CG_EVENT_FLAG_MASK_CONTROL
                    | K_CG_EVENT_FLAG_MASK_ALTERNATE
                    | K_CG_EVENT_FLAG_MASK_COMMAND
                    | 0x0001_0000 // AlphaShift，不应影响组合判断
            ),
            MOD_SHIFT | MOD_CONTROL | MOD_ALT | MOD_WIN
        );
    }
}
