//! Multi-viewport Rhino 4-View composite PNG (`render_quad_viewport_png`) and
//! publication-grade A3 Construction Drawing Sheet PNG (`render_sheet_preview_png`).

use crate::camera::{CameraFrame, CameraState, ContentViewport};
use crate::raster::{
    bitmap_text_width, draw_bitmap_text, draw_bitmap_text_scaled, format_bitmap_label,
    pick_nice_scale_bar, render_pane_rgba, CPlaneOrientation, PaneRenderConfig,
};
use crate::style::StylePalette;
use crate::{RenderError, DEFAULT_LANDSCAPE_HEIGHT, DEFAULT_LANDSCAPE_WIDTH};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
use mrarch_core::{
    AlignedDims, BBox3d, BimElement, BodyMesh, CameraPreset, Document, NprStyle, SectionPlane,
    Vec2d, Vec3d,
};
use serde::{Deserialize, Serialize};

/// Default A3 landscape construction sheet width (`24 × 64 = 1536`).
pub const DEFAULT_SHEET_WIDTH: u32 = 1536;
/// Default A3 landscape construction sheet height (`17 × 64 = 1088`).
pub const DEFAULT_SHEET_HEIGHT: u32 = 1088;

/// Options for Rhino-style 4-Viewport composite PNG (`Top` | `Perspective` / `Front` | `Right`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuadViewportOptions {
    pub width: u32,
    pub height: u32,
    pub style: NprStyle,
    pub section: SectionPlane,
    pub show_grid: bool,
    pub show_axes: bool,
    pub show_shadows: bool,
    pub title: String,
    pub sun_direction: Vec3d,
}

impl Default for QuadViewportOptions {
    fn default() -> Self {
        Self {
            width: DEFAULT_LANDSCAPE_WIDTH,
            height: DEFAULT_LANDSCAPE_HEIGHT,
            style: NprStyle::TechnicalPen,
            section: SectionPlane::default(),
            show_grid: true,
            show_axes: true,
            show_shadows: true,
            title: "Mr.Arch 4-Viewport".into(),
            sun_direction: Vec3d::new(0.55, -0.45, 0.70).normalize(),
        }
    }
}

/// Options for the one-stop A3 architectural construction drawing sheet PNG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetPreviewOptions {
    pub width: u32,
    pub height: u32,
    pub sheet_number: String,
    pub sheet_title: String,
    pub scale_label: String,
    pub plan_cut_z_mm: f64,
    pub section_cut_y_mm: f64,
    pub sun_direction: Vec3d,
}

impl Default for SheetPreviewOptions {
    fn default() -> Self {
        Self {
            width: DEFAULT_SHEET_WIDTH,
            height: DEFAULT_SHEET_HEIGHT,
            sheet_number: "A-101".into(),
            sheet_title: "ARCHITECTURAL CONSTRUCTION SHEET".into(),
            scale_label: "1:100".into(),
            plan_cut_z_mm: 1500.0,
            section_cut_y_mm: 3600.0,
            sun_direction: Vec3d::new(0.55, -0.45, 0.70).normalize(),
        }
    }
}

/// Renders a crisp 64px-aligned Rhino 4-Viewport composite PNG (`Top`, `Perspective`, `Front`, `Right`)
/// with thin splitter lines, viewport badges, CPlane major/minor grids, Red `+X` / Green `+Y` world
/// axes, and subtle NURBS `Isocurve` curves.
pub fn render_quad_viewport_png(
    bodies: &[BodyMesh],
    opts: &QuadViewportOptions,
) -> Result<Vec<u8>, RenderError> {
    let (_, bytes) = render_quad_viewport_png_with_dims(bodies, opts)?;
    Ok(bytes)
}

/// Renders a Rhino 4-Viewport composite PNG and returns its enforced `AlignedDims`.
pub fn render_quad_viewport_png_with_dims(
    bodies: &[BodyMesh],
    opts: &QuadViewportOptions,
) -> Result<(AlignedDims, Vec<u8>), RenderError> {
    let dims = AlignedDims::snap_to_64(opts.width, opts.height)?;
    let palette = StylePalette::for_style(opts.style);

    let mut canvas = RgbaImage::from_pixel(
        dims.canvas_w,
        dims.canvas_h,
        Rgba([
            palette.background[0],
            palette.background[1],
            palette.background[2],
            255,
        ]),
    );

    let header_h = if !opts.title.trim().is_empty() && dims.content_h >= 96 {
        20u32.min(dims.content_h / 6)
    } else {
        0
    };
    let panes_y = dims.content_y + header_h;
    let panes_h = dims.content_h.saturating_sub(header_h).max(2);

    let left_w = (dims.content_w / 2).max(1);
    let right_w = dims.content_w.saturating_sub(left_w).max(1);
    let top_h = (panes_h / 2).max(1);
    let bot_h = panes_h.saturating_sub(top_h).max(1);

    struct QuadPaneSpec {
        badge: &'static str,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        preset: CameraPreset,
        cplane: CPlaneOrientation,
        shadows: bool,
    }

    let panes = [
        QuadPaneSpec {
            badge: "TOP",
            x: dims.content_x,
            y: panes_y,
            w: left_w,
            h: top_h,
            preset: CameraPreset::TopPlan,
            cplane: CPlaneOrientation::WorldXY,
            shadows: false,
        },
        QuadPaneSpec {
            badge: "PERSPECTIVE",
            x: dims.content_x + left_w,
            y: panes_y,
            w: right_w,
            h: top_h,
            preset: CameraPreset::SectionPerspective,
            cplane: CPlaneOrientation::WorldXY,
            shadows: opts.show_shadows,
        },
        QuadPaneSpec {
            badge: "FRONT",
            x: dims.content_x,
            y: panes_y + top_h,
            w: left_w,
            h: bot_h,
            preset: CameraPreset::SouthElevation,
            cplane: CPlaneOrientation::FrontXZ,
            shadows: false,
        },
        QuadPaneSpec {
            badge: "RIGHT",
            x: dims.content_x + left_w,
            y: panes_y + top_h,
            w: right_w,
            h: bot_h,
            preset: CameraPreset::EastElevation,
            cplane: CPlaneOrientation::RightYZ,
            shadows: false,
        },
    ];

    for pane in panes {
        let cfg = PaneRenderConfig {
            width: pane.w,
            height: pane.h,
            style: opts.style,
            camera: pane.preset,
            camera_state: None,
            section: opts.section,
            show_grid: opts.show_grid,
            show_axes: opts.show_axes,
            show_shadows: pane.shadows,
            cplane: pane.cplane,
            sun_direction: opts.sun_direction,
            background_override: None,
        };
        let (pane_img, _, _) = render_pane_rgba(bodies, &cfg);
        blit_image(&mut canvas, &pane_img, pane.x, pane.y);
        draw_viewport_badge(
            &mut canvas,
            pane.x,
            pane.y,
            pane.w,
            pane.h,
            pane.badge,
            &palette,
        );
    }

    // Subtle non-overlapping top header bar when `QuadViewportOptions::title` is non-empty
    if header_h > 0 {
        let hdr_bg = Rgba([
            palette.title_bg_rgb[0],
            palette.title_bg_rgb[1],
            palette.title_bg_rgb[2],
            255,
        ]);
        let hdr_fg = Rgba([
            palette.title_fg_rgb[0],
            palette.title_fg_rgb[1],
            palette.title_fg_rgb[2],
            255,
        ]);
        fill_rect(
            &mut canvas,
            dims.content_x,
            dims.content_y,
            dims.content_w,
            header_h,
            hdr_bg,
        );
        let title_txt = format!(
            "{}  |  {}",
            format_bitmap_label(&opts.title, "4-VIEWPORT"),
            opts.style.label().to_ascii_uppercase()
        );
        draw_bitmap_text(
            &mut canvas,
            dims.content_x + 8,
            dims.content_y + (header_h.saturating_sub(7)) / 2,
            &title_txt,
            hdr_fg,
            dims.content_x + dims.content_w.saturating_sub(6),
        );
    }

    // Crisp splitter dividers & outer frame
    let splitter = Rgba([
        palette.title_rule_rgb[0],
        palette.title_rule_rgb[1],
        palette.title_rule_rgb[2],
        255,
    ]);
    let split_x = dims.content_x + left_w;
    let split_y = panes_y + top_h;
    if header_h > 0 {
        fill_rect(
            &mut canvas,
            dims.content_x,
            panes_y.saturating_sub(1),
            dims.content_w,
            1,
            splitter,
        );
    }
    fill_rect(
        &mut canvas,
        split_x.saturating_sub(1),
        panes_y,
        2,
        panes_h,
        splitter,
    );
    fill_rect(
        &mut canvas,
        dims.content_x,
        split_y.saturating_sub(1),
        dims.content_w,
        2,
        splitter,
    );
    stroke_rect(
        &mut canvas,
        dims.content_x,
        dims.content_y,
        dims.content_w,
        dims.content_h,
        1,
        splitter,
    );

    encode_rgba_png(&canvas).map(|bytes| (dims, bytes))
}

