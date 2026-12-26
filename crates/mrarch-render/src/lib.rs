//! Real-time & publication 3D-to-2D ("三渲二") architectural NPR renderer for **Mr.Arch**.
//!
//! Features:
//! - Mandatory 64-pixel PNG alignment via `mrarch_core::AlignedDims::snap_to_64`
//! - Right-handed Z-up `f64` camera math with floating-origin camera-relative translation
//! - Section-plane clipping (`internal_contact` respected) + watertight `earcutr` Poché caps
//! - 4 signature architectural NPR styles (`TechnicalPen`, `InkWashAo`, `Blueprint`, `ClayStudio`)
//! - Dual publication outputs: 2× SSAA `render_png` & clean layered `render_svg`

pub mod camera;
pub mod raster;
pub mod section;
pub mod sheet;
pub mod style;
pub mod svg;
#[cfg(test)]
mod tests;

pub use camera::{
    clip_segment_near_plane_f32, clip_segment_near_plane_f64, clip_triangle_near_plane_f64,
    clip_triangle_near_plane_with_attr_f64, CameraFrame, CameraState, ContentViewport,
    ProjectedPoint,
};
pub use raster::{render_png, render_png_with_dims, CPlaneOrientation};
pub use section::{clip_bodies_for_render, ClippedEdge, ClippedScene, ClippedTriangle, PocheLoop};
pub use sheet::{
    render_quad_viewport_png, render_quad_viewport_png_with_dims, render_sheet_preview_png,
    render_sheet_preview_png_with_dims, QuadViewportOptions, SheetPreviewOptions,
    DEFAULT_SHEET_HEIGHT, DEFAULT_SHEET_WIDTH,
};
pub use style::StylePalette;
pub use svg::render_svg;

use mrarch_core::{CameraPreset, CoreError, NprStyle, SectionPlane, Vec3d};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default landscape publication resolution (64px-aligned).
pub const DEFAULT_LANDSCAPE_WIDTH: u32 = 1024;
pub const DEFAULT_LANDSCAPE_HEIGHT: u32 = 768;
/// Default square publication resolution (64px-aligned).
pub const DEFAULT_SQUARE_DIM: u32 = 768;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("Core geometry/dimension error: {0}")]
    Core(#[from] CoreError),
    #[error("PNG encoding error: {0}")]
    Encode(String),
}

/// Publication & preview render configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub style: NprStyle,
    pub camera: CameraPreset,
    /// Optional exact camera state (preserves orthographic `ortho_half_height`, `up_hint`,
    /// and explicit near/far planes when exporting directly from an interactive viewport).
    #[serde(default)]
    pub camera_state: Option<CameraState>,
    pub section: SectionPlane,
    pub show_grid: bool,
    pub show_shadows: bool,
    pub show_title_block: bool,
    pub title: String,
    /// Unit vector pointing FROM the scene TOWARD the sun.
    pub sun_direction: Vec3d,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: DEFAULT_LANDSCAPE_WIDTH,
            height: DEFAULT_LANDSCAPE_HEIGHT,
            style: NprStyle::TechnicalPen,
            camera: CameraPreset::IsometricNE,
            camera_state: None,
            section: SectionPlane::default(),
            show_grid: true,
            show_shadows: true,
            show_title_block: true,
            title: "Mr.Arch Study".into(),
            sun_direction: Vec3d::new(0.55, -0.45, 0.70).normalize(),
        }
    }
}

impl RenderOptions {
    pub fn square(style: NprStyle) -> Self {
        Self {
            width: DEFAULT_SQUARE_DIM,
            height: DEFAULT_SQUARE_DIM,
            style,
            ..Default::default()
        }
    }
}
