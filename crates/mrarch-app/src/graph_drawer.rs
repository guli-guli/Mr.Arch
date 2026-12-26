//! Collapsible bottom Node Graph (GH) Visual Canvas Drawer with parametric node cards,
//! typed ports, Bezier wires, interactive sliders, and a `Bake to BIM` hook.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use mrarch_core::{
    BakeEntry, BimElement, DeltaReport, Document, GraphPreviewSummary, Op, RoofKind, Vec2d,
    WallJustification,
};

/// Stable graph identifier stored in `Document::bake_manifest` for idempotent Studio GH baking.
pub const STUDIO_GH_GRAPH_ID: &str = "studio-gh-pavilion";

#[derive(Debug, Clone)]
pub struct GraphSlider {
    pub label: String,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub unit: String,
}

#[derive(Debug, Clone)]
pub struct GraphNodeCard {
    pub id: u64,
    pub title: String,
    pub category: String,
    pub pos: [f32; 2],
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub slider: Option<GraphSlider>,
}

#[derive(Debug, Clone, Copy)]
pub struct GraphWire {
    pub from_node: u64,
    pub from_port: usize,
    pub to_node: u64,
    pub to_port: usize,
}

/// Interactive Grasshopper-style visual graph drawer state.
#[derive(Debug, Clone)]
pub struct GraphCanvasState {
    pub graph_name: String,
    pub nodes: Vec<GraphNodeCard>,
    pub wires: Vec<GraphWire>,
    pub cached_nodes: usize,
    pub recomputed_nodes: usize,
    pub last_bake_message: Option<String>,
}

impl Default for GraphCanvasState {
    fn default() -> Self {
        Self::default_pavilion_graph()
    }
}

impl GraphCanvasState {
    pub fn default_pavilion_graph() -> Self {
        let nodes = vec![
            GraphNodeCard {
                id: 1,
                title: "Bay Width".into(),
                category: "Param".into(),
                pos: [24.0, 22.0],
                inputs: vec![],
                outputs: vec!["mm".into()],
                slider: Some(GraphSlider {
                    label: "Width".into(),
                    value: 6000.0,
                    min: 3000.0,
                    max: 12000.0,
                    unit: "mm".into(),
                }),
            },
            GraphNodeCard {
                id: 2,
                title: "Pavilion Depth".into(),
                category: "Param".into(),
                pos: [24.0, 118.0],
                inputs: vec![],
                outputs: vec!["mm".into()],
                slider: Some(GraphSlider {
                    label: "Depth".into(),
                    value: 4500.0,
                    min: 2400.0,
                    max: 9000.0,
                    unit: "mm".into(),
                }),
            },
            GraphNodeCard {
                id: 3,
                title: "Wall Height".into(),
                category: "Param".into(),
                pos: [24.0, 214.0],
                inputs: vec![],
                outputs: vec!["mm".into()],
                slider: Some(GraphSlider {
                    label: "Height".into(),
                    value: 3300.0,
                    min: 2400.0,
                    max: 6000.0,
                    unit: "mm".into(),
                }),
            },
            GraphNodeCard {
                id: 4,
                title: "Rect Envelope".into(),
                category: "Geometry".into(),
                pos: [260.0, 68.0],
                inputs: vec!["W".into(), "D".into(), "H".into()],
                outputs: vec!["Walls".into(), "Slab".into()],
                slider: None,
            },
            GraphNodeCard {
                id: 5,
                title: "Gable Roof".into(),
                category: "BIM".into(),
                pos: [500.0, 44.0],
                inputs: vec!["Footprint".into(), "Pitch".into()],
                outputs: vec!["Roof".into()],
                slider: Some(GraphSlider {
                    label: "Pitch".into(),
                    value: 22.0,
                    min: 5.0,
                    max: 45.0,
                    unit: "deg".into(),
                }),
            },
            GraphNodeCard {
                id: 6,
                title: "Bake BIM".into(),
                category: "Output".into(),
                pos: [740.0, 88.0],
                inputs: vec!["Walls".into(), "Slab".into(), "Roof".into()],
                outputs: vec![],
                slider: None,
            },
        ];

        let wires = vec![
            GraphWire {
                from_node: 1,
                from_port: 0,
                to_node: 4,
                to_port: 0,
            },
            GraphWire {
                from_node: 2,
                from_port: 0,
                to_node: 4,
                to_port: 1,
            },
            GraphWire {
                from_node: 3,
                from_port: 0,
                to_node: 4,
                to_port: 2,
            },
            GraphWire {
                from_node: 4,
                from_port: 0,
                to_node: 6,
                to_port: 0,
            },
            GraphWire {
                from_node: 4,
                from_port: 1,
                to_node: 6,
                to_port: 1,
            },
            GraphWire {
                from_node: 4,
                from_port: 1,
                to_node: 5,
                to_port: 0,
            },
            GraphWire {
                from_node: 5,
                from_port: 0,
                to_node: 6,
                to_port: 2,
            },
        ];

        Self {
            graph_name: "Courtyard Pavilion Parametrics".into(),
            nodes,
            wires,
            cached_nodes: 6,
            recomputed_nodes: 0,
            last_bake_message: None,
        }
    }