/// Non-overlapping rectangle (`x, y, w, h`) inside a rendered sheet canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SheetRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl SheetRect {
    pub(crate) fn right(self) -> u32 {
        self.x + self.w
    }

    pub(crate) fn bottom(self) -> u32 {
        self.y + self.h
    }

    #[cfg(test)]
    pub(crate) fn contains_rect(self, inner: SheetRect) -> bool {
        inner.x >= self.x
            && inner.y >= self.y
            && inner.right() <= self.right()
            && inner.bottom() <= self.bottom()
    }

    #[cfg(test)]
    pub(crate) fn intersects(self, other: SheetRect) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// Complete bounded layout of an architectural drawing sheet (standard right-side title block
/// or compact bottom title strip for small custom sheet sizes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SheetLayout {
    pub content: SheetRect,
    pub outer: SheetRect,
    pub inner: SheetRect,
    pub draw_area: SheetRect,
    pub title_block: SheetRect,
    pub compact_title_block: bool,
    pub cells: [SheetRect; 4],
    pub hdr_h: u32,
}

pub(crate) fn compute_sheet_layout(dims: AlignedDims) -> SheetLayout {
    let content = SheetRect {
        x: dims.content_x,
        y: dims.content_y,
        w: dims.content_w,
        h: dims.content_h,
    };

    let min_dim = dims.content_w.min(dims.content_h);
    let margin = (min_dim / 56)
        .clamp(2, 20)
        .min(dims.content_w / 12)
        .min(dims.content_h / 12);
    let outer = SheetRect {
        x: dims.content_x + margin,
        y: dims.content_y + margin,
        w: dims.content_w.saturating_sub(margin * 2).max(1),
        h: dims.content_h.saturating_sub(margin * 2).max(1),
    };

    let inner_inset = if outer.w >= 48 && outer.h >= 48 {
        5u32
    } else if outer.w >= 12 && outer.h >= 12 {
        2u32
    } else {
        0u32
    };
    let inner = SheetRect {
        x: outer.x + inner_inset,
        y: outer.y + inner_inset,
        w: outer.w.saturating_sub(inner_inset * 2).max(1),
        h: outer.h.saturating_sub(inner_inset * 2).max(1),
    };

    let (draw_area, title_block, compact_title_block) = if inner.w >= 320 && inner.h >= 160 {
        let tb_gap = 8u32;
        let max_tb = (inner.w / 3).max(1);
        let tb_w = ((inner.w as f64 * 0.172).round() as u32)
            .clamp(112, 252)
            .min(max_tb);
        let draw_w = inner.w.saturating_sub(tb_w + tb_gap).max(1);
        let tb_x = inner.x + draw_w + tb_gap;
        let tb_w_clamped = inner.right().saturating_sub(tb_x);
        (
            SheetRect {
                x: inner.x,
                y: inner.y,
                w: draw_w,
                h: inner.h,
            },
            SheetRect {
                x: tb_x,
                y: inner.y + 1,
                w: tb_w_clamped.saturating_sub(1).max(1),
                h: inner.h.saturating_sub(2).max(1),
            },
            false,
        )
    } else {
        // Compact bottom title strip strictly inside inner border for small sizes (e.g. 64×64, 220×180)
        let tb_h = if inner.h >= 24 {
            (inner.h / 4).clamp(11, 26).min(inner.h.saturating_sub(12))
        } else {
            (inner.h / 3).max(1)
        };
        let sep = if inner.h >= 20 { 2u32 } else { 1u32 };
        let draw_h = inner.h.saturating_sub(tb_h + sep).max(1);
        let tb_y = (inner.y + draw_h + sep).min(inner.bottom());
        let tb_h_clamped = inner.bottom().saturating_sub(tb_y);
        (
            SheetRect {
                x: inner.x,
                y: inner.y,
                w: inner.w,
                h: draw_h,
            },
            SheetRect {
                x: inner.x + 1,
                y: tb_y,
                w: inner.w.saturating_sub(2).max(1),
                h: tb_h_clamped.saturating_sub(1).max(1),
            },
            true,
        )
    };

    let pad = (draw_area.w.min(draw_area.h) / 30).clamp(1, 10);
    let gap = (draw_area.w.min(draw_area.h) / 30).clamp(1, 10);
    let grid_x = draw_area.x + pad.min(draw_area.w / 4);
    let grid_y = draw_area.y + pad.min(draw_area.h / 4);
    let grid_w = draw_area
        .right()
        .saturating_sub(grid_x)
        .saturating_sub(pad.min(draw_area.w / 4))
        .max(2);
    let grid_h = draw_area
        .bottom()
        .saturating_sub(grid_y)
        .saturating_sub(pad.min(draw_area.h / 4))
        .max(2);
    let eff_gap_x = gap.min(grid_w.saturating_sub(2));
    let eff_gap_y = gap.min(grid_h.saturating_sub(2));
    let cell_w = (grid_w.saturating_sub(eff_gap_x) / 2).max(1);
    let cell_h = (grid_h.saturating_sub(eff_gap_y) / 2).max(1);
    let hdr_h = if cell_h >= 40 {
        24u32.min(cell_h / 5).max(12)
    } else {
        0
    };

    let cells = [
        SheetRect {
            x: grid_x,
            y: grid_y,
            w: cell_w,
            h: cell_h,
        },
        SheetRect {
            x: grid_x + cell_w + eff_gap_x,
            y: grid_y,
            w: cell_w,
            h: cell_h,
        },
        SheetRect {
            x: grid_x,
            y: grid_y + cell_h + eff_gap_y,
            w: cell_w,
            h: cell_h,
        },
        SheetRect {
            x: grid_x + cell_w + eff_gap_x,
            y: grid_y + cell_h + eff_gap_y,
            w: cell_w,
            h: cell_h,
        },
    ];

    SheetLayout {
        content,
        outer,
        inner,
        draw_area,
        title_block,
        compact_title_block,
        cells,
        hdr_h,
    }
}

