use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Frame, Key, Layout, Margin,
    RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Vec2, ViewportCommand,
};

use crate::hotkey::{
    egui_key_to_vk, format_hotkey, HotkeyAction, HotkeyBinding,
};
use crate::models::{
    AppSettings, CommonTextItem, HistoryItem, APP_NAME, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
};
use crate::platform::{self, ForegroundTracker, HotkeyService};
use crate::store::DataStore;
use crate::theme::{apply_visuals, Palette};
use crate::typing::{TypingEndReason, TypingEvent, TypingService};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    History,
    Snippets,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Paste,
    Simulate,
    Stop,
}

struct Toast {
    title: String,
    message: String,
    color: Color32,
    expires_at: Instant,
}

struct SnippetModal {
    editing_id: Option<String>,
    category: String,
    content: String,
    error: Option<String>,
}

pub struct Paste2TypingApp {
    store: DataStore,
    settings: AppSettings,
    history: Vec<HistoryItem>,
    snippets: Vec<CommonTextItem>,

    active_tab: Tab,
    selected_history_id: Option<String>,
    selected_snippet_id: Option<String>,

    history_search: String,
    snippet_search: String,
    snippet_category: String,

    snippet_modal: Option<SnippetModal>,
    confirm_clear_history: bool,
    recording_slot: Option<HotkeySlot>,
    hotkey_warning: Option<String>,
    hotkey_conflict_msg: Option<String>,

    status_text: String,
    status_color: Color32,
    progress: Option<(usize, usize)>,
    active_session_id: Option<u64>,
    toast: Option<Toast>,

    typing: TypingService,
    hotkeys: HotkeyService,
    foreground: ForegroundTracker,
    clipboard_rx: Receiver<String>,
    clipboard_writer: Option<arboard::Clipboard>,
    logo_tex: Option<egui::TextureHandle>,
}

