//! World-aligned architectural drawings, schedules and interchange.
pub use mrarch_core::*;
use serde::{Deserialize, Serialize};
mod dxf;
mod export;
pub mod pdf;
pub mod sheet;
pub use pdf::export_sheet_pdf;
pub use sheet::*;
mod schedule;
mod slice;
pub use dxf::export_dxf_r2000;
pub use export::*;
pub use schedule::*;
pub use slice::{slice_horizontal_plan, slice_vertical_section};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LineClass {
    Cut,
    Projection,
    Symbol,
    Annotation,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Polyline2D {
    pub points: Vec<Vec2d>,
    pub closed: bool,
    pub layer: String,
    pub class: LineClass,
    pub element_id: ElementId,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line2D {
    pub a: Vec2d,
    pub b: Vec2d,
    pub layer: String,
    pub class: LineClass,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Arc2D {
    pub center: Vec2d,
    pub radius: f64,
    pub start_deg: f64,
    pub end_deg: f64,
    pub layer: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Circle2D {
    pub center: Vec2d,
    pub radius: f64,
    pub layer: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Text2D {
    pub position: Vec2d,
    pub text: String,
    pub height: f64,
    pub rotation_deg: f64,
    pub layer: String,
}
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanDrawing2D {
    pub polylines: Vec<Polyline2D>,
    pub lines: Vec<Line2D>,
    pub arcs: Vec<Arc2D>,
    pub circles: Vec<Circle2D>,
    pub texts: Vec<Text2D>,
}
impl PlanDrawing2D {
    fn line(&mut self, a: Vec2d, b: Vec2d, layer: &str) {
        self.lines.push(Line2D {
            a,
            b,
            layer: layer.into(),
            class: if layer.starts_with("A-OPEN") {
                LineClass::Symbol
            } else {
                LineClass::Annotation
            },
        })
    }
    fn text(&mut self, position: Vec2d, text: String, height: f64, rotation_deg: f64, layer: &str) {
        self.texts.push(Text2D {
            position,
            text,
            height,
            rotation_deg,
            layer: layer.into(),
        })
    }
}

#[cfg(test)]
mod tests;