/// Renders a one-stop archival A3 construction drawing sheet PNG (`default 1536×1088`, always
/// 64px-aligned via `AlignedDims::snap_to_64`) featuring 4 coordinated architectural viewports
/// (`01 Floor Plan`, `02 Section A-A`, `03 South Elevation`, `04 3D Axonometric`), auto-drawn
/// structural grid bubbles & dimension chains, section level markers, and a full architectural
/// title block with North arrow, graphic scale bar, and BIM quantities.
pub fn render_sheet_preview_png(
    doc: &Document,
    bodies: &[BodyMesh],
    opts: &SheetPreviewOptions,
) -> Result<Vec<u8>, RenderError> {
    let (_, bytes) = render_sheet_preview_png_with_dims(doc, bodies, opts)?;
    Ok(bytes)
}

/// Renders an A3 architectural sheet PNG and returns its enforced `AlignedDims`.
pub fn render_sheet_preview_png_with_dims(
    doc: &Document,
    bodies: &[BodyMesh],
    opts: &SheetPreviewOptions,
) -> Result<(AlignedDims, Vec<u8>), RenderError> {
    let dims = AlignedDims::snap_to_64(opts.width, opts.height)?;

    let paper_bg: [u8; 3] = [0xFA, 0xF9, 0xF5];
    let paper_rgba = Rgba([paper_bg[0], paper_bg[1], paper_bg[2], 255]);
    let ink_dark = Rgba([0x1C, 0x1E, 0x22, 255]);
    let ink_mid = Rgba([0x3A, 0x3F, 0x47, 255]);
    let ink_muted = Rgba([0x6E, 0x73, 0x7B, 255]);
    let grid_col = Rgba([0xA8, 0xAE, 0xB6, 255]);
    let header_bg = Rgba([0x24, 0x27, 0x2C, 255]);
    let header_fg = Rgba([0xF5, 0xF4, 0xEE, 255]);
    let accent_col = Rgba([0x2B, 0x5B, 0x84, 255]);
    let title_panel_bg = Rgba([0xF4, 0xF2, 0xEC, 255]);

    let mut canvas = RgbaImage::from_pixel(dims.canvas_w, dims.canvas_h, paper_rgba);

    // Compute overall scene bounding box for smart section cut placement & annotations
    let scene_bbox = compute_bodies_bbox(bodies).or_else(|| doc.estimate_scene_bbox());
    let plan_cut_z = resolve_plan_cut_z(opts.plan_cut_z_mm, scene_bbox);
    let section_cut_y = resolve_section_cut_y(opts.section_cut_y_mm, scene_bbox);

    // Bounded double archival sheet border + title block strictly inside AlignedDims content area
    let layout = compute_sheet_layout(dims);
    let border_t = if layout.outer.w >= 120 && layout.outer.h >= 120 {
        2
    } else {
        1
    };
    stroke_rect(
        &mut canvas,
        layout.outer.x,
        layout.outer.y,
        layout.outer.w,
        layout.outer.h,
        border_t,
        ink_dark,
    );
    if layout.inner.w < layout.outer.w && layout.inner.h < layout.outer.h {
        stroke_rect(
            &mut canvas,
            layout.inner.x,
            layout.inner.y,
            layout.inner.w,
            layout.inner.h,
            1,
            ink_mid,
        );
    }

    let tb = layout.title_block;
    if layout.compact_title_block {
        fill_rect(
            &mut canvas,
            layout.inner.x,
            tb.y.saturating_sub(1),
            layout.inner.w,
            1,
            ink_dark,
        );
    } else {
        fill_rect(
            &mut canvas,
            tb.x.saturating_sub(2),
            layout.inner.y,
            2,
            layout.inner.h,
            ink_dark,
        );
    }
    fill_rect(&mut canvas, tb.x, tb.y, tb.w, tb.h, title_panel_bg);

    let hdr_h = layout.hdr_h;
    let cells = [
        (
            layout.cells[0].x,
            layout.cells[0].y,
            layout.cells[0].w,
            layout.cells[0].h,
        ),
        (
            layout.cells[1].x,
            layout.cells[1].y,
            layout.cells[1].w,
            layout.cells[1].h,
        ),
        (
            layout.cells[2].x,
            layout.cells[2].y,
            layout.cells[2].w,
            layout.cells[2].h,
        ),
        (
            layout.cells[3].x,
            layout.cells[3].y,
            layout.cells[3].w,
            layout.cells[3].h,
        ),
    ];

    // --- 01 · FLOOR PLAN +1.500M ---
    let (c0x, c0y, c0w, c0h) = cells[0];
    let p0_w = c0w.saturating_sub(2).max(1);
    let p0_h = c0h.saturating_sub(hdr_h + 2).max(1);
    let plan_section = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 0.0, plan_cut_z),
        normal: Vec3d::Z,
        poche_rgb: [34, 36, 40],
    };
    let mut plan_cam = CameraState::from_preset(
        CameraPreset::TopPlan,
        scene_bbox,
        f64::from(p0_w) / f64::from(p0_h),
    );
    if let Some(bb) = scene_bbox {
        plan_cam.fit_to_bbox(bb, f64::from(p0_w) / f64::from(p0_h), 1.56);
    }
    let (mut plan_img, plan_frame, _) = render_pane_rgba(
        bodies,
        &PaneRenderConfig {
            width: p0_w,
            height: p0_h,
            style: NprStyle::TechnicalPen,
            camera: CameraPreset::TopPlan,
            camera_state: Some(plan_cam),
            section: plan_section,
            show_grid: false,
            show_axes: false,
            show_shadows: true,
            cplane: CPlaneOrientation::WorldXY,
            sun_direction: opts.sun_direction,
            background_override: Some(paper_bg),
        },
    );
    draw_plan_structural_grids_and_dims(
        &mut plan_img,
        doc,
        scene_bbox,
        &plan_frame,
        grid_col,
        ink_dark,
        ink_mid,
        paper_rgba,
    );
    blit_image(&mut canvas, &plan_img, c0x + 1, c0y + hdr_h + 1);
    let plan_title = format!("01 · FLOOR PLAN {:+.3}M", plan_cut_z / 1000.0);
    draw_sheet_viewport_frame(
        &mut canvas,
        c0x,
        c0y,
        c0w,
        c0h,
        hdr_h,
        &plan_title,
        header_bg,
        header_fg,
        ink_mid,
    );

    // --- 02 · SECTION A-A ---
    let (c1x, c1y, c1w, c1h) = cells[1];
    let p1_w = c1w.saturating_sub(2).max(1);
    let p1_h = c1h.saturating_sub(hdr_h + 2).max(1);
    let sec_plane = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, section_cut_y, 0.0),
        normal: Vec3d::NEG_Y,
        poche_rgb: [34, 36, 40],
    };
    let mut sec_cam = CameraState::from_preset(
        CameraPreset::SouthElevation,
        scene_bbox,
        f64::from(p1_w) / f64::from(p1_h),
    );
    if let Some(bb) = scene_bbox {
        sec_cam.fit_to_bbox(bb, f64::from(p1_w) / f64::from(p1_h), 1.42);
    }
    let (mut sec_img, sec_frame, sec_scene) = render_pane_rgba(
        bodies,
        &PaneRenderConfig {
            width: p1_w,
            height: p1_h,
            style: NprStyle::TechnicalPen,
            camera: CameraPreset::SouthElevation,
            camera_state: Some(sec_cam),
            section: sec_plane,
            show_grid: false,
            show_axes: false,
            show_shadows: false,
            cplane: CPlaneOrientation::FrontXZ,
            sun_direction: opts.sun_direction,
            background_override: Some(paper_bg),
        },
    );
    draw_section_level_markers(
        &mut sec_img,
        doc,
        scene_bbox.or(sec_scene.bbox),
        &sec_frame,
        grid_col,
        ink_dark,
        accent_col,
    );
    blit_image(&mut canvas, &sec_img, c1x + 1, c1y + hdr_h + 1);
    draw_sheet_viewport_frame(
        &mut canvas,
        c1x,
        c1y,
        c1w,
        c1h,
        hdr_h,
        "02 · SECTION A-A",
        header_bg,
        header_fg,
        ink_mid,
    );

    // --- 03 · SOUTH ELEVATION (unclipped) ---
    let (c2x, c2y, c2w, c2h) = cells[2];
    let p2_w = c2w.saturating_sub(2).max(1);
    let p2_h = c2h.saturating_sub(hdr_h + 2).max(1);
    let (mut elev_img, elev_frame, elev_scene) = render_pane_rgba(
        bodies,
        &PaneRenderConfig {
            width: p2_w,
            height: p2_h,
            style: NprStyle::TechnicalPen,
            camera: CameraPreset::SouthElevation,
            camera_state: None,
            section: SectionPlane::default(),
            show_grid: false,
            show_axes: false,
            show_shadows: true,
            cplane: CPlaneOrientation::FrontXZ,
            sun_direction: opts.sun_direction,
            background_override: Some(paper_bg),
        },
    );
    // Crisp architectural ground datum line across South Elevation
    let elev_vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(p2_w),
        height: f64::from(p2_h),
    };
    let ref_xy = scene_bbox.map(|b| b.center()).unwrap_or(Vec3d::ZERO);
    if let Some(gp) =
        elev_frame.project_point(Vec3d::new(ref_xy.x, ref_xy.y, elev_scene.ground_z), elev_vp)
    {
        let gy = gp
            .screen
            .y
            .round()
            .clamp(4.0, f64::from(p2_h.saturating_sub(4))) as i32;
        draw_line_2d(&mut elev_img, 8, gy, (p2_w as i32) - 9, gy, ink_dark, false);
        draw_line_2d(
            &mut elev_img,
            8,
            gy + 1,
            (p2_w as i32) - 9,
            gy + 1,
            ink_dark,
            false,
        );
    }
    blit_image(&mut canvas, &elev_img, c2x + 1, c2y + hdr_h + 1);
    draw_sheet_viewport_frame(
        &mut canvas,
        c2x,
        c2y,
        c2w,
        c2h,
        hdr_h,
        "03 · SOUTH ELEVATION",
        header_bg,
        header_fg,
        ink_mid,
    );

    // --- 04 · 3D AXONOMETRIC (TechnicalPen) ---
    let (c3x, c3y, c3w, c3h) = cells[3];
    let p3_w = c3w.saturating_sub(2).max(1);
    let p3_h = c3h.saturating_sub(hdr_h + 2).max(1);
    let (axo_img, _, _) = render_pane_rgba(
        bodies,
        &PaneRenderConfig {
            width: p3_w,
            height: p3_h,
            style: NprStyle::TechnicalPen,
            camera: CameraPreset::IsometricNE,
            camera_state: None,
            section: SectionPlane::default(),
            show_grid: true,
            show_axes: false,
            show_shadows: true,
            cplane: CPlaneOrientation::WorldXY,
            sun_direction: opts.sun_direction,
            background_override: Some(paper_bg),
        },
    );
    blit_image(&mut canvas, &axo_img, c3x + 1, c3y + hdr_h + 1);
    draw_sheet_viewport_frame(
        &mut canvas,
        c3x,
        c3y,
        c3w,
        c3h,
        hdr_h,
        "04 · 3D AXONOMETRIC",
        header_bg,
        header_fg,
        ink_mid,
    );

    // --- Architectural Title Block (side column or compact bottom strip) ---
    let plan_world_per_px = (2.0 * plan_frame.ortho_half_height) / f64::from(p0_h.max(1));
    let resolved_scale =
        compute_sheet_scale_label(&opts.scale_label, plan_world_per_px, dims.canvas_h);
    if layout.compact_title_block {
        draw_compact_sheet_title_strip(
            &mut canvas,
            tb.x,
            tb.y,
            tb.w,
            tb.h,
            doc,
            opts,
            &resolved_scale,
            ink_dark,
            accent_col,
        );
    } else {
        draw_sheet_title_block(
            &mut canvas,
            tb.x,
            tb.y,
            tb.w,
            tb.h,
            doc,
            opts,
            &resolved_scale,
            plan_world_per_px,
            ink_dark,
            ink_mid,
            ink_muted,
            accent_col,
            paper_rgba,
        );
    }

    encode_rgba_png(&canvas).map(|bytes| (dims, bytes))
}