    pub fn summary(&self) -> GraphPreviewSummary {
        GraphPreviewSummary {
            graph_name: self.graph_name.clone(),
            node_count: self.nodes.len(),
            edge_count: self.wires.len(),
            cached_nodes: self.cached_nodes,
            recomputed_nodes: self.recomputed_nodes,
        }
    }

    pub fn slider_value(&self, node_id: u64, default: f64) -> f64 {
        self.nodes
            .iter()
            .find(|n| n.id == node_id)
            .and_then(|n| n.slider.as_ref())
            .map(|s| s.value)
            .unwrap_or(default)
    }

    /// Bakes the current parametric slider configuration into the active `Document` idempotently
    /// via `Document::bake_manifest`, reusing existing owned element IDs instead of duplicating them.
    pub fn bake_to_document(&mut self, doc: &mut Document) -> Result<String, String> {
        let (_, msg) = self.bake_to_document_with_report(doc)?;
        Ok(msg)
    }

    /// Idempotent manifest-aware bake returning both the `DeltaReport` and a status summary string.
    pub fn bake_to_document_with_report(
        &mut self,
        doc: &mut Document,
    ) -> Result<(DeltaReport, String), String> {
        let w = self.slider_value(1, 6000.0);
        let d = self.slider_value(2, 4500.0);
        let h = self.slider_value(3, 3300.0);
        let pitch = self.slider_value(5, 22.0);
        let thick = 240.0;

        let corners = [
            Vec2d::new(0.0, 0.0),
            Vec2d::new(w, 0.0),
            Vec2d::new(w, d),
            Vec2d::new(0.0, d),
        ];

        // Resolve or allocate stable element IDs for each `(node_id, output_slot)`.
        let mut resolve_slot = |node_id: u64, slot: usize| -> (u64, bool) {
            if let Some(existing_id) =
                doc.bake_manifest
                    .find_element(STUDIO_GH_GRAPH_ID, node_id, slot)
            {
                if doc.elements.contains_key(&existing_id) {
                    return (existing_id, true);
                }
            }
            (doc.alloc_element_id(), false)
        };

        let mut planned: Vec<(u64, usize, BimElement, bool)> = Vec::with_capacity(6);

        let (slab_id, slab_exists) = resolve_slot(4, 0);
        planned.push((
            4,
            0,
            BimElement::Slab {
                id: slab_id,
                name: "GH Pavilion Slab".into(),
                story_id: 1,
                layer: "Slabs".into(),
                outer_loop: corners.to_vec(),
                holes: Vec::new(),
                thickness_mm: 200.0,
                offset_mm: 0.0,
                material: "Concrete".into(),
            },
            slab_exists,
        ));

        for i in 0..4 {
            let slot = i + 1;
            let (wid, wall_exists) = resolve_slot(4, slot);
            planned.push((
                4,
                slot,
                BimElement::Wall {
                    id: wid,
                    name: format!("GH Wall {}", i + 1),
                    story_id: 1,
                    layer: "Walls".into(),
                    start: corners[i],
                    end: corners[(i + 1) % 4],
                    thickness_mm: thick,
                    height_mm: h,
                    base_offset_mm: 0.0,
                    justification: WallJustification::Center,
                    exterior_side_left: false,
                    material: "Concrete".into(),
                },
                wall_exists,
            ));
        }

        let (roof_id, roof_exists) = resolve_slot(5, 0);
        planned.push((
            5,
            0,
            BimElement::Roof {
                id: roof_id,
                name: "GH Gable Roof".into(),
                story_id: 1,
                layer: "Roofs".into(),
                footprint: corners.to_vec(),
                thickness_mm: 220.0,
                base_elevation_mm: h,
                roof_kind: RoofKind::Gable {
                    pitch_deg: pitch,
                    ridge_along_x: true,
                    overhang_mm: 450.0,
                },
                material: "Timber".into(),
            },
            roof_exists,
        ));

        let mut ops = Vec::new();
        let mut manifest_entries = Vec::with_capacity(planned.len());
        for (node_id, slot, element, existed) in planned {
            let eid = element.id();
            manifest_entries.push(BakeEntry {
                graph_id: STUDIO_GH_GRAPH_ID.to_string(),
                node_id,
                output_slot: slot,
                element_id: eid,
            });
            if existed {
                if doc.elements.get(&eid) != Some(&element) {
                    ops.push(Op::UpdateElement { element });
                }
            } else {
                ops.push(Op::AddElement { element });
            }
        }

        let report = if ops.is_empty() {
            doc.build_report(Vec::new(), Vec::new(), Vec::new())
        } else {
            let r = doc
                .apply_op(Op::Batch { ops })
                .map_err(|e| format!("GH bake failed: {e}"))?;
            for entry in manifest_entries {
                doc.bake_manifest.upsert(entry);
            }
            r
        };

        let msg = format!(
            "Baked pavilion ({w:.0}×{d:.0}×{h:.0} mm, {pitch:.0}°) → {}",
            report.summary
        );
        self.last_bake_message = Some(msg.clone());
        self.cached_nodes = self.nodes.len();
        self.recomputed_nodes = 0;
        Ok((report, msg))
    }

