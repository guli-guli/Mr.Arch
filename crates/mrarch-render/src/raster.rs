//! High-quality 2× SSAA software rasterizer producing 64px-aligned PNG bytes
//! across all 4 signature architectural NPR styles without hidden-line bleed.

use crate::camera::{
    clip_segment_near_plane_f64, clip_triangle_near_plane_f64,
    clip_triangle_near_plane_with_attr_f64, CameraFrame, CameraState, ContentViewport,
};
use crate::section::{clip_bodies_for_render, ClippedEdge, ClippedScene, ClippedTriangle};
use crate::style::{paper_grain_signed, StylePalette};
use crate::{RenderError, RenderOptions};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
use mrarch_core::{
    AlignedDims, BodyMesh, CameraPreset, EdgeKind, ElementCategory, NprStyle, SectionPlane, Vec2d,
    Vec3d,
};

/// Orientation of the reference CPlane grid and world axes in a rendered pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CPlaneOrientation {
    WorldXY,
    FrontXZ,
    RightYZ,
}

/// Configuration for rendering a single 2× SSAA architectural viewport pane into an `RgbaImage`.
#[derive(Debug, Clone)]
pub(crate) struct PaneRenderConfig {
    pub width: u32,
    pub height: u32,
    pub style: NprStyle,
    pub camera: CameraPreset,
    pub camera_state: Option<CameraState>,
    pub section: SectionPlane,
    pub show_grid: bool,
    pub show_axes: bool,
    pub show_shadows: bool,
    pub cplane: CPlaneOrientation,
    pub sun_direction: Vec3d,
    pub background_override: Option<[u8; 3]>,
}

/// Renders a single viewport pane with 2× SSAA and returns `(image, camera_frame, clipped_scene)`.
pub(crate) fn render_pane_rgba(
    bodies: &[BodyMesh],
    cfg: &PaneRenderConfig,
) -> (RgbaImage, CameraFrame, ClippedScene) {
    let mut palette = StylePalette::for_style(cfg.style);
    if let Some(bg) = cfg.background_override {
        palette.background = bg;
        palette.background_bottom = bg;
    }

    let scene = clip_bodies_for_render(bodies, &cfg.section);
    let aspect = f64::from(cfg.width.max(1)) / f64::from(cfg.height.max(1));
    let cam = if let Some(mut cs) = cfg.camera_state {
        cs.sanitize();
        cs
    } else {
        CameraState::from_preset(cfg.camera, scene.bbox, aspect)
    };
    let origin = scene.bbox.map(|b| b.center()).unwrap_or(cam.target);
    let frame = cam.build_frame(aspect, Some(origin));

    let ss: u32 = 2;
    let ss_w = cfg.width.max(1) * ss;
    let ss_h = cfg.height.max(1) * ss;
    let vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(ss_w),
        height: f64::from(ss_h),
    };

    let pixel_count = (ss_w as usize) * (ss_h as usize);
    let mut color_buf = vec![0u8; pixel_count * 3];
    let mut depth_buf = vec![f64::INFINITY; pixel_count];

    fill_background(&mut color_buf, ss_w, ss_h, &palette);

    if cfg.show_grid {
        draw_cplane_grid(
            &mut color_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            &scene,
            &palette,
            ss,
            cfg.cplane,
            cfg.show_axes,
        );
    } else if cfg.show_axes {
        draw_world_axes(
            &mut color_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            &scene,
            ss,
            cfg.cplane,
        );
    }

    let sun_dir = normalize_sun(cfg.sun_direction);
    if cfg.show_shadows && !scene.shadow_triangles.is_empty() {
        draw_ground_shadows(
            &mut color_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            &scene,
            sun_dir,
            &palette,
        );
    }

    let mut translucent: Vec<(f64, &ClippedTriangle)> = Vec::new();
    for tri in &scene.triangles {
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        if base[3] < 0.98 {
            let centroid = (tri.v[0] + tri.v[1] + tri.v[2]) / 3.0;
            let cam_z = frame.world_to_camera_f64(centroid).z;
            translucent.push((cam_z, tri));
            continue;
        }
        rasterize_surface_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            tri,
            base,
            sun_dir,
            scene.ground_z,
            &palette,
            0.0,
            true,
        );
    }

    let poche_rgb = resolve_poche_rgb_from_section(&palette, &cfg.section);
    for cap in &scene.poche_triangles {
        rasterize_poche_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            cap,
            poche_rgb,
            palette.poche_hatch_rgb,
        );
    }

    translucent.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, tri) in translucent {
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        rasterize_surface_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            tri,
            base,
            sun_dir,
            scene.ground_z,
            &palette,
            0.0,
            false,
        );
    }

    draw_all_edges(
        &mut color_buf,
        &depth_buf,
        ss_w,
        ss_h,
        &frame,
        vp,
        &scene.edges,
        &palette,
        ss as f32,
    );

    let mut img = RgbaImage::new(cfg.width.max(1), cfg.height.max(1));
    for y in 0..img.height() {
        let sy0 = (y * 2) as usize;
        let sy1 = sy0 + 1;
        for x in 0..img.width() {
            let sx0 = (x * 2) as usize;
            let sx1 = sx0 + 1;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            for &(sx, sy) in &[(sx0, sy0), (sx1, sy0), (sx0, sy1), (sx1, sy1)] {
                let idx = (sy * ss_w as usize + sx) * 3;
                r += u32::from(color_buf[idx]);
                g += u32::from(color_buf[idx + 1]);
                b += u32::from(color_buf[idx + 2]);
            }
            img.put_pixel(
                x,
                y,
                Rgba([(r / 4) as u8, (g / 4) as u8, (b / 4) as u8, 255]),
            );
        }
    }

    (img, frame, scene)
}

/// Renders architectural `BodyMesh`es into 64px-aligned PNG bytes using 2× SSAA.
pub fn render_png(bodies: &[BodyMesh], opts: &RenderOptions) -> Result<Vec<u8>, RenderError> {
    let (_, bytes) = render_png_with_dims(bodies, opts)?;
    Ok(bytes)
}