fn compute_bodies_bbox(bodies: &[BodyMesh]) -> Option<BBox3d> {
    let mut out: Option<BBox3d> = None;
    for b in bodies {
        if let Some(bb) = b.bbox() {
            out = Some(match out {
                Some(acc) => acc.union(&bb),
                None => bb,
            });
        }
    }
    out
}

fn resolve_plan_cut_z(requested_z: f64, bbox: Option<BBox3d>) -> f64 {
    if let Some(bb) = bbox {
        if requested_z > bb.min.z + 10.0 && requested_z < bb.max.z - 10.0 {
            requested_z
        } else {
            bb.min.z + (bb.max.z - bb.min.z) * 0.45
        }
    } else {
        requested_z
    }
}

fn resolve_section_cut_y(requested_y: f64, bbox: Option<BBox3d>) -> f64 {
    if let Some(bb) = bbox {
        if requested_y > bb.min.y + 50.0 && requested_y < bb.max.y - 50.0 {
            requested_y
        } else {
            bb.center().y
        }
    } else {
        requested_y
    }
}

/// Extracts sorted, deduplicated structural grid coordinates `(xs, ys)` prioritizing real
/// `Column` centers first, falling back to `Wall` centerlines only when `< 2` column axes
/// exist (never mixing terrace `Slab` vertices and never fabricating synthetic equal bays).
pub(crate) fn extract_structural_grid_axes(
    doc: &Document,
    bbox: Option<BBox3d>,
) -> (Vec<f64>, Vec<f64>) {
    let mut col_xs = Vec::new();
    let mut col_ys = Vec::new();
    let mut wall_xs = Vec::new();
    let mut wall_ys = Vec::new();

    for el in doc.elements.values() {
        match el {
            BimElement::Column { center, .. } => {
                col_xs.push(center.x);
                col_ys.push(center.y);
            }
            BimElement::Wall { start, end, .. } => {
                if (start.x - end.x).abs() < 20.0 {
                    wall_xs.push((start.x + end.x) * 0.5);
                }
                if (start.y - end.y).abs() < 20.0 {
                    wall_ys.push((start.y + end.y) * 0.5);
                }
            }
            _ => {}
        }
    }

    let col_xs = dedupe_sorted_coords(col_xs, 150.0);
    let col_ys = dedupe_sorted_coords(col_ys, 150.0);
    let wall_xs = dedupe_sorted_coords(wall_xs, 150.0);
    let wall_ys = dedupe_sorted_coords(wall_ys, 150.0);

    let mut xs = if col_xs.len() >= 2 {
        col_xs
    } else if wall_xs.len() >= 2 {
        wall_xs
    } else {
        let mut merged = col_xs;
        merged.extend(wall_xs);
        dedupe_sorted_coords(merged, 150.0)
    };

    let mut ys = if col_ys.len() >= 2 {
        col_ys
    } else if wall_ys.len() >= 2 {
        wall_ys
    } else {
        let mut merged = col_ys;
        merged.extend(wall_ys);
        dedupe_sorted_coords(merged, 150.0)
    };

    if let Some(bb) = bbox {
        if xs.len() < 2 {
            xs = dedupe_sorted_coords(vec![bb.min.x, bb.max.x], 150.0);
        }
        if ys.len() < 2 {
            ys = dedupe_sorted_coords(vec![bb.min.y, bb.max.y], 150.0);
        }
    }

    // Subsample only real coordinates if overcrowded (never invent synthetic divisions)
    xs = subsample_real_axes(xs, 6);
    ys = subsample_real_axes(ys, 6);

    (xs, ys)
}