impl Paste2TypingApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::fonts::configure_cjk_fonts(&cc.egui_ctx);

        let logo_tex = load_logo_texture(&cc.egui_ctx);

        let store = DataStore::new();
        let settings = store.load_settings();
        let history = store.load_history();
        let snippets = store.load_snippets();

        let palette = Palette::from_dark(settings.is_dark_mode);
        apply_visuals(&cc.egui_ctx, &palette);

        let hotkeys = HotkeyService::start(
            HotkeyBinding {
                vk: settings.paste_hotkey_vk,
                modifiers: settings.paste_hotkey_modifiers,
            },
            HotkeyBinding {
                vk: settings.simulate_hotkey_vk,
                modifiers: settings.simulate_hotkey_modifiers,
            },
            HotkeyBinding {
                vk: settings.stop_hotkey_vk,
                modifiers: settings.stop_hotkey_modifiers,
            },
        );

        // macOS 首次启动未授权时主动弹出系统授权引导
        #[cfg(target_os = "macos")]
        if !platform::check_accessibility_permission() {
            platform::request_accessibility_permission();
        }

        let foreground = ForegroundTracker::start();
        let clipboard_rx = start_clipboard_watcher(history.first().map(|h| h.content.clone()));
        let clipboard_writer = arboard::Clipboard::new().ok();

        let selected_history_id = history.first().map(|h| h.id.clone());
        let selected_snippet_id = snippets.first().map(|s| s.id.clone());

        Self {
            store,
            settings,
            history,
            snippets,
            active_tab: Tab::History,
            selected_history_id,
            selected_snippet_id,
            history_search: String::new(),
            snippet_search: String::new(),
            snippet_category: "全部分类".to_string(),
            snippet_modal: None,
            confirm_clear_history: false,
            recording_slot: None,
            hotkey_warning: None,
            hotkey_conflict_msg: None,
            status_text: "系统就绪".to_string(),
            status_color: palette.success,
            progress: None,
            active_session_id: None,
            toast: None,
            typing: TypingService::new(),
            hotkeys,
            foreground,
            clipboard_rx,
            clipboard_writer,
            logo_tex,
        }
    }

    fn poll_background_events(&mut self, ctx: &egui::Context) {
        let palette = Palette::from_dark(self.settings.is_dark_mode);

        // 剪贴板更新
        while let Ok(text) = self.clipboard_rx.try_recv() {
            self.add_history_item(text);
        }

        // 热键注册警告
        while let Ok(warn) = self.hotkeys.warning_rx.try_recv() {
            self.hotkey_warning = warn;
        }
        #[cfg(target_os = "macos")]
        if self.hotkey_warning.is_some()
            && (platform::check_accessibility_permission()
                || platform::check_post_event_permission())
        {
            self.hotkey_warning = None;
        }

        // 全局热键触发
        let mut actions = Vec::new();
        while let Ok(action) = self.hotkeys.events_rx.try_recv() {
            actions.push(action);
        }
        for action in actions {
            self.handle_hotkey(action, ctx);
        }

        // 模拟输入事件
        let mut typing_events = Vec::new();
        while let Ok(ev) = self.typing.events_rx.try_recv() {
            typing_events.push(ev);
        }
        for ev in typing_events {
            match ev {
                TypingEvent::Status { session_id, text } => {
                    if self.active_session_id == Some(session_id) {
                        self.status_text = text;
                        self.status_color = palette.accent;
                    }
                }
                TypingEvent::Progress {
                    session_id,
                    sent,
                    total,
                } => {
                    if self.active_session_id == Some(session_id) {
                        self.progress = Some((sent, total));
                    }
                }
                TypingEvent::Finished { session_id, result } => {
                    if self.active_session_id == Some(session_id) {
                        self.active_session_id = None;
                        self.progress = None;
                        let (title, color) = match result.reason {
                            TypingEndReason::Completed => ("模拟输入完成", palette.success),
                            TypingEndReason::Stopped => ("已停止模拟输入", palette.warning),
                            TypingEndReason::Failed => ("模拟输入异常", palette.danger),
                        };
                        self.status_text = title.to_string();
                        self.status_color = color;
                        self.show_toast(title, &result.message, color);
                        if self.settings.play_notification_sound {
                            platform::play_notification_sound();
                        }
                        // 输入结束后恢复窗口显示（仅当用户触发了隐藏时）
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    }
                }
            }
        }

        // 自动清除过期 Toast
        if let Some(toast) = &self.toast {
            if Instant::now() >= toast.expires_at {
                self.toast = None;
            }
        }
    }

    fn handle_hotkey(&mut self, action: HotkeyAction, ctx: &egui::Context) {
        let palette = Palette::from_dark(self.settings.is_dark_mode);
        match action {
            HotkeyAction::PasteAndType => {
                let mut text = self
                    .clipboard_writer
                    .as_mut()
                    .and_then(|cb| cb.get_text().ok())
                    .unwrap_or_default();
                if text.trim().is_empty() {
                    if let Some(first) = self.history.first() {
                        text = first.content.clone();
                    }
                }
                if !text.trim().is_empty() {
                    self.start_typing_session(text, ctx);
                } else {
                    self.show_toast("剪贴板为空", "未检测到可输入的文本内容", palette.warning);
                }
            }
            HotkeyAction::SimulateSelected => {
                let text = match self.active_tab {
                    Tab::History => self
                        .selected_history_id
                        .as_ref()
                        .and_then(|id| self.history.iter().find(|x| &x.id == id))
                        .map(|x| x.content.clone()),
                    Tab::Snippets => self
                        .selected_snippet_id
                        .as_ref()
                        .and_then(|id| self.snippets.iter().find(|x| &x.id == id))
                        .map(|x| x.content.clone()),
                    Tab::Settings => None,
                };
                if let Some(content) = text {
                    self.start_typing_session(content, ctx);
                } else {
                    self.show_toast(
                        "请先选择条目",
                        "请先在历史记录或常用文本中选中一项",
                        palette.warning,
                    );
                }
            }
            HotkeyAction::Stop => {
                if self.typing.is_typing() {
                    self.typing.stop();
                } else {
                    self.status_text = "当前没有进行中的输入".to_string();
                    self.status_color = palette.text_secondary;
                }
            }
        }
    }

    fn start_typing_session(&mut self, text: String, ctx: &egui::Context) {
        if text.trim().is_empty() {
            return;
        }
        let palette = Palette::from_dark(self.settings.is_dark_mode);

        // 先写入剪贴板
        self.copy_to_clipboard(&text);

        // 最小化自身并把焦点还给上一个外部前台窗口
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        self.foreground.restore_last_window();

        let total = text.chars().count();
        let session_id = self.typing.start_typing(
            text,
            self.settings.global_delay_sec,
            self.settings.key_interval_ms as i32,
        );
        self.active_session_id = Some(session_id);
        self.progress = Some((0, total));
        self.status_text = "准备模拟输入…".to_string();
        self.status_color = palette.accent;
    }

    fn copy_to_clipboard(&mut self, text: &str) {
        if let Some(cb) = self.clipboard_writer.as_mut() {
            let _ = cb.set_text(text.to_string());
        } else if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(text.to_string());
            self.clipboard_writer = Some(cb);
        }
    }

    fn add_history_item(&mut self, content: String) {
        if content.trim().is_empty() {
            return;
        }
        self.history.retain(|x| x.content != content);
        let item = HistoryItem::new(content);
        let id = item.id.clone();
        self.history.insert(0, item);
        let max = self.settings.max_history_count.max(1);
        if self.history.len() > max {
            self.history.truncate(max);
        }
        self.selected_history_id = Some(id);
        self.store.save_history(&self.history);
    }

    fn show_toast(&mut self, title: &str, message: &str, color: Color32) {
        self.toast = Some(Toast {
            title: title.to_string(),
            message: message.to_string(),
            color,
            expires_at: Instant::now() + Duration::from_secs(3),
        });
    }

    fn sync_hotkeys(&self) {
        self.hotkeys.update_hotkeys(
            HotkeyBinding {
                vk: self.settings.paste_hotkey_vk,
                modifiers: self.settings.paste_hotkey_modifiers,
            },
            HotkeyBinding {
                vk: self.settings.simulate_hotkey_vk,
                modifiers: self.settings.simulate_hotkey_modifiers,
            },
            HotkeyBinding {
                vk: self.settings.stop_hotkey_vk,
                modifiers: self.settings.stop_hotkey_modifiers,
            },
        );
    }

    fn handle_hotkey_recording(&mut self, ctx: &egui::Context) {
        let Some(slot) = self.recording_slot else {
            return;
        };

        let mut captured: Option<(u32, i32)> = None;
        let mut cancel = false;

        ctx.input(|i| {
            let mut mods = 0u32;
            if i.modifiers.ctrl {
                mods |= MOD_CONTROL;
            }
            if i.modifiers.alt {
                mods |= MOD_ALT;
            }
            if i.modifiers.shift {
                mods |= MOD_SHIFT;
            }
            if i.modifiers.mac_cmd || i.modifiers.command && cfg!(target_os = "macos") {
                mods |= MOD_WIN;
            }

            for ev in &i.events {
                if let egui::Event::Key {
                    key, pressed: true, ..
                } = ev
                {
                    if *key == Key::Escape {
                        cancel = true;
                        break;
                    }
                    if let Some(vk) = egui_key_to_vk(*key) {
                        captured = Some((mods, vk));
                        break;
                    }
                }
            }
        });

        if cancel {
            self.recording_slot = None;
            self.hotkey_conflict_msg = None;
            self.sync_hotkeys();
            return;
        }

        if let Some((mods, vk)) = captured {
            let duplicate = self.is_hotkey_duplicate(slot, mods, vk);
            if duplicate {
                self.hotkey_conflict_msg = Some("该快捷键已被其他功能占用，请换一个组合".into());
                return;
            }

            match slot {
                HotkeySlot::Paste => {
                    self.settings.paste_hotkey_modifiers = mods;
                    self.settings.paste_hotkey_vk = vk;
                }
                HotkeySlot::Simulate => {
                    self.settings.simulate_hotkey_modifiers = mods;
                    self.settings.simulate_hotkey_vk = vk;
                }
                HotkeySlot::Stop => {
                    self.settings.stop_hotkey_modifiers = mods;
                    self.settings.stop_hotkey_vk = vk;
                }
            }

            self.recording_slot = None;
            self.hotkey_conflict_msg = None;
            self.store.save_settings(&self.settings);
            self.sync_hotkeys();
        }
    }

    fn is_hotkey_duplicate(&self, slot: HotkeySlot, mods: u32, vk: i32) -> bool {
        let slots = [
            (
                HotkeySlot::Paste,
                self.settings.paste_hotkey_modifiers,
                self.settings.paste_hotkey_vk,
            ),
            (
                HotkeySlot::Simulate,
                self.settings.simulate_hotkey_modifiers,
                self.settings.simulate_hotkey_vk,
            ),
            (
                HotkeySlot::Stop,
                self.settings.stop_hotkey_modifiers,
                self.settings.stop_hotkey_vk,
            ),
        ];
        slots
            .iter()
            .any(|(s, m, v)| *s != slot && *v != 0 && *m == mods && *v == vk)
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        Frame::none()
            .fill(p.bg_sidebar)
            .inner_margin(Margin::symmetric(16.0, 20.0))
            .show(ui, |ui| {
                ui.set_min_width(196.0);
                ui.set_max_width(196.0);

                // 品牌 Logo 区（浅色底衬，保证与 Dock 图标色彩一致）
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(
                        rect,
                        Rounding::same(10.0),
                        Color32::from_rgb(244, 246, 251),
                    );
                    if let Some(tex) = &self.logo_tex {
                        painter.image(
                            tex.id(),
                            rect.shrink(3.0),
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        painter.text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "P2T",
                            egui::FontId::proportional(11.5),
                            p.accent,
                        );
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(APP_NAME)
                                .size(15.5)
                                .strong()
                                .color(p.text_primary),
                        );
                        ui.label(
                            RichText::new(format!("作者：无名氏 · v{}", env!("CARGO_PKG_VERSION")))
                                .size(10.5)
                                .color(p.text_tertiary),
                        );
                    });
                });

                ui.add_space(24.0);

                // 导航按钮
                self.nav_button(
                    ui,
                    p,
                    Tab::History,
                    "剪贴板历史",
                    Some(format!("{}", self.history.len())),
                );
                ui.add_space(4.0);
                self.nav_button(
                    ui,
                    p,
                    Tab::Snippets,
                    "常用文本",
                    Some(format!("{}", self.snippets.len())),
                );
                ui.add_space(4.0);
                self.nav_button(ui, p, Tab::Settings, "偏好设置", None);

                #[cfg(target_os = "macos")]
                let permission_guide_shown = self.render_macos_permission_guide(ui, p);

                // 底部状态卡片
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    Frame::none()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .rounding(Rounding::same(12.0))
                        .inner_margin(Margin::same(13.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());

                            // 快捷键速查
                            let items = [
                                (
                                    "剪贴板输入",
                                    format_hotkey(
                                        self.settings.paste_hotkey_modifiers,
                                        self.settings.paste_hotkey_vk,
                                    ),
                                ),
                                (
                                    "输入选中项",
                                    format_hotkey(
                                        self.settings.simulate_hotkey_modifiers,
                                        self.settings.simulate_hotkey_vk,
                                    ),
                                ),
                                (
                                    "紧急停止",
                                    format_hotkey(
                                        self.settings.stop_hotkey_modifiers,
                                        self.settings.stop_hotkey_vk,
                                    ),
                                ),
                            ];

                            for (label, key) in items {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(label).size(11.0).color(p.text_tertiary),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        keycap_badge(ui, p, &key);
                                    });
                                });
                                ui.add_space(3.0);
                            }

                            ui.add_space(7.0);
                            ui.separator();
                            ui.add_space(7.0);

                            // 状态行（发光圆点）
                            ui.horizontal(|ui| {
                                let (dot_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                                let halo = Color32::from_rgba_unmultiplied(
                                    self.status_color.r(),
                                    self.status_color.g(),
                                    self.status_color.b(),
                                    55,
                                );
                                ui.painter().circle_filled(dot_rect.center(), 6.0, halo);
                                ui.painter()
                                    .circle_filled(dot_rect.center(), 3.2, self.status_color);
                                ui.label(
                                    RichText::new(&self.status_text)
                                        .size(11.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                            });

                            if let Some((sent, total)) = self.progress {
                                ui.add_space(6.0);
                                let ratio = if total > 0 {
                                    (sent as f32 / total as f32).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let bar = egui::ProgressBar::new(ratio)
                                    .desired_height(5.0)
                                    .fill(p.accent);
                                ui.add(bar);
                                ui.add_space(4.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("停止输入").size(11.0).color(p.danger),
                                        )
                                        .fill(p.danger_soft)
                                        .stroke(Stroke::new(1.0_f32, p.danger))
                                        .rounding(Rounding::same(6.0)),
                                    )
                                    .clicked()
                                {
                                    self.typing.stop();
                                }
                            }
                        });

                    #[cfg(target_os = "macos")]
                    let suppress_warning = permission_guide_shown;
                    #[cfg(not(target_os = "macos"))]
                    let suppress_warning = false;

                    if !suppress_warning {
                    if let Some(warn) = &self.hotkey_warning {
                        ui.add_space(8.0);
                        Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 24))
                            .stroke(Stroke::new(1.0_f32, p.warning))
                            .rounding(Rounding::same(9.0))
                            .inner_margin(Margin::same(9.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(warn).size(10.5).color(p.warning));
                            });
                    }
                    }
                });
            });
    }

    #[cfg(target_os = "macos")]
    fn render_macos_permission_guide(&mut self, ui: &mut egui::Ui, p: &Palette) -> bool {
        let granted = platform::check_accessibility_permission()
            || platform::check_post_event_permission();
        if granted && self.hotkey_warning.is_none() {
            return false;
        }

        ui.add_space(12.0);
        Frame::none()
            .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 24))
            .stroke(Stroke::new(1.0_f32, p.warning))
            .rounding(Rounding::same(9.0))
            .inner_margin(Margin::same(9.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(if granted {
                        "权限状态待确认"
                    } else {
                        "需要 macOS 权限"
                    })
                    .size(11.5)
                    .strong()
                    .color(p.warning),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("全局快捷键与模拟输入需在「设备控制和数据访问（辅助功能）/ 输入监控」中授权 {APP_NAME}。"))
                        .size(10.0)
                        .color(p.text_secondary),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let button = |label: &str| {
                        egui::Button::new(
                            RichText::new(label).size(10.5).color(p.text_primary),
                        )
                        .fill(p.bg_chip)
                        .stroke(Stroke::new(1.0_f32, p.border_strong))
                        .rounding(Rounding::same(6.0))
                    };
                    if ui.add(button("请求授权")).clicked() {
                        platform::request_accessibility_permission();
                    }
                    if ui.add(button("打开设置")).clicked() {
                        platform::open_accessibility_settings();
                    }
                });
                ui.add_space(6.0);
                if ui.small_button("重新检测权限").clicked() {
                    if platform::request_accessibility_permission() {
                        self.hotkey_warning = None;
                        self.sync_hotkeys();
                    } else {
                        self.hotkey_warning = Some(format!(
                            "仍未获得设备控制和数据访问权限，请在系统设置中勾选 {APP_NAME}"
                        ));
                    }
                }
            });
        true
    }

    fn nav_button(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        tab: Tab,
        label: &str,
        badge: Option<String>,
    ) {
        let active = self.active_tab == tab;
        let bg = if active {
            p.accent_soft
        } else {
            Color32::TRANSPARENT
        };
        let fg = if active { p.accent } else { p.text_secondary };

        let desired = Vec2::new(ui.available_width(), 40.0);
        let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

        let fill = if active {
            bg
        } else if resp.hovered() {
            p.bg_card_hover
        } else {
            Color32::TRANSPARENT
        };

        let painter = ui.painter();
        painter.rect_filled(rect, Rounding::same(9.0), fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + 9.0),
                Vec2::new(3.0, rect.height() - 18.0),
            );
            painter.rect_filled(bar, Rounding::same(2.0), p.accent);
        }

        painter.text(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.5),
            fg,
        );

        if let Some(count) = badge {
            let badge_rect = egui::Rect::from_min_size(
                egui::pos2(rect.right() - 42.0, rect.center().y - 10.0),
                Vec2::new(30.0, 20.0),
            );
            painter.rect_filled(
                badge_rect,
                Rounding::same(6.0),
                if active { p.accent_soft } else { p.bg_chip },
            );
            painter.text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                count,
                egui::FontId::proportional(10.5),
                if active { p.accent } else { p.text_tertiary },
            );
        }

        if resp.clicked() {
            self.active_tab = tab;
        }
    }

    fn render_history_page(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // 顶部标题与工具栏
        page_header(
            ui,
            p,
            "剪贴板历史",
            "自动监听系统剪贴板，双击条目或按全局热键即可模拟输入",
            |ui| {
                if !self.history.is_empty() && ghost_button(ui, p, "清空", true) {
                    self.confirm_clear_history = true;
                }

                let has_sel = self.selected_history_id.is_some();
                let key_name = format_hotkey(
                    self.settings.simulate_hotkey_modifiers,
                    self.settings.simulate_hotkey_vk,
                );
                if ui
                    .add_enabled(
                        has_sel,
                        egui::Button::new(
                            RichText::new(format!("模拟输入 ({key_name})"))
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if has_sel { p.accent } else { p.bg_chip })
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(128.0, 32.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    if let Some(id) = self.selected_history_id.clone() {
                        if let Some(item) = self.history.iter().find(|x| x.id == id) {
                            let content = item.content.clone();
                            self.start_typing_session(content, ctx);
                        }
                    }
                }
            },
        );

        ui.add_space(8.0);

        if search_field(ui, p, &mut self.history_search, "搜索剪贴板历史…") {
            self.history_search.clear();
        }

        ui.add_space(10.0);

        let query = self.history_search.trim().to_lowercase();
        let filtered: Vec<HistoryItem> = self
            .history
            .iter()
            .filter(|item| query.is_empty() || item.content.to_lowercase().contains(&query))
            .cloned()
            .collect();

        if filtered.is_empty() {
            empty_state(
                ui,
                p,
                "暂无剪贴板记录",
                if query.is_empty() {
                    "复制任意文本后会自动出现在这里"
                } else {
                    "没有匹配当前搜索关键词的记录"
                },
            );
            return;
        }

        let mut action_simulate: Option<String> = None;
        let mut action_copy: Option<String> = None;
        let mut action_delete: Option<String> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (idx, item) in filtered.iter().enumerate() {
                    let selected = self.selected_history_id.as_deref() == Some(item.id.as_str());
                    let bg = if selected {
                        p.bg_card_selected
                    } else {
                        p.bg_card
                    };
                    let border = if selected { p.accent } else { p.border };

                    ui.push_id(&item.id, |ui| {
                        let mut btn_hit = false;
                        let mut btn_hover = false;

                        let card_frame = Frame::none()
                            .fill(bg)
                            .stroke(Stroke::new(if selected { 1.4_f32 } else { 1.0_f32 }, border))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(Margin::symmetric(15.0, 12.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    // 序号徽章
                                    let badge_text = format!("{:02}", idx + 1);
                                    Frame::none()
                                        .fill(if selected { p.accent_soft } else { p.bg_chip })
                                        .rounding(Rounding::same(6.0))
                                        .inner_margin(Margin::symmetric(7.0, 4.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(badge_text)
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(if selected {
                                                        p.accent
                                                    } else {
                                                        p.text_tertiary
                                                    }),
                                            );
                                        });

                                    ui.add_space(6.0);

                                    let content_width = (ui.available_width() - 168.0).max(120.0);

                                    ui.allocate_ui_with_layout(
                                        Vec2::new(content_width, 38.0),
                                        Layout::top_down(Align::LEFT),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(item.preview_text(88))
                                                        .size(13.0)
                                                        .color(p.text_primary),
                                                )
                                                .selectable(false),
                                            );
                                            ui.add_space(2.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!(
                                                        "{} 字符  ·  {}",
                                                        item.char_count(),
                                                        item.formatted_time()
                                                    ))
                                                    .size(11.0)
                                                    .color(p.text_tertiary),
                                                )
                                                .selectable(false),
                                            );
                                        },
                                    );

                                    // 右侧操作按钮
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let r_del = small_action_resp(ui, p, "删除", Some(p.danger));
                                        let r_copy = small_action_resp(ui, p, "复制", None);
                                        let r_sim = small_action_resp(ui, p, "输入", Some(p.accent));

                                        if r_del.clicked() {
                                            action_delete = Some(item.id.clone());
                                            btn_hit = true;
                                        }
                                        if r_copy.clicked() {
                                            action_copy = Some(item.content.clone());
                                            btn_hit = true;
                                        }
                                        if r_sim.clicked() {
                                            action_simulate = Some(item.content.clone());
                                            btn_hit = true;
                                        }
                                        btn_hover =
                                            r_del.hovered() || r_copy.hovered() || r_sim.hovered();
                                    });
                                });
                            });

                        // 整张卡片空白/文字/徽章区域均可点击选中、双击输入，且不拦截右侧按钮
                        let visible_card = card_frame.response.rect.intersect(ui.clip_rect());
                        let no_modal = self.snippet_modal.is_none() && !self.confirm_clear_history;
                        if no_modal
                            && !btn_hit
                            && !btn_hover
                            && ui.rect_contains_pointer(visible_card)
                        {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            let (clicked, dbl_clicked) = ui.input(|i| {
                                (
                                    i.pointer.primary_clicked(),
                                    i.pointer.button_double_clicked(egui::PointerButton::Primary),
                                )
                            });
                            if clicked {
                                self.selected_history_id = Some(item.id.clone());
                            }
                            if dbl_clicked {
                                action_simulate = Some(item.content.clone());
                            }
                        }
                    });

                    ui.add_space(8.0);
                }
            });

        if let Some(content) = action_copy {
            self.copy_to_clipboard(&content);
            self.show_toast("已复制", "文本已写入系统剪贴板", p.success);
        }
        if let Some(id) = action_delete {
            self.history.retain(|x| x.id != id);
            if self.selected_history_id.as_deref() == Some(id.as_str()) {
                self.selected_history_id = self.history.first().map(|x| x.id.clone());
            }
            self.store.save_history(&self.history);
        }
        if let Some(content) = action_simulate {
            self.start_typing_session(content, ctx);
        }
    }

    fn render_snippets_page(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let default_new_category = if self.snippet_category == "全部分类" {
            "常用".to_string()
        } else {
            self.snippet_category.clone()
        };

        page_header(
            ui,
            p,
            "常用文本",
            "按分组管理高频使用的邮箱、命令、模板与测试文本",
            |ui| {
                if primary_button(ui, p, "+ 新增文本", Vec2::new(108.0, 32.0)) {
                    self.snippet_modal = Some(SnippetModal {
                        editing_id: None,
                        category: default_new_category,
                        content: String::new(),
                        error: None,
                    });
                }
            },
        );

        ui.add_space(8.0);

        if search_field(ui, p, &mut self.snippet_search, "搜索内容或分组…") {
            self.snippet_search.clear();
        }

        ui.add_space(10.0);

        // 分组筛选（带条目数量）
        let mut cat_counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for item in &self.snippets {
            let cat = item.category.trim();
            if !cat.is_empty() {
                *cat_counts.entry(cat.to_string()).or_insert(0) += 1;
            }
        }
        if !self.snippet_category.is_empty()
            && self.snippet_category != "全部分类"
            && !cat_counts.contains_key(&self.snippet_category)
        {
            self.snippet_category = "全部分类".to_string();
        }

        ui.horizontal_wrapped(|ui| {
            if filter_chip(
                ui,
                p,
                &format!("全部分类 · {}", self.snippets.len()),
                self.snippet_category == "全部分类",
            ) {
                self.snippet_category = "全部分类".to_string();
            }
            for (cat, count) in &cat_counts {
                if filter_chip(
                    ui,
                    p,
                    &format!("{cat} · {count}"),
                    self.snippet_category == *cat,
                ) {
                    self.snippet_category = cat.clone();
                }
            }
        });

        ui.add_space(10.0);

        let query = self.snippet_search.trim().to_lowercase();
        let filtered: Vec<CommonTextItem> = self
            .snippets
            .iter()
            .filter(|s| {
                let ok_cat = self.snippet_category == "全部分类"
                    || s.category == self.snippet_category;
                let ok_q = query.is_empty()
                    || s.content.to_lowercase().contains(&query)
                    || s.category.to_lowercase().contains(&query);
                ok_cat && ok_q
            })
            .cloned()
            .collect();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "共 {} 条模板{}",
                    filtered.len(),
                    if self.snippet_category == "全部分类" {
                        String::new()
                    } else {
                        format!("  ·  分组：{}", self.snippet_category)
                    }
                ))
                .size(11.5)
                .color(p.text_tertiary),
            );
            if self.snippet_category != "全部分类" && ui.small_button("清除筛选").clicked() {
                self.snippet_category = "全部分类".to_string();
            }
        });
        ui.add_space(6.0);

        if filtered.is_empty() {
            empty_state(
                ui,
                p,
                "暂无常用文本",
                if query.is_empty() && self.snippet_category == "全部分类" {
                    "点击右上角「+ 新增文本」创建第一条模板"
                } else {
                    "没有匹配的模板，试试切换分组或清空搜索"
                },
            );
            return;
        }

        let mut action_sim: Option<String> = None;
        let mut action_edit: Option<CommonTextItem> = None;
        let mut action_del: Option<String> = None;
        let mut action_copy: Option<String> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for item in &filtered {
                    let selected = self.selected_snippet_id.as_deref() == Some(item.id.as_str());
                    let bg = if selected {
                        p.bg_card_selected
                    } else {
                        p.bg_card
                    };
                    let border = if selected { p.accent } else { p.border };

                    ui.push_id(&item.id, |ui| {
                        let mut btn_hit = false;
                        let mut btn_hover = false;

                        let card_frame = Frame::none()
                            .fill(bg)
                            .stroke(Stroke::new(if selected { 1.4_f32 } else { 1.0_f32 }, border))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(Margin::symmetric(15.0, 12.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let content_width = (ui.available_width() - 214.0).max(120.0);

                                    ui.allocate_ui_with_layout(
                                        Vec2::new(content_width, 40.0),
                                        Layout::top_down(Align::LEFT),
                                        |ui| {
                                            ui.horizontal(|ui| {
                                                Frame::none()
                                                    .fill(p.accent_soft)
                                                    .rounding(Rounding::same(5.0))
                                                    .inner_margin(Margin::symmetric(6.0, 2.0))
                                                    .show(ui, |ui| {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&item.category)
                                                                    .size(10.5)
                                                                    .color(p.accent),
                                                            )
                                                            .selectable(false),
                                                        );
                                                    });
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "{} 字符",
                                                            item.char_count()
                                                        ))
                                                        .size(10.5)
                                                        .color(p.text_tertiary),
                                                    )
                                                    .selectable(false),
                                                );
                                            });
                                            ui.add_space(4.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(item.preview_text(100))
                                                        .size(13.0)
                                                        .color(p.text_primary),
                                                )
                                                .selectable(false),
                                            );
                                        },
                                    );

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let r_del = small_action_resp(ui, p, "删除", Some(p.danger));
                                        let r_edit = small_action_resp(ui, p, "编辑", None);
                                        let r_copy = small_action_resp(ui, p, "复制", None);
                                        let r_sim = small_action_resp(ui, p, "输入", Some(p.accent));

                                        if r_del.clicked() {
                                            action_del = Some(item.id.clone());
                                            btn_hit = true;
                                        }
                                        if r_edit.clicked() {
                                            action_edit = Some(item.clone());
                                            btn_hit = true;
                                        }
                                        if r_copy.clicked() {
                                            action_copy = Some(item.content.clone());
                                            btn_hit = true;
                                        }
                                        if r_sim.clicked() {
                                            action_sim = Some(item.content.clone());
                                            btn_hit = true;
                                        }
                                        btn_hover = r_del.hovered()
                                            || r_edit.hovered()
                                            || r_copy.hovered()
                                            || r_sim.hovered();
                                    });
                                });
                            });

                        // 整张卡片空白/文字/标签区域均可点击选中、双击输入，且不拦截右侧按钮
                        let visible_card = card_frame.response.rect.intersect(ui.clip_rect());
                        let no_modal = self.snippet_modal.is_none() && !self.confirm_clear_history;
                        if no_modal
                            && !btn_hit
                            && !btn_hover
                            && ui.rect_contains_pointer(visible_card)
                        {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            let (clicked, dbl_clicked) = ui.input(|i| {
                                (
                                    i.pointer.primary_clicked(),
                                    i.pointer.button_double_clicked(egui::PointerButton::Primary),
                                )
                            });
                            if clicked {
                                self.selected_snippet_id = Some(item.id.clone());
                            }
                            if dbl_clicked {
                                action_sim = Some(item.content.clone());
                            }
                        }
                    });

                    ui.add_space(8.0);
                }
            });

        if let Some(item) = action_edit {
            self.snippet_modal = Some(SnippetModal {
                editing_id: Some(item.id),
                category: item.category,
                content: item.content,
                error: None,
            });
        }
        if let Some(id) = action_del {
            self.snippets.retain(|x| x.id != id);
            if self.selected_snippet_id.as_deref() == Some(id.as_str()) {
                self.selected_snippet_id = self.snippets.first().map(|x| x.id.clone());
            }
            self.store.save_snippets(&self.snippets);
        }
        if let Some(content) = action_sim {
            self.start_typing_session(content, ctx);
        }
        if let Some(content) = action_copy {
            self.copy_to_clipboard(&content);
            self.show_toast("已复制", "常用文本已写入系统剪贴板", p.success);
        }
    }

    fn render_settings_page(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.label(
            RichText::new("偏好设置")
                .size(21.0)
                .strong()
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("所有更改自动保存并即时生效")
                .size(12.0)
                .color(p.text_tertiary),
        );
        ui.add_space(16.0);

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // 1. 全局快捷键卡片
                settings_card(ui, p, "全局快捷键", "点击右侧按键框后直接按下新组合键，按 Esc 取消录制", |ui| {
                    self.hotkey_row(
                        ui,
                        p,
                        "剪贴板模拟输入",
                        HotkeySlot::Paste,
                        self.settings.paste_hotkey_modifiers,
                        self.settings.paste_hotkey_vk,
                    );
                    ui.add_space(8.0);
                    self.hotkey_row(
                        ui,
                        p,
                        "模拟输入选中项",
                        HotkeySlot::Simulate,
                        self.settings.simulate_hotkey_modifiers,
                        self.settings.simulate_hotkey_vk,
                    );
                    ui.add_space(8.0);
                    self.hotkey_row(
                        ui,
                        p,
                        "紧急停止",
                        HotkeySlot::Stop,
                        self.settings.stop_hotkey_modifiers,
                        self.settings.stop_hotkey_vk,
                    );

                    #[cfg(target_os = "macos")]
                    {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                        let granted = platform::check_accessibility_permission()
                            || platform::check_post_event_permission();
                        let listen_granted = platform::check_listen_event_permission();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("设备控制和数据访问（辅助功能）")
                                    .size(13.0)
                                    .color(p.text_primary),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !granted {
                                    if ui.small_button("打开设置").clicked() {
                                        platform::open_accessibility_settings();
                                    }
                                    if ui.small_button("请求授权").clicked() {
                                        platform::request_accessibility_permission();
                                    }
                                }
                                ui.label(
                                    RichText::new(if granted { "已授权" } else { "未授权" })
                                        .size(12.0)
                                        .color(if granted { p.success } else { p.warning }),
                                );
                            });
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("输入监控")
                                    .size(12.0)
                                    .color(p.text_secondary),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !listen_granted && ui.small_button("输入监控设置").clicked() {
                                    platform::open_input_monitoring_settings();
                                }
                                ui.label(
                                    RichText::new(if listen_granted { "已授权" } else { "未授权" })
                                        .size(11.5)
                                        .color(if listen_granted { p.success } else { p.warning }),
                                );
                            });
                        });
                    }

                    if let Some(err) = &self.hotkey_conflict_msg {
                        ui.add_space(8.0);
                        ui.label(RichText::new(err).size(11.5).color(p.warning));
                    }
                });

                ui.add_space(12.0);

                // 2. 模拟输入参数卡片
                let mut changed = false;
                settings_card(ui, p, "模拟输入参数", "根据目标窗口响应速度微调延迟与按键间隔", |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("全局启动倒计时").size(13.0).color(p.text_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            keycap_badge(
                                ui,
                                p,
                                &format!("{:.1} 秒", self.settings.global_delay_sec),
                            );
                        });
                    });
                    if ui
                        .add(
                            egui::Slider::new(&mut self.settings.global_delay_sec, 0.0..=5.0)
                                .step_by(0.1)
                                .show_value(false),
                        )
                        .changed()
                    {
                        self.settings.global_delay_sec =
                            (self.settings.global_delay_sec * 10.0).round() / 10.0;
                        changed = true;
                    }

                    ui.add_space(12.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("单字符输入间隔").size(13.0).color(p.text_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            keycap_badge(ui, p, &format!("{} ms", self.settings.key_interval_ms));
                        });
                    });
                    if ui
                        .add(
                            egui::Slider::new(&mut self.settings.key_interval_ms, 0..=200)
                                .show_value(false),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(12.0);

                // 3. 外观与偏好卡片
                let mut theme_changed = false;
                settings_card(ui, p, "外观与偏好", "自定义界面主题、历史上限与完成提示音", |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("界面主题").size(13.0).color(p.text_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            for (is_dark, label) in [(false, "浅色"), (true, "深色")] {
                                let active = self.settings.is_dark_mode == is_dark;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(label).size(12.0).color(if active {
                                                Color32::WHITE
                                            } else {
                                                p.text_secondary
                                            }),
                                        )
                                        .fill(if active { p.accent } else { p.bg_chip })
                                        .rounding(Rounding::same(7.0))
                                        .min_size(Vec2::new(56.0, 26.0)),
                                    )
                                    .clicked()
                                    && !active
                                {
                                    self.settings.is_dark_mode = is_dark;
                                    theme_changed = true;
                                    changed = true;
                                }
                            }
                        });
                    });

                    ui.add_space(12.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("历史记录上限").size(13.0).color(p.text_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            for count in [500usize, 200, 100, 50] {
                                let active = self.settings.max_history_count == count;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(format!("{count} 条"))
                                                .size(11.5)
                                                .color(if active {
                                                    p.accent
                                                } else {
                                                    p.text_secondary
                                                }),
                                        )
                                        .fill(if active { p.accent_soft } else { p.bg_chip })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if active { p.accent } else { p.border },
                                        ))
                                        .rounding(Rounding::same(7.0)),
                                    )
                                    .clicked()
                                {
                                    self.settings.max_history_count = count;
                                    if self.history.len() > count {
                                        self.history.truncate(count);
                                        self.store.save_history(&self.history);
                                    }
                                    changed = true;
                                }
                            }
                        });
                    });

                    ui.add_space(12.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("输入完成提示音").size(13.0).color(p.text_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .checkbox(&mut self.settings.play_notification_sound, "")
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    });
                });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{APP_NAME} v{}  ·  无名氏",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(11.5)
                        .color(p.text_tertiary),
                    );
                });

                if theme_changed {
                    let new_p = Palette::from_dark(self.settings.is_dark_mode);
                    apply_visuals(ctx, &new_p);
                }
                if changed {
                    self.store.save_settings(&self.settings);
                }
            });
    }

    fn hotkey_row(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        label: &str,
        slot: HotkeySlot,
        mods: u32,
        vk: i32,
    ) {
        let is_rec = self.recording_slot == Some(slot);
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(13.0).color(p.text_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = if is_rec {
                    "请按下组合键…".to_string()
                } else {
                    format_hotkey(mods, vk)
                };
                let btn = egui::Button::new(
                    RichText::new(text)
                        .size(12.0)
                        .color(if is_rec { p.accent } else { p.text_primary }),
                )
                .fill(if is_rec { p.accent_soft } else { p.bg_input })
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_rec { p.accent } else { p.border_strong },
                ))
                .rounding(Rounding::same(7.0))
                .min_size(Vec2::new(150.0, 28.0));

                if ui.add(btn).clicked() {
                    if is_rec {
                        self.recording_slot = None;
                        self.hotkey_conflict_msg = None;
                        self.sync_hotkeys();
                    } else {
                        self.recording_slot = Some(slot);
                        self.hotkey_conflict_msg = None;
                        self.hotkeys.unregister_all();
                    }
                }
            });
        });
    }

    fn render_modals(&mut self, ctx: &egui::Context, p: &Palette) {
        let has_modal = self.snippet_modal.is_some() || self.confirm_clear_history;
        if has_modal {
            // 按 Esc 关闭弹窗
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.snippet_modal = None;
                self.confirm_clear_history = false;
                return;
            }
            // 半透明背景遮罩
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("p2t_modal_scrim"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(rect, Rounding::ZERO, p.scrim);
                });
        }

        // 新增 / 编辑常用文本弹窗
        let mut close_modal = false;
        let mut save_modal: Option<(Option<String>, String, String)> = None;
        let mut existing_categories: Vec<String> = self
            .snippets
            .iter()
            .map(|s| s.category.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        existing_categories.sort();
        existing_categories.dedup();
        if existing_categories.is_empty() {
            existing_categories.push("常用".to_string());
        }

        if let Some(modal) = &mut self.snippet_modal {
            let is_edit = modal.editing_id.is_some();
            egui::Window::new("")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size(Vec2::new(460.0, 356.0))
                .frame(
                    Frame::none()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0_f32, p.border_strong))
                        .rounding(Rounding::same(14.0))
                        .inner_margin(Margin::same(20.0)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(if is_edit { "编辑常用文本" } else { "新增常用文本" })
                            .size(17.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new("选择已有分组，或输入名称创建新分组")
                            .size(11.5)
                            .color(p.text_tertiary),
                    );
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(RichText::new("分组").size(12.0).color(p.text_secondary));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for cat in &existing_categories {
                            let active = modal.category.trim() == cat;
                            if filter_chip(ui, p, cat, active) {
                                modal.category = cat.clone();
                                modal.error = None;
                            }
                        }
                        if filter_chip(ui, p, "+ 新建分组", false) {
                            modal.category.clear();
                            modal.error = None;
                        }
                    });
                    ui.add_space(6.0);
                    ui.add(
                        TextEdit::singleline(&mut modal.category)
                            .hint_text("分组名称（留空则归入「常用」）")
                            .desired_width(ui.available_width()),
                    );
                    ui.add_space(10.0);
                    ui.label(RichText::new("文本内容").size(12.0).color(p.text_secondary));
                    ui.add_space(4.0);
                    Frame::none()
                        .fill(p.bg_input)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::symmetric(8.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                TextEdit::multiline(&mut modal.content)
                                    .frame(false)
                                    .desired_rows(5)
                                    .desired_width(ui.available_width()),
                            );
                        });

                    if let Some(err) = &modal.error {
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).size(11.5).color(p.danger));
                    }

                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, p, "保存", Vec2::new(72.0, 30.0)) {
                            if modal.content.trim().is_empty() {
                                modal.error = Some("文本内容不能为空".into());
                            } else {
                                let cat = if modal.category.trim().is_empty() {
                                    "常用".to_string()
                                } else {
                                    modal.category.trim().to_string()
                                };
                                save_modal = Some((
                                    modal.editing_id.clone(),
                                    cat,
                                    modal.content.clone(),
                                ));
                            }
                        }
                        ui.add_space(6.0);
                        if ghost_button(ui, p, "取消", false) {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some((editing_id, category, content)) = save_modal {
            if let Some(id) = editing_id {
                if let Some(item) = self.snippets.iter_mut().find(|x| x.id == id) {
                    item.category = category;
                    item.content = content;
                }
            } else {
                let item = CommonTextItem::new(category, content);
                self.selected_snippet_id = Some(item.id.clone());
                self.snippets.insert(0, item);
            }
            self.store.save_snippets(&self.snippets);
            self.snippet_modal = None;
        } else if close_modal {
            self.snippet_modal = None;
        }

        // 清空历史二次确认
        if self.confirm_clear_history {
            let mut do_clear = false;
            let mut cancel = false;
            egui::Window::new("确认清空")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size(Vec2::new(320.0, 120.0))
                .frame(
                    Frame::none()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0_f32, p.border_strong))
                        .rounding(Rounding::same(14.0))
                        .inner_margin(Margin::same(20.0)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("确定要清空所有剪贴板历史记录吗？")
                            .size(13.0)
                            .color(p.text_primary),
                    );
                    ui.add_space(16.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("清空").size(12.5).color(Color32::WHITE),
                                )
                                .fill(p.danger)
                                .rounding(Rounding::same(7.0))
                                .min_size(Vec2::new(68.0, 28.0)),
                            )
                            .clicked()
                        {
                            do_clear = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("取消").size(12.5))
                                    .rounding(Rounding::same(7.0))
                                    .min_size(Vec2::new(64.0, 28.0)),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });

            if do_clear {
                self.history.clear();
                self.selected_history_id = None;
                self.store.save_history(&self.history);
                self.confirm_clear_history = false;
            } else if cancel {
                self.confirm_clear_history = false;
            }
        }
    }

    fn render_toast(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(toast) = &self.toast else {
            return;
        };

        let mut dismiss = false;
        egui::Area::new(egui::Id::new("p2t_toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -20.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let frame = Frame::none()
                    .fill(p.bg_card)
                    .stroke(Stroke::new(1.0_f32, p.border_strong))
                    .rounding(Rounding::same(11.0))
                    .inner_margin(Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (bar_rect, _) =
                                ui.allocate_exact_size(Vec2::new(3.5, 32.0), Sense::hover());
                            ui.painter()
                                .rect_filled(bar_rect, Rounding::same(2.0), toast.color);
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&toast.title)
                                        .size(12.5)
                                        .strong()
                                        .color(toast.color),
                                );
                                ui.label(
                                    RichText::new(&toast.message)
                                        .size(11.5)
                                        .color(p.text_secondary),
                                );
                            });
                        });
                    });
                if frame.response.interact(Sense::click()).clicked() {
                    dismiss = true;
                }
            });

        if dismiss {
            self.toast = None;
        }
    }
}