    /// Renders the collapsible visual node graph canvas inside an `egui::Ui`.
    /// Returns `true` if the user clicked `Bake to BIM`.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut bake_clicked = false;
        let summary = self.summary();

        ui.horizontal(|ui| {
            ui.strong(format!("GH · {}", self.graph_name));
            ui.separator();
            ui.label(format!(
                "{} nodes · {} wires · {} cached",
                summary.node_count, summary.edge_count, summary.cached_nodes
            ));
            if let Some(msg) = &self.last_bake_message {
                ui.separator();
                ui.colored_label(Color32::from_rgb(76, 154, 114), msg);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Bake to BIM").clicked() {
                    bake_clicked = true;
                }
            });
        });

        ui.separator();

        // Compact interactive parameter strip + visual Bezier node canvas
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for node in &mut self.nodes {
                if let Some(slider) = &mut node.slider {
                    ui.label(format!("{}:", slider.label));
                    let resp = ui.add(
                        egui::Slider::new(&mut slider.value, slider.min..=slider.max)
                            .suffix(format!(" {}", slider.unit)),
                    );
                    if resp.changed() {
                        changed = true;
                    }
                }
            }
        });
        if changed {
            self.recomputed_nodes = 3;
            self.cached_nodes = self.nodes.len().saturating_sub(3);
        }

        let desired = Vec2::new(ui.available_width().max(320.0), 175.0);
        let (rect, _resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
        let painter = ui.painter_at(rect);

        // Blueprint-inspired subtle grid canvas
        painter.rect_filled(rect, 4.0, Color32::from_rgb(24, 26, 30));
        let grid_col = Color32::from_rgb(36, 40, 46);
        let mut gx = rect.left();
        while gx < rect.right() {
            painter.line_segment(
                [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
                Stroke::new(1.0_f32, grid_col),
            );
            gx += 28.0;
        }
        let mut gy = rect.top();
        while gy < rect.bottom() {
            painter.line_segment(
                [Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)],
                Stroke::new(1.0_f32, grid_col),
            );
            gy += 28.0;
        }

        let card_w = 152.0_f32;
        let card_h = 54.0_f32;
        let scale_y = 0.56_f32;
        let origin = rect.min + Vec2::new(12.0, 8.0);

        let node_rect = |node: &GraphNodeCard| -> Rect {
            let tl = origin + Vec2::new(node.pos[0] * 0.9, node.pos[1] * scale_y);
            Rect::from_min_size(tl, Vec2::new(card_w, card_h))
        };

        // Draw Bezier wires
        for wire in &self.wires {
            let Some(src) = self.nodes.iter().find(|n| n.id == wire.from_node) else {
                continue;
            };
            let Some(dst) = self.nodes.iter().find(|n| n.id == wire.to_node) else {
                continue;
            };
            let sr = node_rect(src);
            let dr = node_rect(dst);
            let sy = sr.top() + 22.0 + (wire.from_port as f32) * 12.0;
            let dy = dr.top() + 22.0 + (wire.to_port as f32) * 12.0;
            let p0 = Pos2::new(sr.right(), sy.min(sr.bottom() - 6.0));
            let p3 = Pos2::new(dr.left(), dy.min(dr.bottom() - 6.0));
            let dx = ((p3.x - p0.x).abs() * 0.45).max(28.0);
            let p1 = Pos2::new(p0.x + dx, p0.y);
            let p2 = Pos2::new(p3.x - dx, p3.y);

            let bezier = egui::epaint::CubicBezierShape::from_points_stroke(
                [p0, p1, p2, p3],
                false,
                Color32::TRANSPARENT,
                Stroke::new(1.8_f32, Color32::from_rgb(102, 199, 244)),
            );
            painter.add(bezier);
        }

        // Draw node cards & typed port dots
        for node in &self.nodes {
            let r = node_rect(node);
            let header_col = match node.category.as_str() {
                "Param" => Color32::from_rgb(54, 88, 122),
                "Geometry" => Color32::from_rgb(66, 98, 78),
                "BIM" => Color32::from_rgb(122, 86, 54),
                _ => Color32::from_rgb(112, 66, 92),
            };
            painter.rect_filled(r, 5.0, Color32::from_rgb(38, 41, 48));
            painter.rect_stroke(
                r,
                5.0,
                Stroke::new(1.0_f32, Color32::from_rgb(76, 82, 92)),
                egui::StrokeKind::Inside,
            );
            let hdr = Rect::from_min_size(r.min, Vec2::new(r.width(), 18.0));
            painter.rect_filled(hdr, 5.0, header_col);
            painter.text(
                hdr.left_center() + Vec2::new(6.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &node.title,
                egui::FontId::proportional(11.0),
                Color32::from_rgb(242, 245, 248),
            );

            if let Some(s) = &node.slider {
                painter.text(
                    r.center() + Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{:.0} {}", s.value, s.unit),
                    egui::FontId::monospace(11.0),
                    Color32::from_rgb(220, 226, 232),
                );
            } else {
                painter.text(
                    r.center() + Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_CENTER,
                    &node.category,
                    egui::FontId::monospace(10.0),
                    Color32::from_rgb(168, 176, 186),
                );
            }

            for (i, _) in node.inputs.iter().enumerate() {
                let py = (r.top() + 22.0 + (i as f32) * 12.0).min(r.bottom() - 6.0);
                painter.circle_filled(
                    Pos2::new(r.left(), py),
                    3.5,
                    Color32::from_rgb(255, 209, 102),
                );
            }
            for (i, _) in node.outputs.iter().enumerate() {
                let py = (r.top() + 22.0 + (i as f32) * 12.0).min(r.bottom() - 6.0);
                painter.circle_filled(
                    Pos2::new(r.right(), py),
                    3.5,
                    Color32::from_rgb(102, 199, 244),
                );
            }
        }

        bake_clicked
    }
}