fn subsample_real_axes(coords: Vec<f64>, max_count: usize) -> Vec<f64> {
    if coords.len() <= max_count || max_count < 2 {
        return coords;
    }
    let last_idx = coords.len() - 1;
    let mut out: Vec<f64> = Vec::with_capacity(max_count);
    for i in 0..max_count {
        let idx = ((i * last_idx) as f64 / (max_count - 1) as f64).round() as usize;
        let val = coords[idx.min(last_idx)];
        if out.last().is_none_or(|&prev| (val - prev).abs() > 1e-6) {
            out.push(val);
        }
    }
    out
}

/// Derives an accurate A3 printed scale label from the Floor Plan orthographic scale, or labels
/// auto-fit views clearly as `NTS / FIT ~1:N` alongside the exact metric graphic scale bar.
pub(crate) fn compute_sheet_scale_label(
    requested_label: &str,
    plan_world_per_px: f64,
    canvas_h_px: u32,
) -> String {
    if !plan_world_per_px.is_finite() || plan_world_per_px <= 1e-6 || canvas_h_px == 0 {
        return "NTS / FIT".to_string();
    }
    // A3 landscape paper height = 297 mm
    let paper_mm_per_px = 297.0 / f64::from(canvas_h_px);
    let actual_denom = (plan_world_per_px / paper_mm_per_px).round().max(1.0) as u64;

    let req = requested_label.trim();
    if let Some(rest) = req.strip_prefix("1:") {
        if let Ok(req_denom) = rest.trim().parse::<u64>() {
            if req_denom > 0 {
                let rel_err = (actual_denom as f64 - req_denom as f64).abs() / (req_denom as f64);
                if rel_err <= 0.10 {
                    return format!("1:{actual_denom}");
                }
            }
        }
    }
    format!("NTS / FIT ~1:{actual_denom}")
}