impl eframe::App for Paste2TypingApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background_events(ctx);
        self.handle_hotkey_recording(ctx);

        let palette = Palette::from_dark(self.settings.is_dark_mode);

        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(232.0)
            .frame(
                Frame::none()
                    .fill(palette.bg_sidebar)
                    .stroke(Stroke::new(0.0_f32, Color32::TRANSPARENT)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui, &palette);
                // 右侧精致分割线
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.right(), rect.top()),
                        egui::pos2(rect.right(), rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, palette.border),
                );
            });

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(palette.bg_canvas)
                    .inner_margin(Margin::symmetric(24.0, 20.0)),
            )
            .show(ctx, |ui| match self.active_tab {
                Tab::History => self.render_history_page(ui, &palette, ctx),
                Tab::Snippets => self.render_snippets_page(ui, &palette, ctx),
                Tab::Settings => self.render_settings_page(ui, &palette, ctx),
            });

        self.render_modals(ctx, &palette);
        self.render_toast(ctx, &palette);

        // 轻量定时刷新，保证剪贴板 / 热键 / Toast 状态及时呈现
        let repaint_ms = if self.typing.is_typing() || self.recording_slot.is_some() {
            50
        } else {
            150
        };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));
    }
}

fn start_clipboard_watcher(initial: Option<String>) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("p2t-clipboard".into())
        .spawn(move || {
            let mut last = initial.unwrap_or_default();
            let mut cb = arboard::Clipboard::new().ok();
            loop {
                thread::sleep(Duration::from_millis(350));
                if cb.is_none() {
                    cb = arboard::Clipboard::new().ok();
                }
                if let Some(clipboard) = cb.as_mut() {
                    if let Ok(text) = clipboard.get_text() {
                        if !text.trim().is_empty() && text != last {
                            last = text.clone();
                            if tx.send(text).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        })
        .ok();
    rx
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("logo.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("app_logo", color_img, egui::TextureOptions::LINEAR))
}

fn keycap_badge(ui: &mut egui::Ui, p: &Palette, text: &str) {
    Frame::none()
        .fill(p.bg_chip)
        .stroke(Stroke::new(1.0_f32, p.border_strong))
        .rounding(Rounding::same(5.0))
        .inner_margin(Margin::symmetric(6.0, 2.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(10.0)
                    .color(p.text_primary),
            );
        });
}

fn small_action_resp(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    accent: Option<Color32>,
) -> egui::Response {
    let fg = accent.unwrap_or(p.text_secondary);
    let fill = match accent {
        Some(c) if c == p.accent => p.accent_soft,
        Some(c) if c == p.danger => p.danger_soft,
        _ => p.bg_chip,
    };
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(fg))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(7.0))
        .min_size(Vec2::new(46.0, 27.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn empty_state(ui: &mut egui::Ui, p: &Palette, title: &str, subtitle: &str) {
    ui.add_space(72.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 24.0, p.bg_chip);
        ui.painter()
            .circle_stroke(rect.center(), 24.0, Stroke::new(1.0_f32, p.border_strong));
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "...",
            egui::FontId::proportional(18.0),
            p.text_tertiary,
        );
        ui.add_space(12.0);
        ui.label(RichText::new(title).size(15.0).strong().color(p.text_secondary));
        ui.add_space(4.0);
        ui.label(RichText::new(subtitle).size(12.0).color(p.text_tertiary));
    });
}

fn settings_card(
    ui: &mut egui::Ui,
    p: &Palette,
    title: &str,
    subtitle: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    Frame::none()
        .fill(p.bg_card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(13.0))
        .inner_margin(Margin::same(18.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(14.5).strong().color(p.text_primary));
            ui.label(RichText::new(subtitle).size(11.5).color(p.text_tertiary));
            ui.add_space(14.0);
            add_contents(ui);
        });
}

