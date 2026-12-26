//! Native macOS GPU Studio binary entry point for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Composes the full `mrarch-kernel` (`DocumentTessellator`), `mrarch-graph`
//! (`preset_courtyard_pavilion_graph`), and `mrarch-ai` (`RhinoCommandExecutor` +
//! bilingual ZH/EN voice engine) into `StudioApp`.

use mrarch_ai::{parse_and_execute_voice, RhinoCommandExecutor};
use mrarch_app::StudioApp;
use mrarch_core::{CommandExecutor, DeltaReport, Document};
use mrarch_graph::preset_courtyard_pavilion_graph;
use mrarch_kernel::DocumentTessellator;
use std::path::PathBuf;

/// Unified command executor routing Rhino/CAD aliases first, falling back to
/// bilingual ZH/EN voice intents for natural-language utterances.
struct HybridCommandExecutor {
    rhino: RhinoCommandExecutor,
}

impl HybridCommandExecutor {
    fn new() -> Self {
        Self {
            rhino: RhinoCommandExecutor::new(),
        }
    }
}

impl CommandExecutor for HybridCommandExecutor {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("Empty command".into());
        }
        // Route utterances containing CJK characters directly to the bilingual voice engine
        if trimmed
            .chars()
            .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
        {
            let res = parse_and_execute_voice(doc, trimmed);
            if let Some(report) = res.delta_report {
                return Ok(report);
            }
            return Err(res
                .clarification_question
                .unwrap_or_else(|| format!("Unrecognized voice intent: {trimmed}")));
        }
        match self.rhino.execute_text(doc, trimmed) {
            Ok(report) => Ok(report),
            Err(rhino_err) => {
                let res = parse_and_execute_voice(doc, trimmed);
                if let Some(report) = res.delta_report {
                    Ok(report)
                } else {
                    Err(rhino_err)
                }
            }
        }
    }
}

fn build_default_pavilion_doc() -> Document {
    let mut doc = Document::new("Mist Courtyard Pavilion · 云栖庭院茶亭");
    let graph = preset_courtyard_pavilion_graph();
    let _ = graph.bake_to_document(&mut doc);
    doc
}

fn main() -> eframe::Result<()> {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);
    let smoke_test = std::env::args().any(|a| a == "--smoke-check");
    if smoke_test {
        let doc = build_default_pavilion_doc();
        println!(
            "Mr.Arch Studio OK: {} elements, GFA {:.2} m²",
            doc.elements.len(),
            doc.gross_floor_area_m2()
        );
        return Ok(());
    }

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
            let doc = if initial_file.is_some() {
                Document::new("Mr.Arch Studio")
            } else {
                build_default_pavilion_doc()
            };
            let mut app = StudioApp::new_with_backends(
                doc,
                Box::new(DocumentTessellator),
                Box::new(HybridCommandExecutor::new()),
            );
            app.attach_eframe_gl(cc);
            if let Some(path) = initial_file.as_deref() {
                app.open_initial_path(path);
            }
            Ok(Box::new(app))
        }),
    )
}
