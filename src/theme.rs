use eframe::egui::{self, Color32, Margin, Rounding, Stroke, Vec2, Visuals};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg_canvas: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_card_selected: Color32,
    pub bg_input: Color32,
    pub bg_chip: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_tertiary: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub scrim: Color32,
    pub is_dark: bool,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(11, 14, 20),        // #0B0E14
            bg_sidebar: Color32::from_rgb(16, 20, 29),       // #10141D
            bg_card: Color32::from_rgb(22, 27, 38),          // #161B26
            bg_card_hover: Color32::from_rgb(29, 35, 50),    // #1D2332
            bg_card_selected: Color32::from_rgb(31, 39, 62), // #1F273E
            bg_input: Color32::from_rgb(15, 19, 28),         // #0F131C
            bg_chip: Color32::from_rgb(32, 39, 55),          // #202737
            border: Color32::from_rgb(34, 41, 57),           // #222939
            border_strong: Color32::from_rgb(53, 64, 88),    // #354058
            text_primary: Color32::from_rgb(241, 245, 249),  // #F1F5F9
            text_secondary: Color32::from_rgb(158, 172, 194),// #9EACC2
            text_tertiary: Color32::from_rgb(100, 116, 139), // #64748B
            accent: Color32::from_rgb(99, 102, 241),         // #6366F1
            accent_soft: Color32::from_rgba_unmultiplied(99, 102, 241, 36),
            success: Color32::from_rgb(16, 185, 129),        // #10B981
            warning: Color32::from_rgb(245, 158, 11),        // #F59E0B
            danger: Color32::from_rgb(244, 63, 94),          // #F43F5E
            danger_soft: Color32::from_rgba_unmultiplied(244, 63, 94, 28),
            scrim: Color32::from_rgba_unmultiplied(5, 8, 14, 150),
            is_dark: true,
        }
    }

    pub fn light() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(244, 246, 251),     // #F4F6FB
            bg_sidebar: Color32::from_rgb(255, 255, 255),    // #FFFFFF
            bg_card: Color32::from_rgb(255, 255, 255),       // #FFFFFF
            bg_card_hover: Color32::from_rgb(248, 250, 252), // #F8FAFC
            bg_card_selected: Color32::from_rgb(238, 242, 255), // #EEF2FF
            bg_input: Color32::from_rgb(248, 250, 252),      // #F8FAFC
            bg_chip: Color32::from_rgb(241, 245, 249),       // #F1F5F9
            border: Color32::from_rgb(226, 232, 240),        // #E2E8F0
            border_strong: Color32::from_rgb(203, 213, 225), // #CBD5E1
            text_primary: Color32::from_rgb(15, 23, 42),     // #0F172A
            text_secondary: Color32::from_rgb(71, 85, 105),  // #475569
            text_tertiary: Color32::from_rgb(100, 116, 139), // #64748B
            accent: Color32::from_rgb(79, 70, 229),          // #4F46E5
            accent_soft: Color32::from_rgba_unmultiplied(79, 70, 229, 24),
            success: Color32::from_rgb(5, 150, 105),         // #059669
            warning: Color32::from_rgb(217, 119, 6),         // #D97706
            danger: Color32::from_rgb(225, 29, 72),          // #E11D48
            danger_soft: Color32::from_rgba_unmultiplied(225, 29, 72, 22),
            scrim: Color32::from_rgba_unmultiplied(15, 23, 42, 90),
            is_dark: false,
        }
    }

    pub fn from_dark(is_dark: bool) -> Self {
        if is_dark {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

pub fn apply_visuals(ctx: &egui::Context, p: &Palette) {
    let mut visuals = if p.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.window_fill = p.bg_card;
    visuals.panel_fill = p.bg_canvas;
    visuals.faint_bg_color = p.bg_chip;
    visuals.extreme_bg_color = p.bg_input;
    visuals.window_rounding = Rounding::same(14.0);
    visuals.menu_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.rounding = Rounding::same(9.0);

    visuals.widgets.inactive.bg_fill = p.bg_chip;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    visuals.widgets.hovered.bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    visuals.widgets.active.bg_fill = p.accent_soft;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.rounding = Rounding::same(8.0);

    visuals.override_text_color = Some(p.text_primary);

    ctx.set_visuals(visuals);

    // 全局间距与滚动条美化
    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.window_margin = Margin::same(16.0);
        style.spacing.slider_width = 180.0;
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.spacing.scroll.bar_width = 5.0;
        style.spacing.scroll.floating_width = 5.0;
    });
}
