//! Multi-viewport Rhino 4-View composite PNG (`render_quad_viewport_png`) and
//! publication-grade A3 Construction Drawing Sheet PNG (`render_sheet_preview_png`).

use crate::camera::{CameraFrame, CameraState, ContentViewport};
use crate::raster::{
    bitmap_text_width, draw_bitmap_text, draw_bitmap_text_scaled, pick_nice_scale_bar,
    render_pane_rgba, CPlaneOrientation, PaneRenderConfig,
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

    let left_w = (dims.content_w / 2).max(1);
    let right_w = dims.content_w.saturating_sub(left_w).max(1);
    let top_h = (dims.content_h / 2).max(1);
    let bot_h = dims.content_h.saturating_sub(top_h).max(1);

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
            y: dims.content_y,
            w: left_w,
            h: top_h,
            preset: CameraPreset::TopPlan,
            cplane: CPlaneOrientation::WorldXY,
            shadows: false,
        },
        QuadPaneSpec {
            badge: "PERSPECTIVE",
            x: dims.content_x + left_w,
            y: dims.content_y,
            w: right_w,
            h: top_h,
            preset: CameraPreset::SectionPerspective,
            cplane: CPlaneOrientation::WorldXY,
            shadows: opts.show_shadows,
        },
        QuadPaneSpec {
            badge: "FRONT",
            x: dims.content_x,
            y: dims.content_y + top_h,
            w: left_w,
            h: bot_h,
            preset: CameraPreset::SouthElevation,
            cplane: CPlaneOrientation::FrontXZ,
            shadows: false,
        },
        QuadPaneSpec {
            badge: "RIGHT",
            x: dims.content_x + left_w,
            y: dims.content_y + top_h,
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
        draw_viewport_badge(&mut canvas, pane.x + 10, pane.y + 10, pane.badge, &palette);
    }

    // Crisp splitter dividers & outer frame
    let splitter = Rgba([
        palette.title_rule_rgb[0],
        palette.title_rule_rgb[1],
        palette.title_rule_rgb[2],
        255,
    ]);
    let split_x = dims.content_x + left_w;
    let split_y = dims.content_y + top_h;
    fill_rect(
        &mut canvas,
        split_x.saturating_sub(1),
        dims.content_y,
        2,
        dims.content_h,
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

    // Double archival sheet border inside AlignedDims content area
    let margin = (dims.content_w.min(dims.content_h) / 56).clamp(8, 20);
    let outer_x = dims.content_x + margin;
    let outer_y = dims.content_y + margin;
    let outer_w = dims.content_w.saturating_sub(margin * 2).max(128);
    let outer_h = dims.content_h.saturating_sub(margin * 2).max(96);

    stroke_rect(&mut canvas, outer_x, outer_y, outer_w, outer_h, 2, ink_dark);
    let inner_inset = 5u32;
    let inner_x = outer_x + inner_inset;
    let inner_y = outer_y + inner_inset;
    let inner_w = outer_w.saturating_sub(inner_inset * 2).max(64);
    let inner_h = outer_h.saturating_sub(inner_inset * 2).max(64);
    stroke_rect(&mut canvas, inner_x, inner_y, inner_w, inner_h, 1, ink_mid);

    // Right-hand Architectural Title Block (~17% of inner width, clamped 150..252 px)
    let tb_w = ((inner_w as f64 * 0.172).round() as u32).clamp(140, 252);
    let draw_w = inner_w.saturating_sub(tb_w + 10).max(64);
    let tb_x = inner_x + draw_w + 10;
    let tb_y = inner_y + 1;
    let tb_h = inner_h.saturating_sub(2);

    // Separator rule between 4-viewport drawing area and vertical title block
    fill_rect(
        &mut canvas,
        tb_x.saturating_sub(2),
        inner_y,
        2,
        inner_h,
        ink_dark,
    );
    fill_rect(
        &mut canvas,
        tb_x,
        tb_y,
        tb_w.saturating_sub(1),
        tb_h,
        title_panel_bg,
    );

    // 2×2 coordinated architectural viewport boxes
    let pad = 10u32;
    let gap = 10u32;
    let grid_x = inner_x + pad;
    let grid_y = inner_y + pad;
    let grid_w = draw_w.saturating_sub(pad * 2).max(64);
    let grid_h = inner_h.saturating_sub(pad * 2).max(64);
    let cell_w = grid_w.saturating_sub(gap) / 2;
    let cell_h = grid_h.saturating_sub(gap) / 2;
    let hdr_h = 24u32.min(cell_h / 6).max(16);

    let cells = [
        (grid_x, grid_y, cell_w, cell_h),
        (grid_x + cell_w + gap, grid_y, cell_w, cell_h),
        (grid_x, grid_y + cell_h + gap, cell_w, cell_h),
        (grid_x + cell_w + gap, grid_y + cell_h + gap, cell_w, cell_h),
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

    // --- Right-Hand Architectural Title Block ---
    let plan_world_per_px = (2.0 * plan_frame.ortho_half_height) / f64::from(p0_h.max(1));
    draw_sheet_title_block(
        &mut canvas,
        tb_x,
        tb_y,
        tb_w.saturating_sub(1),
        tb_h,
        doc,
        opts,
        plan_world_per_px,
        ink_dark,
        ink_mid,
        ink_muted,
        accent_col,
        paper_rgba,
    );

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

/// Extracts sorted, deduplicated structural grid coordinates `(xs, ys)` from BIM elements or bbox.
fn extract_structural_grid_axes(doc: &Document, bbox: Option<BBox3d>) -> (Vec<f64>, Vec<f64>) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();

    for el in doc.elements.values() {
        match el {
            BimElement::Column { center, .. } => {
                xs.push(center.x);
                ys.push(center.y);
            }
            BimElement::Wall { start, end, .. } => {
                if (start.x - end.x).abs() < 20.0 {
                    xs.push((start.x + end.x) * 0.5);
                }
                if (start.y - end.y).abs() < 20.0 {
                    ys.push((start.y + end.y) * 0.5);
                }
            }
            BimElement::Slab { outer_loop, .. } => {
                for p in outer_loop {
                    xs.push(p.x);
                    ys.push(p.y);
                }
            }
            _ => {}
        }
    }

    let mut xs = dedupe_sorted_coords(xs, 150.0);
    let mut ys = dedupe_sorted_coords(ys, 150.0);

    if let Some(bb) = bbox {
        if xs.len() < 2 {
            let mid_x = (bb.min.x + bb.max.x) * 0.5;
            xs = dedupe_sorted_coords(vec![bb.min.x, mid_x, bb.max.x], 150.0);
        }
        if ys.len() < 2 {
            let mid_y = (bb.min.y + bb.max.y) * 0.5;
            ys = dedupe_sorted_coords(vec![bb.min.y, mid_y, bb.max.y], 150.0);
        }
    }

    // Keep at most 6 clean structural grid lines per axis
    if xs.len() > 6 {
        let first = xs[0];
        let last = *xs.last().unwrap();
        let step = (last - first) / 4.0;
        xs = (0..=4).map(|i| first + f64::from(i) * step).collect();
    }
    if ys.len() > 6 {
        let first = ys[0];
        let last = *ys.last().unwrap();
        let step = (last - first) / 4.0;
        ys = (0..=4).map(|i| first + f64::from(i) * step).collect();
    }

    (xs, ys)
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
    let top_bubble_y = 14i32;
    let left_bubble_x = 16i32;
    let dim_top_y = (top_bubble_y + bubble_r + 12).min((h as i32) / 4);
    let dim_left_x = (left_bubble_x + bubble_r + 14).min((w as i32) / 4);

    // Project X axes -> vertical grid lines + top numbered bubbles (1..N)
    let mut x_screen: Vec<(f64, i32)> = Vec::new();
    for (idx, &x_mm) in xs.iter().enumerate() {
        let Some(proj) = frame.project_point(Vec3d::new(x_mm, mid_y, gz), vp) else {
            continue;
        };
        let sx = proj.screen.x.round() as i32;
        if sx < dim_left_x + 8 || sx > (w as i32) - 14 {
            continue;
        }
        x_screen.push((x_mm, sx));
        draw_line_2d(
            img,
            sx,
            top_bubble_y + bubble_r,
            sx,
            (h as i32) - 10,
            grid_col,
            true,
        );
        draw_grid_bubble(
            img,
            sx,
            top_bubble_y,
            bubble_r,
            &format!("{}", idx + 1),
            paper_rgba,
            ink_dark,
        );
    }

    // Project Y axes -> horizontal grid lines + left lettered bubbles (A..Z)
    let mut y_screen: Vec<(f64, i32)> = Vec::new();
    for (idx, &y_mm) in ys.iter().enumerate() {
        let Some(proj) = frame.project_point(Vec3d::new(mid_x, y_mm, gz), vp) else {
            continue;
        };
        let sy = proj.screen.y.round() as i32;
        if sy < dim_top_y + 10 || sy > (h as i32) - 14 {
            continue;
        }
        y_screen.push((y_mm, sy));
        let letter = (b'A' + (idx as u8 % 26)) as char;
        draw_line_2d(
            img,
            left_bubble_x + bubble_r,
            sy,
            (w as i32) - 10,
            sy,
            grid_col,
            true,
        );
        draw_grid_bubble(
            img,
            left_bubble_x,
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
    fill_rect(canvas, x, y, w, hdr_h, header_bg);
    stroke_rect(canvas, x, y, w, h, 1, border_col);
    draw_bitmap_text(
        canvas,
        x + 8,
        y + (hdr_h.saturating_sub(7)) / 2,
        title,
        header_fg,
        x + w.saturating_sub(6),
    );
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
    plan_world_per_px: f64,
    ink_dark: Rgba<u8>,
    ink_mid: Rgba<u8>,
    ink_muted: Rgba<u8>,
    accent_col: Rgba<u8>,
    paper_rgba: Rgba<u8>,
) {
    let max_x = x + w.saturating_sub(6);
    let lx = x + 12;
    let mut cy = y + 14;

    // 1. Studio brand band — Mist Architect (compliant brand naming)
    fill_rect(canvas, x + 1, y, w.saturating_sub(2), 54, ink_dark);
    let mut tx = lx;
    draw_bitmap_text_scaled(canvas, &mut tx, cy, "MIST", paper_rgba, max_x, 2);
    cy += 18;
    draw_bitmap_text(
        canvas,
        lx,
        cy,
        "ARCHITECT STUDIO",
        Rgba([0xC8, 0xD2, 0xDC, 255]),
        max_x,
    );
    cy = y + 66;

    // 2. Project info
    draw_bitmap_text(canvas, lx, cy, "PROJECT", ink_muted, max_x);
    cy += 12;
    let proj_ascii = sanitize_ascii_label(&doc.metadata.project_name);
    draw_bitmap_text(canvas, lx, cy, &proj_ascii, ink_dark, max_x);
    cy += 18;
    fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
    cy += 12;

    // 3. Sheet number & scale
    draw_bitmap_text(canvas, lx, cy, "SHEET", ink_muted, max_x);
    cy += 12;
    let mut sx = lx;
    let sheet_lbl = format!("SHEET {}", opts.sheet_number.to_ascii_uppercase());
    let scale_factor = if w >= 200 { 2 } else { 1 };
    draw_bitmap_text_scaled(
        canvas,
        &mut sx,
        cy,
        &sheet_lbl,
        accent_col,
        max_x,
        scale_factor,
    );
    cy += if scale_factor == 2 { 22 } else { 14 };
    let scale_str = format!("SCALE {}", opts.scale_label.to_ascii_uppercase());
    draw_bitmap_text(canvas, lx, cy, &scale_str, ink_dark, max_x);
    cy += 14;
    draw_bitmap_text(
        canvas,
        lx,
        cy,
        &sanitize_ascii_label(&opts.sheet_title),
        ink_muted,
        max_x,
    );
    cy += 18;
    fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
    cy += 14;

    // 4. North Arrow + Graphic Scale Bar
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
    // Fill right half of arrow head for classic architectural North symbol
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

    // Metric Graphic Scale Bar derived from Floor Plan orthographic scale
    draw_bitmap_text(canvas, lx, cy, "GRAPHIC SCALE", ink_muted, max_x);
    cy += 12;
    let max_bar = f64::from(w.saturating_sub(28)).clamp(48.0, 180.0);
    let (bar_px, scale_txt) = pick_nice_scale_bar(plan_world_per_px, 40.0, max_bar)
        .map(|(_, px, lbl)| (px, lbl))
        .unwrap_or((80, "5M".to_string()));
    let bx = lx;
    let by = cy;
    stroke_rect(canvas, bx, by, bar_px.max(24), 8, 1, ink_dark);
    let segs = 4u32;
    let seg_w = (bar_px.max(24)) / segs;
    for s in 0..segs {
        if s % 2 == 0 {
            fill_rect(canvas, bx + s * seg_w, by, seg_w, 8, ink_dark);
        }
    }
    draw_bitmap_text(canvas, bx, by + 11, "0", ink_dark, max_x);
    let lbl_w = bitmap_text_width(&scale_txt, 1);
    draw_bitmap_text(
        canvas,
        (bx + bar_px).saturating_sub(lbl_w),
        by + 11,
        &scale_txt,
        ink_dark,
        max_x,
    );
    cy += 28;
    fill_rect(canvas, x + 8, cy, w.saturating_sub(16), 1, ink_mid);
    cy += 14;

    // 5. BIM Quantity Summary
    draw_bitmap_text(canvas, lx, cy, "BIM QUANTITIES", accent_col, max_x);
    cy += 16;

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
    let mut roofs = 0usize;
    for el in doc.elements.values() {
        match el {
            BimElement::Wall { .. } => walls += 1,
            BimElement::Slab { .. } => slabs += 1,
            BimElement::Column { .. } => cols += 1,
            BimElement::Opening { .. } => openings += 1,
            BimElement::Roof { .. } => roofs += 1,
            _ => {}
        }
    }

    let metrics = [
        format!("GFA:      {gfa:.1} M2"),
        format!("GLAZING:  {glazing:.1} M2"),
        format!("WWR:      {wwr_pct:.1}%"),
        format!("ELEMENTS: {}", doc.elements.len()),
        format!("WALLS:    {walls}"),
        format!("SLABS:    {slabs}"),
        format!("COLUMNS:  {cols}"),
        format!("OPENINGS: {openings}"),
        format!("ROOFS:    {roofs}"),
        format!("STORIES:  {}", doc.stories.len()),
        format!("REVISION: R{}", doc.revision),
    ];

    for line in metrics {
        if cy + 12 >= y + h.saturating_sub(36) {
            break;
        }
        draw_bitmap_text(canvas, lx, cy, &line, ink_dark, max_x);
        cy += 15;
    }

    // 6. Bottom archival footer stamp
    let foot_y = y + h.saturating_sub(32);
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

fn sanitize_ascii_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '/' | ':' | '#')
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "MIST PROJECT".to_string()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn draw_viewport_badge(img: &mut RgbaImage, x: u32, y: u32, label: &str, palette: &StylePalette) {
    let tw = bitmap_text_width(label, 1);
    let bw = tw + 14;
    let bh = 18;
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
    draw_bitmap_text(img, x + 7, y + 5, label, fg, x + bw.saturating_sub(2));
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