fn page_header(
    ui: &mut egui::Ui,
    p: &Palette,
    title: &str,
    subtitle: &str,
    right_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(title)
                    .size(21.0)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(subtitle).size(12.0).color(p.text_tertiary));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), right_contents);
    });
    ui.add_space(6.0);
    let accent_line = ui.available_width().min(56.0);
    let rect = ui.allocate_space(Vec2::new(accent_line, 2.0)).1;
    ui.painter().rect_filled(rect, Rounding::same(1.0), p.accent);
}

fn primary_button(ui: &mut egui::Ui, p: &Palette, label: &str, min_size: Vec2) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(12.5)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(p.accent)
        .rounding(Rounding::same(8.0))
        .min_size(min_size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn ghost_button(ui: &mut egui::Ui, p: &Palette, label: &str, danger: bool) -> bool {
    let fg = if danger { p.danger } else { p.text_secondary };
    let fill = if danger {
        p.danger_soft
    } else {
        Color32::TRANSPARENT
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, p.border))
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(62.0, 30.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

/// 带图标与清除按钮的搜索输入框，返回是否点击了清除
fn search_field(ui: &mut egui::Ui, p: &Palette, text: &mut String, hint: &str) -> bool {
    let mut cleared = false;
    Frame::none()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(9.0))
        .inner_margin(Margin::symmetric(10.0, 5.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("⌕").size(15.0).color(p.text_tertiary));
                ui.add_space(4.0);
                let edit_width = (ui.available_width() - 26.0).max(60.0);
                ui.add(
                    TextEdit::singleline(text)
                        .hint_text(hint)
                        .frame(false)
                        .desired_width(edit_width),
                );
                if !text.is_empty() && ui.small_button("×").clicked() {
                    text.clear();
                    cleared = true;
                }
            });
        });
    cleared
}

fn filter_chip(ui: &mut egui::Ui, p: &Palette, label: &str, active: bool) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(11.5)
                .strong()
                .color(if active { Color32::WHITE } else { p.text_secondary }),
        )
        .fill(if active { p.accent } else { p.bg_chip })
        .stroke(Stroke::new(
            1.0_f32,
            if active { p.accent } else { p.border },
        ))
        .rounding(Rounding::same(14.0))
        .min_size(Vec2::new(54.0, 26.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}