/// Renders architectural `BodyMesh`es into PNG bytes and returns the enforced `AlignedDims`.
pub fn render_png_with_dims(
    bodies: &[BodyMesh],
    opts: &RenderOptions,
) -> Result<(AlignedDims, Vec<u8>), RenderError> {
    let dims = AlignedDims::snap_to_64(opts.width, opts.height)?;
    let palette = StylePalette::for_style(opts.style);

    let scene = clip_bodies_for_render(bodies, &opts.section);
    let aspect = f64::from(dims.content_w) / f64::from(dims.content_h.max(1));
    let cam = if let Some(mut cs) = opts.camera_state {
        cs.sanitize();
        cs
    } else {
        CameraState::from_preset(opts.camera, scene.bbox, aspect)
    };
    let origin = scene.bbox.map(|b| b.center()).unwrap_or(cam.target);
    let frame = cam.build_frame(aspect, Some(origin));

    // 2× SSAA content buffer
    let ss: u32 = 2;
    let ss_w = dims.content_w * ss;
    let ss_h = dims.content_h * ss;
    let vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(ss_w),
        height: f64::from(ss_h),
    };

    let pixel_count = (ss_w as usize) * (ss_h as usize);
    let mut color_buf = vec![0u8; pixel_count * 3];
    let mut depth_buf = vec![f64::INFINITY; pixel_count];

    // 1. Background fill (with optional cyclorama gradient + subtle vellum grain)
    fill_background(&mut color_buf, ss_w, ss_h, &palette);

    // 2. Ground XY meter grid projected onto z = ground_z
    if opts.show_grid {
        draw_ground_grid(&mut color_buf, ss_w, ss_h, &frame, vp, &scene, &palette, ss);
    }

    // 3. Ground sun-shadow projection onto z = ground_z (section-clipped casters!)
    let sun_dir = normalize_sun(opts.sun_direction);
    if opts.show_shadows && !scene.shadow_triangles.is_empty() {
        draw_ground_shadows(
            &mut color_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            &scene,
            sun_dir,
            &palette,
        );
    }

    // 4a. Opaque architectural surface triangles
    let mut translucent: Vec<(f64, &ClippedTriangle)> = Vec::new();
    for tri in &scene.triangles {
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        if base[3] < 0.98 {
            let centroid = (tri.v[0] + tri.v[1] + tri.v[2]) / 3.0;
            let cam_z = frame.world_to_camera_f64(centroid).z;
            translucent.push((cam_z, tri));
            continue;
        }
        rasterize_surface_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            tri,
            base,
            sun_dir,
            scene.ground_z,
            &palette,
            0.0,
            true,
        );
    }

    // 4b. Watertight Poché section-cut cap triangles (drawn before edges so hidden lines never bleed!)
    let poche_rgb = resolve_poche_rgb(&palette, opts);
    for cap in &scene.poche_triangles {
        rasterize_poche_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            cap,
            poche_rgb,
            palette.poche_hatch_rgb,
        );
    }

    // 4c. Translucent glazing triangles sorted back-to-front (more negative cam_z = farther)
    translucent.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, tri) in translucent {
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        rasterize_surface_triangle(
            &mut color_buf,
            &mut depth_buf,
            ss_w,
            ss_h,
            &frame,
            vp,
            tri,
            base,
            sun_dir,
            scene.ground_z,
            &palette,
            0.0,
            false,
        );
    }

    // 5. Crisp architectural edges tested against unbiased opaque + Poché depth buffer
    draw_all_edges(
        &mut color_buf,
        &depth_buf,
        ss_w,
        ss_h,
        &frame,
        vp,
        &scene.edges,
        &palette,
        ss as f32,
    );

    // 6. Downsample 2× SSAA into centered content viewport inside 64px-aligned canvas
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

    for y in 0..dims.content_h {
        let sy0 = (y * 2) as usize;
        let sy1 = sy0 + 1;
        for x in 0..dims.content_w {
            let sx0 = (x * 2) as usize;
            let sx1 = sx0 + 1;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            for &(sx, sy) in &[(sx0, sy0), (sx1, sy0), (sx0, sy1), (sx1, sy1)] {
                let idx = (sy * ss_w as usize + sx) * 3;
                r += u32::from(color_buf[idx]);
                g += u32::from(color_buf[idx + 1]);
                b += u32::from(color_buf[idx + 2]);
            }
            canvas.put_pixel(
                dims.content_x + x,
                dims.content_y + y,
                Rgba([(r / 4) as u8, (g / 4) as u8, (b / 4) as u8, 255]),
            );
        }
    }

    // 7. Optional minimalist architectural title block & scale bar footer
    if opts.show_title_block && dims.content_w >= 192 && dims.content_h >= 128 {
        draw_title_block(&mut canvas, dims, &frame, opts, &palette);
    }

    // 8. Encode PNG
    let mut out = Vec::with_capacity((dims.canvas_w * dims.canvas_h) as usize);
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(
            canvas.as_raw(),
            dims.canvas_w,
            dims.canvas_h,
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| RenderError::Encode(e.to_string()))?;

    Ok((dims, out))
}

fn normalize_sun(sun: Vec3d) -> Vec3d {
    let mut s = if sun.is_finite() && sun.length_squared() > 1e-6 {
        sun.normalize()
    } else {
        Vec3d::new(0.55, -0.45, 0.70).normalize()
    };
    if s.z < 0.25 {
        s.z = 0.25;
        s = s.normalize();
    }
    s
}

fn resolve_poche_rgb_from_section(palette: &StylePalette, section: &SectionPlane) -> [u8; 3] {
    if palette.style == NprStyle::Blueprint {
        palette.poche_fill_rgb
    } else if section.poche_rgb != [42, 42, 44] {
        section.poche_rgb
    } else {
        palette.poche_fill_rgb
    }
}

fn resolve_poche_rgb(palette: &StylePalette, opts: &RenderOptions) -> [u8; 3] {
    resolve_poche_rgb_from_section(palette, &opts.section)
}

fn fill_background(buf: &mut [u8], w: u32, h: u32, palette: &StylePalette) {
    let top = palette.background;
    let bot = palette.background_bottom;
    let inv_h = 1.0 / (h.max(1) as f32);
    for y in 0..h {
        let t = (y as f32) * inv_h;
        let br = f32::from(top[0]) * (1.0 - t) + f32::from(bot[0]) * t;
        let bg = f32::from(top[1]) * (1.0 - t) + f32::from(bot[1]) * t;
        let bb = f32::from(top[2]) * (1.0 - t) + f32::from(bot[2]) * t;
        for x in 0..w {
            let grain = if palette.paper_grain > 0.0 {
                paper_grain_signed(x / 2, y / 2) * palette.paper_grain
            } else {
                0.0
            };
            let idx = ((y * w + x) as usize) * 3;
            buf[idx] = (br + grain).clamp(0.0, 255.0) as u8;
            buf[idx + 1] = (bg + grain).clamp(0.0, 255.0) as u8;
            buf[idx + 2] = (bb + grain).clamp(0.0, 255.0) as u8;
        }
    }
}

/// Computes ground XY meter grid extent and spacing (1m, 2m, or 5m).
pub(crate) fn compute_grid_lines(scene: &ClippedScene) -> (Vec<(Vec3d, Vec3d, bool)>, f64) {
    let (cx, cy, span) = if let Some(bb) = scene.bbox {
        let c = bb.center();
        let sz = bb.size();
        let s = sz.x.max(sz.y).max(4000.0);
        (c.x, c.y, s)
    } else {
        (0.0, 0.0, 10_000.0)
    };

    let step = if span > 40_000.0 {
        5000.0
    } else if span > 18_000.0 {
        2000.0
    } else {
        1000.0
    };
    let half = ((span * 0.85) / step).ceil().clamp(4.0, 18.0) * step;
    let cx_snap = (cx / step).round() * step;
    let cy_snap = (cy / step).round() * step;
    let min_x = cx_snap - half;
    let max_x = cx_snap + half;
    let min_y = cy_snap - half;
    let max_y = cy_snap + half;
    let gz = scene.ground_z;

    let mut lines = Vec::new();
    let count = ((max_x - min_x) / step).round() as i32;
    for i in 0..=count {
        let x = min_x + f64::from(i) * step;
        let major = (x / (step * 5.0)).fract().abs() < 1e-4;
        lines.push((Vec3d::new(x, min_y, gz), Vec3d::new(x, max_y, gz), major));
    }
    let count_y = ((max_y - min_y) / step).round() as i32;
    for j in 0..=count_y {
        let y = min_y + f64::from(j) * step;
        let major = (y / (step * 5.0)).fract().abs() < 1e-4;
        lines.push((Vec3d::new(min_x, y, gz), Vec3d::new(max_x, y, gz), major));
    }
    (lines, step)
}

#[allow(clippy::too_many_arguments)]
fn draw_cplane_grid(
    buf: &mut [u8],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    scene: &ClippedScene,
    palette: &StylePalette,
    ss: u32,
    cplane: CPlaneOrientation,
    show_axes: bool,
) {
    let lines = match cplane {
        CPlaneOrientation::WorldXY => compute_grid_lines(scene).0,
        CPlaneOrientation::FrontXZ | CPlaneOrientation::RightYZ => {
            compute_vertical_cplane_grid_lines(scene, cplane)
        }
    };
    for (a, b, major) in lines {
        let ca = frame.world_to_clip_f64(a);
        let cb = frame.world_to_clip_f64(b);
        let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (
            frame.clip_to_viewport(ca, vp),
            frame.clip_to_viewport(cb, vp),
        ) else {
            continue;
        };
        let width_px = (if major { 0.95 } else { 0.50 }) * (ss as f32);
        let alpha = if major {
            (palette.grid_alpha * 1.12).min(0.92)
        } else {
            palette.grid_alpha * 0.62
        };
        draw_line_untested(
            buf,
            w,
            h,
            pa.screen,
            pb.screen,
            palette.grid_rgb,
            alpha,
            width_px,
            palette.grid_dashed && !major,
            ss as f32,
        );
    }
    if show_axes {
        draw_world_axes(buf, w, h, frame, vp, scene, ss, cplane);
    }
}

