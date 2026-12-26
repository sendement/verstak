//! verstak: a code editor for web development.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod actions;
mod app;
mod buffer;
mod compare;
mod dap;
mod django;
mod emmet;
mod files;
mod fonts;
mod git;
mod icons;
mod keys;
mod look;
mod lsp;
mod markdown;
mod menu;
mod notebook;
mod os;
mod proc;
mod syntax;
mod term;
mod themes;
#[cfg(test)]
mod ui_tests;
mod view;

/// The interface's language: Russian where the system's is.
pub fn t(ru: &'static str, en: &'static str) -> &'static str {
    static RU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *RU.get_or_init(os::russian) { ru } else { en }
}

fn main() -> eframe::Result {
    os::widen_path();
    let args = std::env::args_os().skip(1).map(std::path::PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Verstak").with_app_id("verstak").with_inner_size([1300.0, 850.0]).with_min_inner_size([500.0, 300.0]),
        // (With vsync a window hidden on Wayland hangs: see zapros.)
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: false, ..Default::default() },
        ..Default::default()
    };
    eframe::run_native("verstak", options, Box::new(|cc| {
        #[allow(unused_mut)]
        let mut a = app::App::new(&cc.egui_ctx, args);
        // (Without an owner Windows may put them behind the window.)
        #[cfg(windows)]
        {
            a.over = a.over.set_parent(cc);
        }
        Ok(Box::new(a))
    }))
}
