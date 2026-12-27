#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod fonts;
mod hotkey;
mod models;
mod platform;
mod store;
mod theme;
mod typing;

use eframe::egui;

use crate::models::APP_NAME;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("logo.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let _single_instance = platform::SingleInstanceGuard::acquire();
    if !_single_instance.is_primary {
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([920.0, 620.0])
        .with_min_inner_size([740.0, 480.0]);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(app::Paste2TypingApp::new(cc)))),
    )
}