fn compute_vertical_cplane_grid_lines(
    scene: &ClippedScene,
    cplane: CPlaneOrientation,
) -> Vec<(Vec3d, Vec3d, bool)> {
    let (center, span) = if let Some(bb) = scene.bbox {
        let sz = bb.size();
        (bb.center(), sz.x.max(sz.y).max(sz.z).max(4000.0))
    } else {
        (Vec3d::new(0.0, 0.0, 1500.0), 10_000.0)
    };
    let step = if span > 40_000.0 {
        5000.0
    } else if span > 18_000.0 {
        2000.0
    } else {
        1000.0
    };
    let half_h = ((span * 0.85) / step).ceil().clamp(4.0, 16.0) * step;
    let z_min = ((scene.ground_z - step) / step).floor() * step;
    let z_max = ((center.z + half_h * 0.75) / step).ceil() * step;

    let mut lines = Vec::new();
    match cplane {
        CPlaneOrientation::FrontXZ => {
            let cx = (center.x / step).round() * step;
            let x_min = cx - half_h;
            let x_max = cx + half_h;
            let y_plane = center.y;
            let nx = ((x_max - x_min) / step).round() as i32;
            for i in 0..=nx {
                let x = x_min + f64::from(i) * step;
                let major = (x / (step * 5.0)).fract().abs() < 1e-4;
                lines.push((
                    Vec3d::new(x, y_plane, z_min),
                    Vec3d::new(x, y_plane, z_max),
                    major,
                ));
            }
            let nz = ((z_max - z_min) / step).round() as i32;
            for k in 0..=nz {
                let z = z_min + f64::from(k) * step;
                let major = (z / (step * 5.0)).fract().abs() < 1e-4;
                lines.push((
                    Vec3d::new(x_min, y_plane, z),
                    Vec3d::new(x_max, y_plane, z),
                    major,
                ));
            }
        }
        CPlaneOrientation::RightYZ => {
            let cy = (center.y / step).round() * step;
            let y_min = cy - half_h;
            let y_max = cy + half_h;
            let x_plane = center.x;
            let ny = ((y_max - y_min) / step).round() as i32;
            for i in 0..=ny {
                let y = y_min + f64::from(i) * step;
                let major = (y / (step * 5.0)).fract().abs() < 1e-4;
                lines.push((
                    Vec3d::new(x_plane, y, z_min),
                    Vec3d::new(x_plane, y, z_max),
                    major,
                ));
            }
            let nz = ((z_max - z_min) / step).round() as i32;
            for k in 0..=nz {
                let z = z_min + f64::from(k) * step;
                let major = (z / (step * 5.0)).fract().abs() < 1e-4;
                lines.push((
                    Vec3d::new(x_plane, y_min, z),
                    Vec3d::new(x_plane, y_max, z),
                    major,
                ));
            }
        }
        CPlaneOrientation::WorldXY => {}
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn draw_world_axes(
    buf: &mut [u8],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    scene: &ClippedScene,
    ss: u32,
    cplane: CPlaneOrientation,
) {
    let span = scene
        .bbox
        .map(|bb| bb.size().x.max(bb.size().y).max(bb.size().z).max(4000.0))
        .unwrap_or(8000.0);
    let axis_len = (span * 0.9).max(3000.0);
    let gz = scene.ground_z;
    let center = scene.bbox.map(|b| b.center()).unwrap_or(Vec3d::ZERO);

    let red_x: [u8; 3] = [214, 64, 58];
    let green_y: [u8; 3] = [56, 168, 86];
    let blue_z: [u8; 3] = [66, 134, 232];

    let axes: Vec<(Vec3d, Vec3d, [u8; 3])> = match cplane {
        CPlaneOrientation::WorldXY => vec![
            (
                Vec3d::new(0.0, 0.0, gz),
                Vec3d::new(axis_len, 0.0, gz),
                red_x,
            ),
            (
                Vec3d::new(0.0, 0.0, gz),
                Vec3d::new(0.0, axis_len, gz),
                green_y,
            ),
        ],
        CPlaneOrientation::FrontXZ => vec![
            (
                Vec3d::new(0.0, center.y, gz),
                Vec3d::new(axis_len, center.y, gz),
                red_x,
            ),
            (
                Vec3d::new(0.0, center.y, gz),
                Vec3d::new(0.0, center.y, gz + axis_len * 0.65),
                blue_z,
            ),
        ],
        CPlaneOrientation::RightYZ => vec![
            (
                Vec3d::new(center.x, 0.0, gz),
                Vec3d::new(center.x, axis_len, gz),
                green_y,
            ),
            (
                Vec3d::new(center.x, 0.0, gz),
                Vec3d::new(center.x, 0.0, gz + axis_len * 0.65),
                blue_z,
            ),
        ],
    };

    for (a, b, rgb) in axes {
        let ca = frame.world_to_clip_f64(a);
        let cb = frame.world_to_clip_f64(b);
        let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (
            frame.clip_to_viewport(ca, vp),
            frame.clip_to_viewport(cb, vp),
        ) else {
            continue;
        };
        draw_line_untested(
            buf,
            w,
            h,
            pa.screen,
            pb.screen,
            rgb,
            0.88,
            1.45 * (ss as f32),
            false,
            ss as f32,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ground_grid(
    buf: &mut [u8],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    scene: &ClippedScene,
    palette: &StylePalette,
    ss: u32,
) {
    let (lines, _) = compute_grid_lines(scene);
    for (a, b, major) in lines {
        let ca = frame.world_to_clip_f64(a);
        let cb = frame.world_to_clip_f64(b);
        let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (
            frame.clip_to_viewport(ca, vp),
            frame.clip_to_viewport(cb, vp),
        ) else {
            continue;
        };
        let width_px = (if major { 0.9 } else { 0.55 }) * (ss as f32);
        let alpha = if major {
            (palette.grid_alpha * 1.15).min(0.95)
        } else {
            palette.grid_alpha * 0.72
        };
        draw_line_untested(
            buf,
            w,
            h,
            pa.screen,
            pb.screen,
            palette.grid_rgb,
            alpha,
            width_px,
            palette.grid_dashed,
            ss as f32,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ground_shadows(
    buf: &mut [u8],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    scene: &ClippedScene,
    sun_dir: Vec3d,
    palette: &StylePalette,
) {
    let mut mask = vec![0u8; (w as usize) * (h as usize)];
    let gz = scene.ground_z;
    let inv_sz = 1.0 / sun_dir.z.max(0.25);

    for tri in &scene.shadow_triangles {
        // Project vertices above ground_z onto z = ground_z along -sun_dir
        let proj = [
            project_shadow_pt(tri[0], gz, sun_dir, inv_sz),
            project_shadow_pt(tri[1], gz, sun_dir, inv_sz),
            project_shadow_pt(tri[2], gz, sun_dir, inv_sz),
        ];
        let clip_tri = [
            frame.world_to_clip_f64(proj[0]),
            frame.world_to_clip_f64(proj[1]),
            frame.world_to_clip_f64(proj[2]),
        ];
        for ctri in clip_triangle_near_plane_f64(clip_tri, 1e-4) {
            let (Some(p0), Some(p1), Some(p2)) = (
                frame.clip_to_viewport(ctri[0], vp),
                frame.clip_to_viewport(ctri[1], vp),
                frame.clip_to_viewport(ctri[2], vp),
            ) else {
                continue;
            };
            rasterize_mask_triangle(&mut mask, w, h, p0.screen, p1.screen, p2.screen);
        }
    }

    if palette.shadow_soft {
        blur_mask_box3(&mut mask, w, h);
        blur_mask_box3(&mut mask, w, h);
    }

    let sr = f32::from(palette.shadow_rgb[0]);
    let sg = f32::from(palette.shadow_rgb[1]);
    let sb = f32::from(palette.shadow_rgb[2]);
    let max_a = palette.shadow_alpha;

    for (i, &m) in mask.iter().enumerate() {
        if m == 0 {
            continue;
        }
        let a = (f32::from(m) / 255.0) * max_a;
        let inv_a = 1.0 - a;
        let idx = i * 3;
        buf[idx] = (f32::from(buf[idx]) * inv_a + sr * a).clamp(0.0, 255.0) as u8;
        buf[idx + 1] = (f32::from(buf[idx + 1]) * inv_a + sg * a).clamp(0.0, 255.0) as u8;
        buf[idx + 2] = (f32::from(buf[idx + 2]) * inv_a + sb * a).clamp(0.0, 255.0) as u8;
    }
}

#[inline]
fn project_shadow_pt(p: Vec3d, ground_z: f64, sun_dir: Vec3d, inv_sz: f64) -> Vec3d {
    let dz = (p.z - ground_z).max(0.0);
    let t = dz * inv_sz;
    Vec3d::new(p.x - sun_dir.x * t, p.y - sun_dir.y * t, ground_z)
}

fn rasterize_mask_triangle(mask: &mut [u8], w: u32, h: u32, a: Vec2d, b: Vec2d, c: Vec2d) {
    let area = edge_fn(a, b, c);
    if area.abs() < 1e-4 {
        return;
    }
    let (v0, v1, v2, inv_area) = if area > 0.0 {
        (a, b, c, 1.0 / area)
    } else {
        (a, c, b, -1.0 / area)
    };
    let min_x = v0.x.min(v1.x).min(v2.x).floor().max(0.0) as i32;
    let max_x = v0.x.max(v1.x).max(v2.x).ceil().min(f64::from(w) - 1.0) as i32;
    let min_y = v0.y.min(v1.y).min(v2.y).floor().max(0.0) as i32;
    let max_y = v0.y.max(v1.y).max(v2.y).ceil().min(f64::from(h) - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }
    for py in min_y..=max_y {
        let p_y = f64::from(py) + 0.5;
        let row = (py as usize) * (w as usize);
        for px in min_x..=max_x {
            let p = Vec2d::new(f64::from(px) + 0.5, p_y);
            let w0 = edge_fn(v1, v2, p) * inv_area;
            let w1 = edge_fn(v2, v0, p) * inv_area;
            let w2 = edge_fn(v0, v1, p) * inv_area;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                mask[row + px as usize] = 255;
            }
        }
    }
}

fn blur_mask_box3(mask: &mut [u8], w: u32, h: u32) {
    let w_usize = w as usize;
    let h_usize = h as usize;
    if w_usize < 3 || h_usize < 3 {
        return;
    }
    let mut tmp = vec![0u8; mask.len()];
    // Horizontal pass
    for y in 0..h_usize {
        let row = y * w_usize;
        for x in 1..(w_usize - 1) {
            let sum = u16::from(mask[row + x - 1])
                + u16::from(mask[row + x])
                + u16::from(mask[row + x + 1]);
            tmp[row + x] = (sum / 3) as u8;
        }
    }
    // Vertical pass
    for y in 1..(h_usize - 1) {
        let row = y * w_usize;
        for x in 1..(w_usize - 1) {
            let sum = u16::from(tmp[row - w_usize + x])
                + u16::from(tmp[row + x])
                + u16::from(tmp[row + w_usize + x]);
            mask[row + x] = (sum / 3) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_surface_triangle(
    color_buf: &mut [u8],
    depth_buf: &mut [f64],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    tri: &ClippedTriangle,
    base_rgba: [f32; 4],
    sun_dir: Vec3d,
    ground_z: f64,
    palette: &StylePalette,
    depth_bias: f64,
    write_depth: bool,
) {
    let clip_in = [
        (frame.world_to_clip_f64(tri.v[0]), tri.v[0].z),
        (frame.world_to_clip_f64(tri.v[1]), tri.v[1].z),
        (frame.world_to_clip_f64(tri.v[2]), tri.v[2].z),
    ];

    // Precompute face shading base (directional sun + sky hemisphere)
    let n = tri.normal.normalize_or(Vec3d::Z);
    let ndotl = n.dot(sun_dir).clamp(0.0, 1.0) as f32;
    let back_fill = (-n.dot(sun_dir)).clamp(0.0, 1.0) as f32;
    let hemi = (n.z * 0.5 + 0.5).clamp(0.0, 1.0) as f32;

    let diffuse = (1.0 - palette.sun_contrast)
        + palette.sun_contrast * (0.28 + 0.72 * ndotl + 0.14 * back_fill);
    let sky_mix = (0.35 + 0.65 * ndotl).clamp(0.0, 1.0);
    let tint_r = palette.sky_tint[0] * (1.0 - sky_mix) + palette.sun_tint[0] * sky_mix;
    let tint_g = palette.sky_tint[1] * (1.0 - sky_mix) + palette.sun_tint[1] * sky_mix;
    let tint_b = palette.sky_tint[2] * (1.0 - sky_mix) + palette.sun_tint[2] * sky_mix;
    let hemi_scale = 0.88 + 0.12 * hemi;

    let shaded_r = base_rgba[0] * diffuse * tint_r * hemi_scale * 255.0;
    let shaded_g = base_rgba[1] * diffuse * tint_g * hemi_scale * 255.0;
    let shaded_b = base_rgba[2] * diffuse * tint_b * hemi_scale * 255.0;
    let alpha = base_rgba[3];

    let avg_z = (tri.v[0].z + tri.v[1].z + tri.v[2].z) / 3.0;

    let clipped = clip_triangle_near_plane_with_attr_f64(clip_in, 1e-4);
    for ctri in clipped {
        let (Some(p0), Some(p1), Some(p2)) = (
            frame.clip_to_viewport(ctri[0].0, vp),
            frame.clip_to_viewport(ctri[1].0, vp),
            frame.clip_to_viewport(ctri[2].0, vp),
        ) else {
            continue;
        };

        let area = edge_fn(p0.screen, p1.screen, p2.screen);
        if area.abs() < 1e-4 {
            continue;
        }
        let (s0, s1, s2, d0, d1, d2, z0, z1, z2, iw0, iw1, iw2, inv_area) = if area > 0.0 {
            (
                p0.screen,
                p1.screen,
                p2.screen,
                p0.depth01,
                p1.depth01,
                p2.depth01,
                ctri[0].1,
                ctri[1].1,
                ctri[2].1,
                p0.inv_w,
                p1.inv_w,
                p2.inv_w,
                1.0 / area,
            )
        } else {
            (
                p0.screen,
                p2.screen,
                p1.screen,
                p0.depth01,
                p2.depth01,
                p1.depth01,
                ctri[0].1,
                ctri[2].1,
                ctri[1].1,
                p0.inv_w,
                p2.inv_w,
                p1.inv_w,
                -1.0 / area,
            )
        };

        let min_x = s0.x.min(s1.x).min(s2.x).floor().max(0.0) as i32;
        let max_x = s0.x.max(s1.x).max(s2.x).ceil().min(f64::from(w) - 1.0) as i32;
        let min_y = s0.y.min(s1.y).min(s2.y).floor().max(0.0) as i32;
        let max_y = s0.y.max(s1.y).max(s2.y).ceil().min(f64::from(h) - 1.0) as i32;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let is_glazing = tri.category == ElementCategory::Glazing;

        for py in min_y..=max_y {
            let p_y = f64::from(py) + 0.5;
            let row = (py as usize) * (w as usize);
            for px in min_x..=max_x {
                let p = Vec2d::new(f64::from(px) + 0.5, p_y);
                let w0 = edge_fn(s1, s2, p) * inv_area;
                let w1 = edge_fn(s2, s0, p) * inv_area;
                let w2 = edge_fn(s0, s1, p) * inv_area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }

                // Perspective-correct depth & world-Z interpolation
                let inv_w_interp = w0 * iw0 + w1 * iw1 + w2 * iw2;
                let depth = w0 * d0 + w1 * d1 + w2 * d2 - depth_bias;
                if !depth.is_finite() || !(0.0..=1.0).contains(&depth) {
                    continue;
                }
                let pidx = row + px as usize;
                if depth > depth_buf[pidx] {
                    continue;
                }

                let world_z = if inv_w_interp.abs() > 1e-12 {
                    (w0 * z0 * iw0 + w1 * z1 * iw1 + w2 * z2 * iw2) / inv_w_interp
                } else {
                    avg_z
                };
                let height_above_ground = (world_z - ground_z).max(0.0) as f32;
                let contact_ao = if palette.contact_ao_strength > 0.0 && !is_glazing {
                    1.0 - palette.contact_ao_strength * (-height_above_ground / 380.0).exp()
                } else {
                    1.0
                };
                let grain = if palette.paper_grain > 0.0 {
                    paper_grain_signed((px as u32) / 2, (py as u32) / 2)
                        * palette.paper_grain
                        * 0.65
                } else {
                    0.0
                };

                let r = (shaded_r * contact_ao + grain).clamp(0.0, 255.0);
                let g = (shaded_g * contact_ao + grain).clamp(0.0, 255.0);
                let b = (shaded_b * contact_ao + grain).clamp(0.0, 255.0);

                let cidx = pidx * 3;
                if write_depth {
                    depth_buf[pidx] = depth;
                    color_buf[cidx] = r as u8;
                    color_buf[cidx + 1] = g as u8;
                    color_buf[cidx + 2] = b as u8;
                } else {
                    // Translucent glazing blend
                    let inv_a = 1.0 - alpha;
                    color_buf[cidx] =
                        (f32::from(color_buf[cidx]) * inv_a + r * alpha).clamp(0.0, 255.0) as u8;
                    color_buf[cidx + 1] = (f32::from(color_buf[cidx + 1]) * inv_a + g * alpha)
                        .clamp(0.0, 255.0) as u8;
                    color_buf[cidx + 2] = (f32::from(color_buf[cidx + 2]) * inv_a + b * alpha)
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_poche_triangle(
    color_buf: &mut [u8],
    depth_buf: &mut [f64],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    tri: &ClippedTriangle,
    fill_rgb: [u8; 3],
    hatch_rgb: Option<[u8; 3]>,
) {
    let clip_in = [
        frame.world_to_clip_f64(tri.v[0]),
        frame.world_to_clip_f64(tri.v[1]),
        frame.world_to_clip_f64(tri.v[2]),
    ];

    for ctri in clip_triangle_near_plane_f64(clip_in, 1e-4) {
        let (Some(p0), Some(p1), Some(p2)) = (
            frame.clip_to_viewport(ctri[0], vp),
            frame.clip_to_viewport(ctri[1], vp),
            frame.clip_to_viewport(ctri[2], vp),
        ) else {
            continue;
        };

        let area = edge_fn(p0.screen, p1.screen, p2.screen);
        if area.abs() < 1e-4 {
            continue;
        }
        let (s0, s1, s2, d0, d1, d2, inv_area) = if area > 0.0 {
            (
                p0.screen,
                p1.screen,
                p2.screen,
                p0.depth01,
                p1.depth01,
                p2.depth01,
                1.0 / area,
            )
        } else {
            (
                p0.screen,
                p2.screen,
                p1.screen,
                p0.depth01,
                p2.depth01,
                p1.depth01,
                -1.0 / area,
            )
        };

        let min_x = s0.x.min(s1.x).min(s2.x).floor().max(0.0) as i32;
        let max_x = s0.x.max(s1.x).max(s2.x).ceil().min(f64::from(w) - 1.0) as i32;
        let min_y = s0.y.min(s1.y).min(s2.y).floor().max(0.0) as i32;
        let max_y = s0.y.max(s1.y).max(s2.y).ceil().min(f64::from(h) - 1.0) as i32;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        for py in min_y..=max_y {
            let p_y = f64::from(py) + 0.5;
            let row = (py as usize) * (w as usize);
            for px in min_x..=max_x {
                let p = Vec2d::new(f64::from(px) + 0.5, p_y);
                let w0 = edge_fn(s1, s2, p) * inv_area;
                let w1 = edge_fn(s2, s0, p) * inv_area;
                let w2 = edge_fn(s0, s1, p) * inv_area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                // Preserve exact cut-plane depth with minimal coplanar tie-break (1e-7)
                // so foreground surfaces always occlude Poché caps behind them.
                let depth = w0 * d0 + w1 * d1 + w2 * d2 - 1.0e-7;
                if !depth.is_finite() || !(0.0..=1.0).contains(&depth) {
                    continue;
                }
                let pidx = row + px as usize;
                if depth > depth_buf[pidx] {
                    continue;
                }
                depth_buf[pidx] = depth;
                let rgb = if let Some(h_rgb) = hatch_rgb {
                    if ((px + py) % 10) < 3 {
                        h_rgb
                    } else {
                        fill_rgb
                    }
                } else {
                    fill_rgb
                };
                let cidx = pidx * 3;
                color_buf[cidx] = rgb[0];
                color_buf[cidx + 1] = rgb[1];
                color_buf[cidx + 2] = rgb[2];
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EdgeTier {
    Isocurve = 0,
    Crease = 1,
    Boundary = 2,
    Silhouette = 3,
    SectionCut = 4,
}

pub(crate) fn classify_edge_tier(edge: &ClippedEdge, frame: &CameraFrame) -> Option<EdgeTier> {
    match edge.kind {
        EdgeKind::SectionCut => Some(EdgeTier::SectionCut),
        EdgeKind::Boundary => Some(EdgeTier::Boundary),
        EdgeKind::Isocurve => {
            if let (Some(na), None) = (edge.normal_a, edge.normal_b) {
                let mid = (edge.a + edge.b) * 0.5;
                let view = frame.view_dir_toward_camera(mid);
                if na.dot(view) < -0.05 {
                    return None;
                }
            }
            Some(EdgeTier::Isocurve)
        }
        EdgeKind::GridLine => Some(EdgeTier::Crease),
        EdgeKind::SharpCrease => {
            if let (Some(na), Some(nb)) = (edge.normal_a, edge.normal_b) {
                let mid = (edge.a + edge.b) * 0.5;
                let view = frame.view_dir_toward_camera(mid);
                let fa = na.dot(view);
                let fb = nb.dot(view);
                if (fa >= -1e-4 && fb <= 1e-4) || (fb >= -1e-4 && fa <= 1e-4) {
                    return Some(EdgeTier::Silhouette);
                }
                // Suppress smooth curved surface interior facet seams (e.g. 24-seg circular columns)
                if na.dot(nb) > 0.85 {
                    return None;
                }
            }
            Some(EdgeTier::Crease)
        }
    }
}

/// Precision-based depth-buffer tie-break tolerance derived from camera clip-plane ratio
/// rather than a large fixed constant, keeping sub-millimeter hidden edges occluded even on
/// wide architectural depth ranges.
#[inline]
pub(crate) fn projected_depth_precision_tol(frame: &CameraFrame, tier: EdgeTier) -> f64 {
    let depth_ratio = (frame.far / frame.near.max(1.0)).clamp(1.0, 1.0e6);
    let base = (depth_ratio * 2.0e-12).clamp(1.0e-9, 5.0e-8);
    match tier {
        // Poché caps apply a 1e-7 tie-break offset, so section-cut borders sit just above it
        EdgeTier::SectionCut => base.max(2.5e-7),
        EdgeTier::Isocurve => base,
        EdgeTier::Silhouette | EdgeTier::Boundary | EdgeTier::Crease => base.max(5.0e-8),
    }
}

/// Computes local screen-space depth gradient `(gx + gy)` using min(|fwd|, |bwd|)
/// so silhouette discontinuities never inflate coplanar edge depth tolerances.
#[inline]
pub(crate) fn local_depth_slope(
    depth_buf: &[f64],
    w: usize,
    h: usize,
    px: usize,
    py: usize,
) -> f64 {
    let d = depth_buf[py * w + px];
    if !d.is_finite() {
        return 0.0;
    }
    let dx_l = if px > 0 {
        let dl = depth_buf[py * w + px - 1];
        if dl.is_finite() {
            (d - dl).abs()
        } else {
            f64::INFINITY
        }
    } else {
        f64::INFINITY
    };
    let dx_r = if px + 1 < w {
        let dr = depth_buf[py * w + px + 1];
        if dr.is_finite() {
            (dr - d).abs()
        } else {
            f64::INFINITY
        }
    } else {
        f64::INFINITY
    };
    let gx = dx_l.min(dx_r);
    let gx = if gx.is_finite() { gx } else { 0.0 };

    let dy_u = if py > 0 {
        let du = depth_buf[(py - 1) * w + px];
        if du.is_finite() {
            (d - du).abs()
        } else {
            f64::INFINITY
        }
    } else {
        f64::INFINITY
    };
    let dy_d = if py + 1 < h {
        let dd = depth_buf[(py + 1) * w + px];
        if dd.is_finite() {
            (dd - d).abs()
        } else {
            f64::INFINITY
        }
    } else {
        f64::INFINITY
    };
    let gy = dy_u.min(dy_d);
    let gy = if gy.is_finite() { gy } else { 0.0 };

    (gx + gy).min(5.0e-4)
}

#[allow(clippy::too_many_arguments)]
fn draw_all_edges(
    color_buf: &mut [u8],
    depth_buf: &[f64],
    w: u32,
    h: u32,
    frame: &CameraFrame,
    vp: ContentViewport,
    edges: &[ClippedEdge],
    palette: &StylePalette,
    ss: f32,
) {
    // Draw lower tiers first so Silhouettes and SectionCuts cleanly overlay creases
    let mut classified: Vec<(EdgeTier, &ClippedEdge)> = edges
        .iter()
        .filter_map(|e| classify_edge_tier(e, frame).map(|t| (t, e)))
        .collect();
    classified.sort_by_key(|(tier, _)| *tier);

    let has_isocurves = classified
        .iter()
        .any(|(tier, _)| *tier == EdgeTier::Isocurve);
    let mut iso_cov: Vec<f32> = if has_isocurves {
        vec![0.0_f32; (w as usize) * (h as usize)]
    } else {
        Vec::new()
    };
    let mut iso_composited = !has_isocurves;

    for (tier, edge) in classified {
        // Composite accumulated Isocurve max-coverage once before drawing higher tiers
        if !iso_composited && tier != EdgeTier::Isocurve {
            composite_coverage_buffer(
                color_buf,
                &iso_cov,
                palette.isocurve_rgb,
                palette.isocurve_alpha,
            );
            iso_composited = true;
        }

        let ca = frame.world_to_clip_f64(edge.a);
        let cb = frame.world_to_clip_f64(edge.b);
        let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (
            frame.clip_to_viewport(ca, vp),
            frame.clip_to_viewport(cb, vp),
        ) else {
            continue;
        };

        let base_tol = projected_depth_precision_tol(frame, tier);
        if tier == EdgeTier::Isocurve {
            accumulate_depth_tested_capsule_cov(
                &mut iso_cov,
                depth_buf,
                w,
                h,
                pa.screen,
                pb.screen,
                pa.depth01,
                pb.depth01,
                palette.isocurve_px * ss,
                base_tol,
            );
            continue;
        }

        let (rgb, width_px, alpha) = match tier {
            EdgeTier::SectionCut => (palette.section_cut_rgb, palette.section_cut_px * ss, 1.0),
            EdgeTier::Silhouette => (palette.silhouette_rgb, palette.silhouette_px * ss, 1.0),
            EdgeTier::Boundary => (palette.boundary_rgb, palette.boundary_px * ss, 1.0),
            EdgeTier::Crease => (palette.crease_rgb, palette.crease_px * ss, 1.0),
            EdgeTier::Isocurve => unreachable!(),
        };

        draw_depth_tested_capsule(
            color_buf, depth_buf, w, h, pa.screen, pb.screen, pa.depth01, pb.depth01, rgb, alpha,
            width_px, base_tol,
        );

        // InkWashAo expressive hand-inked micro corner overshoot ticks
        if palette.overshoot_px > 0.0 && matches!(tier, EdgeTier::Silhouette | EdgeTier::Crease) {
            let dir = pb.screen - pa.screen;
            let len = dir.length();
            if len > 10.0 * f64::from(ss) {
                let u = dir / len;
                let ov = f64::from(palette.overshoot_px * ss);
                let a_ext = pa.screen - u * ov;
                let b_ext = pb.screen + u * ov;
                draw_depth_tested_capsule(
                    color_buf,
                    depth_buf,
                    w,
                    h,
                    a_ext,
                    pa.screen,
                    pa.depth01,
                    pa.depth01,
                    rgb,
                    0.48,
                    (width_px * 0.72).max(1.0),
                    base_tol,
                );
                draw_depth_tested_capsule(
                    color_buf,
                    depth_buf,
                    w,
                    h,
                    pb.screen,
                    b_ext,
                    pb.depth01,
                    pb.depth01,
                    rgb,
                    0.48,
                    (width_px * 0.72).max(1.0),
                    base_tol,
                );
            }
        }
    }

    if !iso_composited {
        composite_coverage_buffer(
            color_buf,
            &iso_cov,
            palette.isocurve_rgb,
            palette.isocurve_alpha,
        );
    }
}

fn composite_coverage_buffer(color_buf: &mut [u8], cov_buf: &[f32], rgb: [u8; 3], base_alpha: f32) {
    for (pidx, &cov) in cov_buf.iter().enumerate() {
        if cov <= 0.0 {
            continue;
        }
        let a_final = (cov * base_alpha).clamp(0.0, 1.0);
        let inv_a = 1.0 - a_final;
        let cidx = pidx * 3;
        color_buf[cidx] = (f32::from(color_buf[cidx]) * inv_a + f32::from(rgb[0]) * a_final)
            .clamp(0.0, 255.0) as u8;
        color_buf[cidx + 1] = (f32::from(color_buf[cidx + 1]) * inv_a + f32::from(rgb[1]) * a_final)
            .clamp(0.0, 255.0) as u8;
        color_buf[cidx + 2] = (f32::from(color_buf[cidx + 2]) * inv_a + f32::from(rgb[2]) * a_final)
            .clamp(0.0, 255.0) as u8;
    }
}

/// Accumulates depth-tested anti-aliased capsule coverage into a per-pixel `max_cov` buffer so
/// multi-segment translucent curves (e.g. NURBS `EdgeKind::Isocurve`) composite in a single pass
/// without double-blended vertex beading.
#[allow(clippy::too_many_arguments)]
fn accumulate_depth_tested_capsule_cov(
    cov_buf: &mut [f32],
    depth_buf: &[f64],
    w: u32,
    h: u32,
    a: Vec2d,
    b: Vec2d,
    da: f64,
    db: f64,
    width_px: f32,
    base_tol: f64,
) {
    let radius = f64::from((width_px * 0.5).max(0.5));
    let pad = radius + 1.5;
    let ix0 = (a.x.min(b.x) - pad).floor().max(0.0) as i32;
    let ix1 = (a.x.max(b.x) + pad).ceil().min(f64::from(w) - 1.0) as i32;
    let iy0 = (a.y.min(b.y) - pad).floor().max(0.0) as i32;
    let iy1 = (a.y.max(b.y) + pad).ceil().min(f64::from(h) - 1.0) as i32;
    if ix0 > ix1 || iy0 > iy1 {
        return;
    }

    let ab = b - a;
    let ab_len2 = ab.length_squared();
    let w_usize = w as usize;
    let h_usize = h as usize;

    for py in iy0..=iy1 {
        let p_y = f64::from(py) + 0.5;
        let row = (py as usize) * w_usize;
        for px in ix0..=ix1 {
            let p = Vec2d::new(f64::from(px) + 0.5, p_y);
            let t = if ab_len2 > 1e-8 {
                ((p - a).dot(ab) / ab_len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let closest = a + ab * t;
            let dist = (p - closest).length();
            let cov = (radius + 0.65 - dist).clamp(0.0, 1.0) as f32;
            if cov <= 0.0 {
                continue;
            }
            let edge_depth = da + (db - da) * t;
            let pidx = row + px as usize;
            let slope = local_depth_slope(depth_buf, w_usize, h_usize, px as usize, py as usize);
            let tol = base_tol + slope * (dist + 0.5);
            if edge_depth > depth_buf[pidx] + tol {
                continue;
            }
            if cov > cov_buf[pidx] {
                cov_buf[pidx] = cov;
            }
        }
    }
}

/// Anti-aliased thick SDF capsule stroke tested per-sample against the unbiased `f64` depth buffer
/// using slope-scaled local tolerance (eliminating hidden-line bleed even in tight perspective views).
#[allow(clippy::too_many_arguments)]
fn draw_depth_tested_capsule(
    color_buf: &mut [u8],
    depth_buf: &[f64],
    w: u32,
    h: u32,
    a: Vec2d,
    b: Vec2d,
    da: f64,
    db: f64,
    rgb: [u8; 3],
    base_alpha: f32,
    width_px: f32,
    base_tol: f64,
) {
    let radius = f64::from((width_px * 0.5).max(0.5));
    let pad = radius + 1.5;
    let min_x = a.x.min(b.x) - pad;
    let max_x = a.x.max(b.x) + pad;
    let min_y = a.y.min(b.y) - pad;
    let max_y = a.y.max(b.y) + pad;

    let ix0 = min_x.floor().max(0.0) as i32;
    let ix1 = max_x.ceil().min(f64::from(w) - 1.0) as i32;
    let iy0 = min_y.floor().max(0.0) as i32;
    let iy1 = max_y.ceil().min(f64::from(h) - 1.0) as i32;
    if ix0 > ix1 || iy0 > iy1 {
        return;
    }

    let ab = b - a;
    let ab_len2 = ab.length_squared();
    let w_usize = w as usize;
    let h_usize = h as usize;

    for py in iy0..=iy1 {
        let p_y = f64::from(py) + 0.5;
        let row = (py as usize) * w_usize;
        for px in ix0..=ix1 {
            let p = Vec2d::new(f64::from(px) + 0.5, p_y);
            let t = if ab_len2 > 1e-8 {
                ((p - a).dot(ab) / ab_len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let closest = a + ab * t;
            let dist = (p - closest).length();
            let cov = (radius + 0.65 - dist).clamp(0.0, 1.0) as f32;
            if cov <= 0.0 {
                continue;
            }
            let edge_depth = da + (db - da) * t;
            let pidx = row + px as usize;
            let slope = local_depth_slope(depth_buf, w_usize, h_usize, px as usize, py as usize);
            let tol = base_tol + slope * (dist + 0.5);
            if edge_depth > depth_buf[pidx] + tol {
                continue;
            }
            let a_final = cov * base_alpha;
            let inv_a = 1.0 - a_final;
            let cidx = pidx * 3;
            color_buf[cidx] = (f32::from(color_buf[cidx]) * inv_a + f32::from(rgb[0]) * a_final)
                .clamp(0.0, 255.0) as u8;
            color_buf[cidx + 1] = (f32::from(color_buf[cidx + 1]) * inv_a
                + f32::from(rgb[1]) * a_final)
                .clamp(0.0, 255.0) as u8;
            color_buf[cidx + 2] = (f32::from(color_buf[cidx + 2]) * inv_a
                + f32::from(rgb[2]) * a_final)
                .clamp(0.0, 255.0) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line_untested(
    color_buf: &mut [u8],
    w: u32,
    h: u32,
    a: Vec2d,
    b: Vec2d,
    rgb: [u8; 3],
    base_alpha: f32,
    width_px: f32,
    dashed: bool,
    ss: f32,
) {
    let radius = f64::from((width_px * 0.5).max(0.45));
    let pad = radius + 1.2;
    let ix0 = (a.x.min(b.x) - pad).floor().max(0.0) as i32;
    let ix1 = (a.x.max(b.x) + pad).ceil().min(f64::from(w) - 1.0) as i32;
    let iy0 = (a.y.min(b.y) - pad).floor().max(0.0) as i32;
    let iy1 = (a.y.max(b.y) + pad).ceil().min(f64::from(h) - 1.0) as i32;
    if ix0 > ix1 || iy0 > iy1 {
        return;
    }

    let ab = b - a;
    let ab_len2 = ab.length_squared();
    let ab_len = ab_len2.sqrt();
    let dash_period = f64::from(10.0 * ss);
    let dash_on = f64::from(5.5 * ss);

    for py in iy0..=iy1 {
        let p_y = f64::from(py) + 0.5;
        let row = (py as usize) * (w as usize);
        for px in ix0..=ix1 {
            let p = Vec2d::new(f64::from(px) + 0.5, p_y);
            let t = if ab_len2 > 1e-8 {
                ((p - a).dot(ab) / ab_len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if dashed && (t * ab_len).rem_euclid(dash_period) > dash_on {
                continue;
            }
            let closest = a + ab * t;
            let dist = (p - closest).length();
            let cov = (radius + 0.6 - dist).clamp(0.0, 1.0) as f32;
            if cov <= 0.0 {
                continue;
            }
            let a_final = cov * base_alpha;
            let inv_a = 1.0 - a_final;
            let cidx = (row + px as usize) * 3;
            color_buf[cidx] = (f32::from(color_buf[cidx]) * inv_a + f32::from(rgb[0]) * a_final)
                .clamp(0.0, 255.0) as u8;
            color_buf[cidx + 1] = (f32::from(color_buf[cidx + 1]) * inv_a
                + f32::from(rgb[1]) * a_final)
                .clamp(0.0, 255.0) as u8;
            color_buf[cidx + 2] = (f32::from(color_buf[cidx + 2]) * inv_a
                + f32::from(rgb[2]) * a_final)
                .clamp(0.0, 255.0) as u8;
        }
    }
}

#[inline]
fn edge_fn(a: Vec2d, b: Vec2d, c: Vec2d) -> f64 {
    (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x)
}

/// Draws a minimalist architectural title block and metric graphic scale bar along the bottom edge.
fn draw_title_block(
    img: &mut RgbaImage,
    dims: AlignedDims,
    frame: &CameraFrame,
    opts: &RenderOptions,
    palette: &StylePalette,
) {
    let bar_h = 26u32.min(dims.content_h / 6);
    let x0 = dims.content_x;
    let y0 = dims.content_y + dims.content_h - bar_h;
    let x1 = dims.content_x + dims.content_w;
    let y1 = dims.content_y + dims.content_h;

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

    for y in y0..y1 {
        for x in x0..x1 {
            if y == y0 {
                img.put_pixel(x, y, rule);
            } else {
                img.put_pixel(x, y, bg);
            }
        }
    }

    // Metric graphic scale bar on the right — orthographic projections ONLY
    // (perspective foreshortening has no single global scale across depth).
    let mut title_max_x = x1.saturating_sub(10);
    if frame.orthographic && dims.content_w >= 220 {
        let world_per_px = (2.0 * frame.ortho_half_height) / f64::from(dims.content_h.max(1));
        let max_bar_px = (f64::from(dims.content_w) * 0.32).min(120.0);
        if let Some((_scale_mm, bar_px, scale_label)) =
            pick_nice_scale_bar(world_per_px, 36.0, max_bar_px)
        {
            if dims.content_w > bar_px + 96 {
                let bx1 = x1 - 14;
                let bx0 = bx1 - bar_px;
                let by = y0 + bar_h / 2 + 2;
                for x in bx0..=bx1 {
                    let half = x < bx0 + bar_px / 2;
                    let c = if half { fg } else { rule };
                    for dy in 0..4 {
                        if by + dy < y1 {
                            img.put_pixel(x, by + dy, c);
                        }
                    }
                }
                draw_bitmap_text(img, bx0, y0 + 4, &scale_label, fg, x1.saturating_sub(4));
                title_max_x = bx0.saturating_sub(10);
            }
        }
    }

    let label = format!(
        "{}  |  {}  |  MIST ARCHITECT",
        format_bitmap_label(&opts.title, "(UNTITLED)"),
        opts.style.label().to_ascii_uppercase()
    );
    draw_bitmap_text(
        img,
        x0 + 12,
        y0 + (bar_h.saturating_sub(7)) / 2,
        &label,
        fg,
        title_max_x,
    );
}

/// Computes an exact metric graphic scale bar `(length_mm, exact_bar_px, label)` using
/// `1, 2, 5 × 10^k` millimeter steps whose exact pixel length lies within `[min_px, max_px]`.
/// Returns `None` if no nice step fits cleanly without distorting the physical scale.
pub(crate) fn pick_nice_scale_bar(
    world_per_px: f64,
    min_px: f64,
    max_px: f64,
) -> Option<(f64, u32, String)> {
    if !world_per_px.is_finite() || world_per_px <= 1e-6 || max_px < min_px {
        return None;
    }
    let min_mm = world_per_px * min_px;
    let max_mm = world_per_px * max_px;
    let target_px = (min_px + max_px) * 0.55;

    let min_exp = min_mm.log10().floor() as i32 - 1;
    let max_exp = max_mm.log10().ceil() as i32 + 1;

    let mut best: Option<(f64, u32, f64)> = None;
    for exp in min_exp..=max_exp {
        let pow10 = 10.0_f64.powi(exp);
        for mantissa in [1.0, 2.0, 5.0] {
            let mm = mantissa * pow10;
            let px_f = mm / world_per_px;
            if px_f >= min_px && px_f <= max_px {
                let px_u = px_f.round() as u32;
                let err = (px_f - target_px).abs();
                if best.is_none_or(|(_, _, best_err)| err < best_err) {
                    best = Some((mm, px_u, err));
                }
            }
        }
    }

    let (mm, px_u, _) = best?;
    let label = if mm >= 1_000_000.0 {
        let km = mm / 1_000_000.0;
        if (km - km.round()).abs() < 1e-6 {
            format!("{:.0}KM", km)
        } else {
            format!("{:.1}KM", km)
        }
    } else if mm >= 1000.0 {
        let m = mm / 1000.0;
        if (m - m.round()).abs() < 1e-6 {
            format!("{:.0}M", m)
        } else {
            format!("{:.1}M", m)
        }
    } else if mm >= 1.0 {
        format!("{:.0}MM", mm)
    } else {
        format!("{:.2}MM", mm)
    };
    Some((mm, px_u, label))
}

/// Formats a label for the 5×7 ASCII bitmap micro-font while preserving user identity:
/// - Keeps all renderable ASCII text cleanly uppercased.
/// - When a non-empty label contains only non-ASCII Unicode (e.g., CJK `"茶室"`), surfaces an
///   explicit, deterministic Unicode codepoint fallback rather than silently substituting an
///   unrelated project name.
pub(crate) fn format_bitmap_label(raw: &str, empty_fallback: &str) -> String {
    let trimmed_raw = raw.trim();
    if trimmed_raw.is_empty() {
        return empty_fallback.to_string();
    }
    let mut ascii_out = String::new();
    let mut prev_space = false;
    for ch in trimmed_raw.chars() {
        if ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '-' | '_' | '.' | '/' | ':' | '#' | '+' | '=' | '(' | ')' | '%' | '[' | ']' | '&'
            )
        {
            ascii_out.push(ch.to_ascii_uppercase());
            prev_space = false;
        } else if (ch.is_whitespace() || ch == '·') && !ascii_out.is_empty() && !prev_space {
            ascii_out.push(' ');
            prev_space = true;
        }
    }
    let ascii_trimmed = ascii_out.trim();
    if !ascii_trimmed.is_empty() {
        return ascii_trimmed.to_string();
    }

    // Pure non-ASCII Unicode fallback: deterministic codepoint tag preserving distinct identity
    let non_ws: Vec<char> = trimmed_raw.chars().filter(|c| !c.is_whitespace()).collect();
    if non_ws.is_empty() {
        return empty_fallback.to_string();
    }
    let preview: Vec<String> = non_ws
        .iter()
        .take(2)
        .map(|c| format!("U+{:04X}", *c as u32))
        .collect();
    if non_ws.len() <= 2 {
        format!("[UNICODE {}]", preview.join(" "))
    } else {
        format!("[UNICODE {}.. ({}CH)]", preview.join(" "), non_ws.len())
    }
}

/// Minimalist 5×7 ASCII bitmap micro-font for zero-dependency architectural title blocks.
pub(crate) fn draw_bitmap_text(
    img: &mut RgbaImage,
    mut x: u32,
    y: u32,
    text: &str,
    color: Rgba<u8>,
    max_x: u32,
) {
    draw_bitmap_text_scaled(img, &mut x, y, text, color, max_x, 1);
}

/// Scaled 5×7 ASCII bitmap micro-font (`scale >= 1`) for headings, sheet numbers, and badges.
pub(crate) fn draw_bitmap_text_scaled(
    img: &mut RgbaImage,
    x: &mut u32,
    y: u32,
    text: &str,
    color: Rgba<u8>,
    max_x: u32,
    scale: u32,
) {
    let scale = scale.max(1);
    let w = img.width().min(max_x);
    let h = img.height();
    let step = 6 * scale;
    for ch in text.chars() {
        if *x + 5 * scale > w {
            break;
        }
        let rows = glyph_5x7(ch);
        for (ry, &bits) in rows.iter().enumerate() {
            for sy in 0..scale {
                let py = y + (ry as u32) * scale + sy;
                if py >= h {
                    continue;
                }
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        for sx in 0..scale {
                            let px = *x + rx * scale + sx;
                            if px < w {
                                img.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        *x += step;
    }
}

/// Pixel width of a string rendered with `draw_bitmap_text_scaled`.
pub(crate) fn bitmap_text_width(text: &str, scale: u32) -> u32 {
    let scale = scale.max(1);
    let count = text.chars().count() as u32;
    if count == 0 {
        0
    } else {
        count * 6 * scale - scale
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x02, 0x04],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '·' => [0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}
