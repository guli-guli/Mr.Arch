//! Native macOS GPU Studio binary entry point for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Integration note: `mrarch-app` stays decoupled from `mrarch-kernel` and `mrarch-ai` via
//! `mrarch_core::{Tessellator, CommandExecutor}`. Once workspace integration merges PR #5/#6/#7,
//! the desktop composition root injects `DocumentTessellator` and `RhinoCommandExecutor` through
//! `StudioApp::new_with_backends`. Standalone runs use `DefaultTessellator` + `DefaultCommandExecutor`.

use mrarch_app::StudioApp;
use mrarch_core::Document;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);

    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Mr.Arch Studio · 岚·建筑设计")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 640.0]),
        depth_buffer: 24,
        multisampling: 4,
        ..Default::default()
    };

    eframe::run_native(
        "Mr.Arch Studio",
        native_options,
        Box::new(move |cc| {
            let mut app = StudioApp::new_headless(Document::new("Mr.Arch Studio"));
            app.attach_eframe_gl(cc);
            if let Some(path) = initial_file.as_deref() {
                app.open_initial_path(path);
            } else {
                let _ = app.submit_command("demo");
            }
            Ok(Box::new(app))
        }),
    )
}