fn dedupe_sorted_coords(mut vals: Vec<f64>, tol: f64) -> Vec<f64> {
    vals.retain(|v| v.is_finite());
    vals.sort_by(f64::total_cmp);
    let mut out: Vec<f64> = Vec::new();
    for v in vals {
        if let Some(&prev) = out.last() {
            if (v - prev).abs() <= tol {
                continue;
            }
        }
        out.push(v);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_plan_structural_grids_and_dims(
    img: &mut RgbaImage,
    doc: &Document,
    bbox: Option<BBox3d>,
    frame: &CameraFrame,
    grid_col: Rgba<u8>,
    ink_dark: Rgba<u8>,
    ink_mid: Rgba<u8>,
    paper_rgba: Rgba<u8>,
) {
    let w = img.width();
    let h = img.height();
    if w < 120 || h < 90 {
        return;
    }
    let vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(w),
        height: f64::from(h),
    };
    let (xs, ys) = extract_structural_grid_axes(doc, bbox);
    let gz = bbox.map(|b| b.min.z).unwrap_or(0.0);
    let mid_x = bbox.map(|b| b.center().x).unwrap_or(0.0);
    let mid_y = bbox.map(|b| b.center().y).unwrap_or(0.0);

    let bubble_r = 9i32;
    let min_bubble_sep = bubble_r * 2 + 2;
    let top_bubble_y = 14i32;
    let left_bubble_x = 16i32;

    // Collect visible X axes first so we can stagger close bubbles and number sequentially
    let mut visible_x: Vec<(f64, i32)> = Vec::new();
    for &x_mm in &xs {
        let Some(proj) = frame.project_point(Vec3d::new(x_mm, mid_y, gz), vp) else {
            continue;
        };
        let sx = proj.screen.x.round() as i32;
        if sx < left_bubble_x + bubble_r + 22 || sx > (w as i32) - 14 {
            continue;
        }
        visible_x.push((x_mm, sx));
    }
    visible_x.sort_by_key(|&(_, sx)| sx);
    let x_needs_stagger = visible_x
        .windows(2)
        .any(|pair| (pair[1].1 - pair[0].1) < min_bubble_sep);
    let dim_top_y = (top_bubble_y
        + bubble_r
        + if x_needs_stagger {
            bubble_r * 2 + 14
        } else {
            12
        })
    .min((h as i32) / 3);

    // Collect visible Y axes and detect whether left bubbles need staggering
    let mut visible_y: Vec<(f64, i32)> = Vec::new();
    for &y_mm in &ys {
        let Some(proj) = frame.project_point(Vec3d::new(mid_x, y_mm, gz), vp) else {
            continue;
        };
        let sy = proj.screen.y.round() as i32;
        if sy < dim_top_y + 10 || sy > (h as i32) - 14 {
            continue;
        }
        visible_y.push((y_mm, sy));
    }
    visible_y.sort_by_key(|&(_, sy)| sy);
    let y_needs_stagger = visible_y
        .windows(2)
        .any(|pair| (pair[1].1 - pair[0].1) < min_bubble_sep);
    let dim_left_x = (left_bubble_x
        + bubble_r
        + if y_needs_stagger {
            bubble_r * 2 + 16
        } else {
            14
        })
    .min((w as i32) / 3);

    // Project X axes -> vertical grid lines + sequentially numbered staggered top bubbles (1..N)
    let mut x_screen: Vec<(f64, i32)> = Vec::new();
    let mut x_row_last = [i32::MIN / 4; 2];
    for &(x_mm, sx) in &visible_x {
        if sx < dim_left_x + 8 || sx > (w as i32) - 14 {
            continue;
        }
        let seq_idx = x_screen.len() + 1;
        x_screen.push((x_mm, sx));
        let row = if sx - x_row_last[0] >= min_bubble_sep {
            0
        } else if sx - x_row_last[1] >= min_bubble_sep {
            1
        } else {
            usize::from(x_row_last[1] < x_row_last[0])
        };
        x_row_last[row] = sx;
        let by = top_bubble_y + (row as i32) * (bubble_r * 2 + 2);
        draw_line_2d(img, sx, by + bubble_r, sx, (h as i32) - 10, grid_col, true);
        draw_grid_bubble(
            img,
            sx,
            by,
            bubble_r,
            &format!("{seq_idx}"),
            paper_rgba,
            ink_dark,
        );
    }

    // Project Y axes -> horizontal grid lines + sequentially lettered staggered left bubbles (A..Z)
    let mut y_screen: Vec<(f64, i32)> = Vec::new();
    let mut y_col_last = [i32::MIN / 4; 2];
    for &(y_mm, sy) in &visible_y {
        let seq_idx = y_screen.len();
        y_screen.push((y_mm, sy));
        let col = if sy - y_col_last[0] >= min_bubble_sep {
            0
        } else if sy - y_col_last[1] >= min_bubble_sep {
            1
        } else {
            usize::from(y_col_last[1] < y_col_last[0])
        };
        y_col_last[col] = sy;
        let bx = left_bubble_x + (col as i32) * (bubble_r * 2 + 2);
        let letter = (b'A' + (seq_idx as u8 % 26)) as char;
        draw_line_2d(img, bx + bubble_r, sy, (w as i32) - 10, sy, grid_col, true);
        draw_grid_bubble(
            img,
            bx,
            sy,
            bubble_r,
            &letter.to_string(),
            paper_rgba,
            ink_dark,
        );
    }

    // Horizontal top dimension chain between structural X axes
    if x_screen.len() >= 2 {
        x_screen.sort_by_key(|&(_, sx)| sx);
        let x0 = x_screen.first().unwrap().1;
        let x1 = x_screen.last().unwrap().1;
        draw_line_2d(img, x0, dim_top_y, x1, dim_top_y, ink_mid, false);
        for &(_, sx) in &x_screen {
            // 45° architectural tick slash + short extension line
            draw_line_2d(img, sx, dim_top_y - 4, sx, dim_top_y + 4, ink_mid, false);
            draw_line_2d(
                img,
                sx - 3,
                dim_top_y + 3,
                sx + 3,
                dim_top_y - 3,
                ink_dark,
                false,
            );
        }
        for pair in x_screen.windows(2) {
            let span_mm = (pair[1].0 - pair[0].0).abs();
            let mid_px = (pair[0].1 + pair[1].1) / 2;
            let lbl = format!("{:.0}", span_mm);
            let tw = bitmap_text_width(&lbl, 1) as i32;
            if (pair[1].1 - pair[0].1) > tw + 6 {
                let lx = (mid_px - tw / 2).max(2) as u32;
                let ly = (dim_top_y - 10).max(2) as u32;
                draw_bitmap_text(img, lx, ly, &lbl, ink_dark, w.saturating_sub(2));
            }
        }
    }

    // Vertical left dimension chain between structural Y axes
    if y_screen.len() >= 2 {
        y_screen.sort_by_key(|&(_, sy)| sy);
        let y0 = y_screen.first().unwrap().1;
        let y1 = y_screen.last().unwrap().1;
        draw_line_2d(img, dim_left_x, y0, dim_left_x, y1, ink_mid, false);
        for &(_, sy) in &y_screen {
            draw_line_2d(img, dim_left_x - 4, sy, dim_left_x + 4, sy, ink_mid, false);
            draw_line_2d(
                img,
                dim_left_x - 3,
                sy + 3,
                dim_left_x + 3,
                sy - 3,
                ink_dark,
                false,
            );
        }
        for pair in y_screen.windows(2) {
            let span_mm = (pair[1].0 - pair[0].0).abs();
            let mid_py = (pair[0].1 + pair[1].1) / 2;
            let lbl = format!("{:.0}", span_mm);
            if (pair[1].1 - pair[0].1) > 14 {
                let lx = (dim_left_x + 5).max(2) as u32;
                let ly = (mid_py - 3).max(2) as u32;
                draw_bitmap_text(img, lx, ly, &lbl, ink_dark, w.saturating_sub(2));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_section_level_markers(
    img: &mut RgbaImage,
    doc: &Document,
    bbox: Option<BBox3d>,
    frame: &CameraFrame,
    grid_col: Rgba<u8>,
    ink_dark: Rgba<u8>,
    accent_col: Rgba<u8>,
) {
    let w = img.width();
    let h = img.height();
    if w < 120 || h < 80 {
        return;
    }
    let vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(w),
        height: f64::from(h),
    };

    let mut levels: Vec<f64> = vec![0.0];
    for st in doc.stories.values() {
        levels.push(st.elevation_mm);
        levels.push(st.elevation_mm + st.height_mm);
    }
    if let Some(bb) = bbox {
        levels.push(bb.max.z);
    }
    let levels = dedupe_sorted_coords(levels, 350.0);

    let ref_x = bbox.map(|b| b.center().x).unwrap_or(0.0);
    let ref_y = bbox.map(|b| b.center().y).unwrap_or(0.0);
    let label_x = w.saturating_sub(58);

    for z_mm in levels {
        let Some(proj) = frame.project_point(Vec3d::new(ref_x, ref_y, z_mm), vp) else {
            continue;
        };
        let sy = proj.screen.y.round() as i32;
        if sy < 12 || sy > (h as i32) - 10 {
            continue;
        }
        draw_line_2d(img, 10, sy, (label_x as i32) - 8, sy, grid_col, true);
        // Architectural level triangle marker
        let tx = (label_x as i32) - 4;
        draw_line_2d(img, tx - 5, sy - 6, tx + 5, sy - 6, accent_col, false);
        draw_line_2d(img, tx - 5, sy - 6, tx, sy, accent_col, false);
        draw_line_2d(img, tx + 5, sy - 6, tx, sy, accent_col, false);
        draw_line_2d(img, tx - 6, sy, (w as i32) - 6, sy, ink_dark, false);

        let z_m = z_mm / 1000.0;
        let lbl = if z_m.abs() < 0.005 {
            "0.000".to_string()
        } else {
            format!("{z_m:+.3}")
        };
        draw_bitmap_text(
            img,
            label_x + 4,
            (sy - 9).max(2) as u32,
            &lbl,
            ink_dark,
            w.saturating_sub(2),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sheet_viewport_frame(
    canvas: &mut RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    hdr_h: u32,
    title: &str,
    header_bg: Rgba<u8>,
    header_fg: Rgba<u8>,
    border_col: Rgba<u8>,
) {
    if hdr_h > 0 {
        fill_rect(canvas, x, y, w, hdr_h, header_bg);
        draw_bitmap_text(
            canvas,
            x + 8,
            y + (hdr_h.saturating_sub(7)) / 2,
            title,
            header_fg,
            x + w.saturating_sub(6),
        );
    }
    stroke_rect(canvas, x, y, w, h, 1, border_col);
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_sheet_title_strip(
    canvas: &mut RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    doc: &Document,
    opts: &SheetPreviewOptions,
    resolved_scale: &str,
    ink_dark: Rgba<u8>,
    accent_col: Rgba<u8>,
) {
    if w < 12 || h < 8 {
        return;
    }
    let max_x = x + w.saturating_sub(3);
    let lx = x + 4;
    let proj_lbl = format_bitmap_label(&doc.metadata.project_name, "(UNTITLED)");
    let summary = format!(
        "{} | {} | {}",
        opts.sheet_number.to_ascii_uppercase(),
        resolved_scale,
        proj_lbl
    );
    let ty = y + (h.saturating_sub(7)) / 2;
    draw_bitmap_text(canvas, lx, ty, &summary, accent_col, max_x);
    if h >= 20 {
        let foot = format!("MR.ARCH V0.2.0 · {}X{}", canvas.width(), canvas.height());
        let ty2 = (y + h.saturating_sub(9)).min(y + h.saturating_sub(1));
        if ty2 >= ty + 9 {
            draw_bitmap_text(canvas, lx, ty2, &foot, ink_dark, max_x);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sheet_title_block(
    canvas: &mut RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    doc: &Document,
    opts: &SheetPreviewOptions,
    resolved_scale: &str,
    plan_world_per_px: f64,
    ink_dark: Rgba<u8>,
    ink_mid: Rgba<u8>,
    ink_muted: Rgba<u8>,
    accent_col: Rgba<u8>,
    paper_rgba: Rgba<u8>,
) {
    let max_x = x + w.saturating_sub(6);
    let lx = x + 10;

    // Reserve footer FIRST so upper sections never collide with it on short custom sheets
    let footer_h = if h >= 88 { 32u32 } else { 0u32 };
    let foot_y = y + h.saturating_sub(footer_h);
    let body_max_y = foot_y.saturating_sub(8);

    if footer_h > 0 {
        fill_rect(
            canvas,
            x + 8,
            foot_y.saturating_sub(6),
            w.saturating_sub(16),
            1,
            ink_mid,
        );
        draw_bitmap_text(canvas, lx, foot_y, "MR.ARCH V0.2.0", ink_dark, max_x);
        draw_bitmap_text(
            canvas,
            lx,
            foot_y + 12,
            &format!("A3 {}X{}", canvas.width(), canvas.height()),
            ink_muted,
            max_x,
        );
    }

    let mut cy = y + 12;

    // 1. Studio brand band — Mist Architect (compliant brand naming)
    let brand_h = 54u32.min(body_max_y.saturating_sub(y));
    if brand_h >= 24 {
        fill_rect(canvas, x + 1, y, w.saturating_sub(2), brand_h, ink_dark);
        let mut tx = lx;
        let brand_scale = if brand_h >= 44 && w >= 128 { 2 } else { 1 };
        draw_bitmap_text_scaled(canvas, &mut tx, cy, "MIST", paper_rgba, max_x, brand_scale);
        let sub_y = cy + if brand_scale == 2 { 18 } else { 11 };
        if sub_y + 8 <= y + brand_h {
            draw_bitmap_text(
                canvas,
                lx,
                sub_y,
                "ARCHITECT STUDIO",
                Rgba([0xC8, 0xD2, 0xDC, 255]),
                max_x,
            );
        }
        cy = y + brand_h + 10;
    }

    // 2. Project info
    if cy + 32 <= body_max_y {
        draw_bitmap_text(canvas, lx, cy, "PROJECT", ink_muted, max_x);
        cy += 11;
        let proj_lbl = format_bitmap_label(&doc.metadata.project_name, "(UNTITLED)");
        draw_bitmap_text(canvas, lx, cy, &proj_lbl, ink_dark, max_x);
        cy += 15;
        fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
        cy += 10;
    } else {
        return;
    }

    // 3. Sheet number & derived scale
    let scale_factor = if w >= 200 && body_max_y.saturating_sub(cy) >= 220 {
        2
    } else {
        1
    };
    let sheet_sec_h = 11 + (if scale_factor == 2 { 22 } else { 13 }) + 13 + 14 + 10;
    if cy + sheet_sec_h <= body_max_y {
        draw_bitmap_text(canvas, lx, cy, "SHEET", ink_muted, max_x);
        cy += 11;
        let mut sx = lx;
        let sheet_lbl = format!("SHEET {}", opts.sheet_number.to_ascii_uppercase());
        draw_bitmap_text_scaled(
            canvas,
            &mut sx,
            cy,
            &sheet_lbl,
            accent_col,
            max_x,
            scale_factor,
        );
        cy += if scale_factor == 2 { 22 } else { 13 };
        let scale_str = format!("SCALE {resolved_scale}");
        draw_bitmap_text(canvas, lx, cy, &scale_str, ink_dark, max_x);
        cy += 13;
        draw_bitmap_text(
            canvas,
            lx,
            cy,
            &format_bitmap_label(&opts.sheet_title, "(UNTITLED SHEET)"),
            ink_muted,
            max_x,
        );
        cy += 14;
        fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
        cy += 10;
    } else {
        return;
    }

    // 4. North Arrow (only if vertical budget fits cleanly above footer)
    if cy + 56 <= body_max_y {
        let north_cx = (x + w / 2) as i32;
        let north_cy = (cy + 24) as i32;
        let nr = 18i32;
        draw_circle_outline(canvas, north_cx, north_cy, nr, ink_dark);
        draw_line_2d(
            canvas,
            north_cx,
            north_cy + nr - 3,
            north_cx,
            north_cy - nr + 2,
            ink_dark,
            false,
        );
        draw_line_2d(
            canvas,
            north_cx - 6,
            north_cy + 4,
            north_cx,
            north_cy - nr + 2,
            ink_dark,
            false,
        );
        draw_line_2d(
            canvas,
            north_cx + 6,
            north_cy + 4,
            north_cx,
            north_cy - nr + 2,
            ink_dark,
            false,
        );
        for dy in 0..=16 {
            let half_span = ((dy as f32 / 16.0) * 6.0).round() as i32;
            for dx in 0..=half_span {
                set_pixel_checked(canvas, north_cx + dx, north_cy - nr + 3 + dy, ink_dark);
            }
        }
        draw_bitmap_text(
            canvas,
            (north_cx - 2).max(0) as u32,
            (north_cy - nr - 11).max(0) as u32,
            "N",
            ink_dark,
            max_x,
        );
        cy += 54;
    }

    // 5. Metric Graphic Scale Bar derived from Floor Plan orthographic scale
    if cy + 44 <= body_max_y {
        draw_bitmap_text(canvas, lx, cy, "GRAPHIC SCALE", ink_muted, max_x);
        cy += 12;
        let max_bar = f64::from(w.saturating_sub(24)).clamp(32.0, 180.0);
        let min_bar = 28.0_f64.min(max_bar);
        let (bar_px, scale_txt) = pick_nice_scale_bar(plan_world_per_px, min_bar, max_bar)
            .map(|(_, px, lbl)| (px, lbl))
            .unwrap_or((max_bar.round() as u32, "NTS".to_string()));
        let bx = lx;
        let by = cy;
        let bar_w = bar_px.max(24).min(w.saturating_sub(20).max(8));
        stroke_rect(canvas, bx, by, bar_w, 8, 1, ink_dark);
        let segs = 4u32;
        let seg_w = (bar_w / segs).max(1);
        for s in 0..segs {
            if s % 2 == 0 {
                fill_rect(canvas, bx + s * seg_w, by, seg_w, 8, ink_dark);
            }
        }
        draw_bitmap_text(canvas, bx, by + 11, "0", ink_dark, max_x);
        let lbl_w = bitmap_text_width(&scale_txt, 1);
        draw_bitmap_text(
            canvas,
            (bx + bar_w).saturating_sub(lbl_w).max(bx + 12),
            by + 11,
            &scale_txt,
            ink_dark,
            max_x,
        );
        cy += 26;
        fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
        cy += 12;
    }

    // 6. BIM Quantity Summary (strictly clipped above body_max_y)
    if cy + 16 > body_max_y {
        return;
    }
    draw_bitmap_text(canvas, lx, cy, "BIM QUANTITIES", accent_col, max_x);
    cy += 16;

    let metrics = collect_bim_quantity_lines(doc);
    for line in metrics {
        if cy + 10 > body_max_y {
            break;
        }
        draw_bitmap_text(canvas, lx, cy, &line, ink_dark, max_x);
        cy += 15;
    }
}

pub(crate) fn collect_bim_quantity_lines(doc: &Document) -> Vec<String> {
    let gfa = doc.gross_floor_area_m2();
    let glazing = doc.glazing_area_m2();
    let wall_area = compute_wall_facade_area_m2(doc);
    let wwr_pct = if wall_area > 1e-4 {
        ((glazing / wall_area) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    let mut walls = 0usize;
    let mut slabs = 0usize;
    let mut cols = 0usize;
    let mut openings = 0usize;
    let mut roofs_shells = 0usize;
    for el in doc.elements.values() {
        match el {
            BimElement::Wall { .. } => walls += 1,
            BimElement::Slab { .. } => slabs += 1,
            BimElement::Column { .. } => cols += 1,
            BimElement::Opening { .. } => openings += 1,
            BimElement::Roof { .. } | BimElement::NurbsSurface { .. } => roofs_shells += 1,
            _ => {}
        }
    }

    vec![
        format!("GFA:          {gfa:.1} M2"),
        format!("GLAZING:      {glazing:.1} M2"),
        format!("WWR:          {wwr_pct:.1}%"),
        format!("ELEMENTS:     {}", doc.elements.len()),
        format!("WALLS:        {walls}"),
        format!("SLABS:        {slabs}"),
        format!("COLUMNS:      {cols}"),
        format!("OPENINGS:     {openings}"),
        format!("ROOFS/SHELLS: {roofs_shells}"),
        format!("STORIES:      {}", doc.stories.len()),
        format!("REVISION:     R{}", doc.revision),
    ]
}

fn compute_wall_facade_area_m2(doc: &Document) -> f64 {
    let mut mm2 = 0.0;
    for el in doc.elements.values() {
        if let BimElement::Wall {
            start,
            end,
            height_mm,
            ..
        } = el
        {
            mm2 += (*end - *start).length() * height_mm;
        }
    }
    mm2 * 1e-6
}

fn draw_viewport_badge(
    img: &mut RgbaImage,
    pane_x: u32,
    pane_y: u32,
    pane_w: u32,
    pane_h: u32,
    label: &str,
    palette: &StylePalette,
) {
    let inset_x = 10u32.min(pane_w / 6);
    let inset_y = 10u32.min(pane_h / 6);
    let x = pane_x + inset_x;
    let y = pane_y + inset_y;
    let max_bw = (pane_x + pane_w).saturating_sub(x + 2);
    let max_bh = (pane_y + pane_h).saturating_sub(y + 2);
    if max_bw < 12 || max_bh < 12 {
        return;
    }

    let tw = bitmap_text_width(label, 1);
    let bw = (tw + 14).min(max_bw);
    let bh = 18u32.min(max_bh);
    let bg = Rgba([
        palette.title_bg_rgb[0],
        palette.title_bg_rgb[1],
        palette.title_bg_rgb[2],
        255,
    ]);
    let rule = Rgba([
        palette.title_rule_rgb[0],
        palette.title_rule_rgb[1],
        palette.title_rule_rgb[2],
        255,
    ]);
    let fg = Rgba([
        palette.title_fg_rgb[0],
        palette.title_fg_rgb[1],
        palette.title_fg_rgb[2],
        255,
    ]);
    fill_rect(img, x, y, bw, bh, bg);
    stroke_rect(img, x, y, bw, bh, 1, rule);
    if bw > 8 {
        draw_bitmap_text(
            img,
            x + 5,
            y + (bh.saturating_sub(7)) / 2,
            label,
            fg,
            x + bw.saturating_sub(3),
        );
    }
}

fn draw_grid_bubble(
    img: &mut RgbaImage,
    cx: i32,
    cy: i32,
    radius: i32,
    label: &str,
    fill: Rgba<u8>,
    stroke: Rgba<u8>,
) {
    draw_circle_filled(img, cx, cy, radius, fill);
    draw_circle_outline(img, cx, cy, radius, stroke);
    let tw = bitmap_text_width(label, 1) as i32;
    let tx = (cx - tw / 2).max(0) as u32;
    let ty = (cy - 3).max(0) as u32;
    draw_bitmap_text(img, tx, ty, label, stroke, img.width());
}

fn blit_image(dst: &mut RgbaImage, src: &RgbaImage, ox: u32, oy: u32) {
    let dw = dst.width();
    let dh = dst.height();
    for y in 0..src.height() {
        let dy = oy + y;
        if dy >= dh {
            break;
        }
        for x in 0..src.width() {
            let dx = ox + x;
            if dx >= dw {
                break;
            }
            dst.put_pixel(dx, dy, *src.get_pixel(x, y));
        }
    }
}

fn fill_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, col: Rgba<u8>) {
    let x1 = (x + w).min(img.width());
    let y1 = (y + h).min(img.height());
    for py in y..y1 {
        for px in x..x1 {
            img.put_pixel(px, py, col);
        }
    }
}

fn stroke_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, thickness: u32, col: Rgba<u8>) {
    if w == 0 || h == 0 || thickness == 0 {
        return;
    }
    fill_rect(img, x, y, w, thickness, col);
    fill_rect(img, x, (y + h).saturating_sub(thickness), w, thickness, col);
    fill_rect(img, x, y, thickness, h, col);
    fill_rect(img, (x + w).saturating_sub(thickness), y, thickness, h, col);
}

fn set_pixel_checked(img: &mut RgbaImage, x: i32, y: i32, col: Rgba<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, col);
    }
}

fn draw_line_2d(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    col: Rgba<u8>,
    dash_dot: bool,
) {
    let a = Vec2d::new(f64::from(x0), f64::from(y0));
    let b = Vec2d::new(f64::from(x1), f64::from(y1));
    let len = (b - a).length();
    let steps = len.ceil().max(1.0) as i32;
    for i in 0..=steps {
        if dash_dot {
            let phase = i % 14;
            if !(phase < 7 || phase == 10 || phase == 11) {
                continue;
            }
        }
        let t = f64::from(i) / f64::from(steps);
        let p = a.lerp(b, t);
        set_pixel_checked(img, p.x.round() as i32, p.y.round() as i32, col);
    }
}

fn draw_circle_filled(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, col: Rgba<u8>) {
    let r2 = r * r;
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r2 {
                set_pixel_checked(img, cx + dx, cy + dy, col);
            }
        }
    }
}

fn draw_circle_outline(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, col: Rgba<u8>) {
    let r_out = f64::from(r) + 0.55;
    let r_in = (f64::from(r) - 0.85).max(0.0);
    for dy in -r - 1..=r + 1 {
        for dx in -r - 1..=r + 1 {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if d >= r_in && d <= r_out {
                set_pixel_checked(img, cx + dx, cy + dy, col);
            }
        }
    }
}

fn encode_rgba_png(img: &RgbaImage) -> Result<Vec<u8>, RenderError> {
    let mut out = Vec::with_capacity((img.width() * img.height()) as usize);
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| RenderError::Encode(e.to_string()))?;
    Ok(out)
}
