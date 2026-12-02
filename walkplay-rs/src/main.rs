#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod device;
mod diag;
mod presets;
#[allow(dead_code)]
mod protocol;

/// Show an error box (the release build has no console to print to).
pub fn fatal(msg: &str) {
    let _ = rfd::MessageDialog::new()
        .set_title("WalkPlay EQ")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

fn main() {
    diag::init();
    let icon = egui::IconData {
        rgba: include_bytes!("../assets/icon64.rgba").to_vec(),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("WalkPlay EQ")
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([900.0, 620.0])
            .with_icon(icon),
        ..Default::default()
    };
    diag::log("creating window");
    let res = eframe::run_native(
        "WalkPlay EQ",
        options,
        Box::new(|cc| {
            diag::log("window created, starting app");
            Ok(Box::new(app::WalkPlayApp::new(cc)))
        }),
    );
    match res {
        Ok(()) => diag::log("exited normally"),
        Err(e) => {
            diag::log(&format!("startup failed: {e}"));
            fatal(&format!(
                "WalkPlay EQ could not start:\n\n{e}\n\nIf this mentions OpenGL, update your graphics driver.\nLog: {}",
                diag::path().display()
            ));
        }
    }
}
