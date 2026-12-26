//! Clean layered publication vector SVG renderer (`viewBox="0 0 W H"`)
//! with painter-sorted surfaces, section-clipped shadows, watertight Poché caps,
//! and multi-tier architectural stroke layers.

use crate::camera::{
    clip_segment_near_plane_f64, clip_triangle_near_plane_f64, CameraFrame, CameraState,
    ContentViewport,
};
use crate::raster::{
    classify_edge_tier, compute_grid_lines, local_depth_slope, projected_depth_precision_tol,
    EdgeTier,
};
use crate::section::clip_bodies_for_render;
use crate::style::StylePalette;
use crate::{RenderError, RenderOptions};
use mrarch_core::{AlignedDims, BodyMesh, NprStyle, Vec2d, Vec3d};
use std::fmt::Write;

/// Renders architectural `BodyMesh`es into a clean layered vector SVG document.
pub fn render_svg(bodies: &[BodyMesh], opts: &RenderOptions) -> Result<String, RenderError> {
    let dims = AlignedDims::snap_to_64(opts.width, opts.height)?;
    let palette = StylePalette::for_style(opts.style);

    let scene = clip_bodies_for_render(bodies, &opts.section);
    let w = f64::from(dims.canvas_w);
    let h = f64::from(dims.canvas_h);
    let vp = ContentViewport {
        x: f64::from(dims.content_x),
        y: f64::from(dims.content_y),
        width: f64::from(dims.content_w),
        height: f64::from(dims.content_h),
    };
    let aspect = vp.aspect();
    let cam = if let Some(mut cs) = opts.camera_state {
        cs.sanitize();
        cs
    } else {
        CameraState::from_preset(opts.camera, scene.bbox, aspect)
    };
    let origin = scene.bbox.map(|b| b.center()).unwrap_or(cam.target);
    let frame = cam.build_frame(aspect, Some(origin));

    // Lightweight opaque + Poché visibility depth buffer for hidden-line edge splitting in SVG.
    let vis_buf = build_svg_visibility_depth(&scene, &frame, &palette, dims);

    let mut sun_dir =
        if opts.sun_direction.is_finite() && opts.sun_direction.length_squared() > 1e-6 {
            opts.sun_direction.normalize()
        } else {
            Vec3d::new(0.55, -0.45, 0.70).normalize()
        };
    if sun_dir.z < 0.25 {
        sun_dir.z = 0.25;
        sun_dir = sun_dir.normalize();
    }

    let mut svg = String::with_capacity(32 * 1024);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {} {}" width="100%" preserveAspectRatio="xMidYMid meet">"#,
        dims.canvas_w, dims.canvas_h
    );

    // Definitions (cyclorama gradient, AlignedDims content clipPath, & Poché hatch pattern)
    let _ = writeln!(svg, "  <defs>");
    let _ = writeln!(
        svg,
        r#"    <clipPath id="content-clip"><rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"/></clipPath>"#,
        vp.x, vp.y, vp.width, vp.height
    );
    let _ = writeln!(
        svg,
        r#"    <linearGradient id="bg-grad" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{}"/><stop offset="100%" stop-color="{}"/></linearGradient>"#,
        StylePalette::hex(palette.background),
        StylePalette::hex(palette.background_bottom)
    );
    let poche_fill_rgb = if palette.style == NprStyle::Blueprint {
        palette.poche_fill_rgb
    } else if opts.section.poche_rgb != [42, 42, 44] {
        opts.section.poche_rgb
    } else {
        palette.poche_fill_rgb
    };
    if let Some(hatch) = palette.poche_hatch_rgb {
        let _ = writeln!(
            svg,
            r#"    <pattern id="poche-hatch" width="8" height="8" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><rect width="8" height="8" fill="{}"/><line x1="0" y1="0" x2="0" y2="8" stroke="{}" stroke-width="2"/></pattern>"#,
            StylePalette::hex(poche_fill_rgb),
            StylePalette::hex(hatch)
        );
    }
    let _ = writeln!(svg, "  </defs>");

    // 1. Background
    let _ = writeln!(svg, r#"  <g id="background">"#);
    let _ = writeln!(
        svg,
        r#"    <rect x="0" y="0" width="{w:.0}" height="{h:.0}" fill="url(#bg-grad)"/>"#
    );
    let _ = writeln!(svg, "  </g>");

    // 2. Ground XY meter grid (clipped to centered AlignedDims content rect)
    let _ = writeln!(
        svg,
        r#"  <g id="grid" fill="none" clip-path="url(#content-clip)">"#
    );
    if opts.show_grid {
        let (grid_lines, _) = compute_grid_lines(&scene);
        let grid_hex = StylePalette::hex(palette.grid_rgb);
        let dash = if palette.grid_dashed {
            r#" stroke-dasharray="5,4""#
        } else {
            ""
        };
        for (a, b, major) in grid_lines {
            let ca = frame.world_to_clip_f64(a);
            let cb = frame.world_to_clip_f64(b);
            if let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) {
                if let (Some(pa), Some(pb)) = (
                    frame.clip_to_viewport(ca, vp),
                    frame.clip_to_viewport(cb, vp),
                ) {
                    let sw = if major { 0.9 } else { 0.55 };
                    let op = if major {
                        palette.grid_alpha
                    } else {
                        palette.grid_alpha * 0.68
                    };
                    let _ = writeln!(
                        svg,
                        r#"    <line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{:.2}" stroke-opacity="{:.2}"{}/>"#,
                        pa.screen.x, pa.screen.y, pb.screen.x, pb.screen.y, grid_hex, sw, op, dash
                    );
                }
            }
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 3. Ground sun-shadow layer (section-clipped!)
    let shadow_hex = StylePalette::hex(palette.shadow_rgb);
    let _ = writeln!(
        svg,
        r#"  <g id="shadow" fill="{}" fill-opacity="{:.2}" stroke="none" clip-path="url(#content-clip)">"#,
        shadow_hex, palette.shadow_alpha
    );
    if opts.show_shadows {
        let gz = scene.ground_z;
        let inv_sz = 1.0 / sun_dir.z.max(0.25);
        for tri in &scene.shadow_triangles {
            let proj = [
                shadow_pt(tri[0], gz, sun_dir, inv_sz),
                shadow_pt(tri[1], gz, sun_dir, inv_sz),
                shadow_pt(tri[2], gz, sun_dir, inv_sz),
            ];
            let clip_tri = [
                frame.world_to_clip_f64(proj[0]),
                frame.world_to_clip_f64(proj[1]),
                frame.world_to_clip_f64(proj[2]),
            ];
            for ctri in clip_triangle_near_plane_f64(clip_tri, 1e-4) {
                if let (Some(p0), Some(p1), Some(p2)) = (
                    frame.clip_to_viewport(ctri[0], vp),
                    frame.clip_to_viewport(ctri[1], vp),
                    frame.clip_to_viewport(ctri[2], vp),
                ) {
                    let _ = writeln!(
                        svg,
                        r#"    <polygon points="{:.2},{:.2} {:.2},{:.2} {:.2},{:.2}"/>"#,
                        p0.screen.x,
                        p0.screen.y,
                        p1.screen.x,
                        p1.screen.y,
                        p2.screen.x,
                        p2.screen.y
                    );
                }
            }
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 4. Painter-sorted architectural surfaces
    let mut sorted_tris: Vec<(f64, usize)> = scene
        .triangles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let c = (t.v[0] + t.v[1] + t.v[2]) / 3.0;
            (frame.world_to_camera_f64(c).z, i)
        })
        .collect();
    // Smaller (more negative) cam_z is farther away -> draw first
    sorted_tris.sort_by(|a, b| a.0.total_cmp(&b.0));

    let _ = writeln!(
        svg,
        r#"  <g id="surfaces" stroke-linejoin="round" clip-path="url(#content-clip)">"#
    );
    for (_, idx) in sorted_tris {
        let tri = &scene.triangles[idx];
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        let n = tri.normal.normalize_or(Vec3d::Z);
        let ndotl = n.dot(sun_dir).clamp(0.0, 1.0) as f32;
        let back_fill = (-n.dot(sun_dir)).clamp(0.0, 1.0) as f32;
        let hemi = (n.z * 0.5 + 0.5).clamp(0.0, 1.0) as f32;
        let diffuse = (1.0 - palette.sun_contrast)
            + palette.sun_contrast * (0.28 + 0.72 * ndotl + 0.14 * back_fill);
        let sky_mix = (0.35 + 0.65 * ndotl).clamp(0.0, 1.0);
        let tr = palette.sky_tint[0] * (1.0 - sky_mix) + palette.sun_tint[0] * sky_mix;
        let tg = palette.sky_tint[1] * (1.0 - sky_mix) + palette.sun_tint[1] * sky_mix;
        let tb = palette.sky_tint[2] * (1.0 - sky_mix) + palette.sun_tint[2] * sky_mix;
        let hs = 0.88 + 0.12 * hemi;
        let rgb = [
            (base[0] * diffuse * tr * hs * 255.0).clamp(0.0, 255.0) as u8,
            (base[1] * diffuse * tg * hs * 255.0).clamp(0.0, 255.0) as u8,
            (base[2] * diffuse * tb * hs * 255.0).clamp(0.0, 255.0) as u8,
        ];
        let hex = StylePalette::hex(rgb);

        let clip_tri = [
            frame.world_to_clip_f64(tri.v[0]),
            frame.world_to_clip_f64(tri.v[1]),
            frame.world_to_clip_f64(tri.v[2]),
        ];
        for ctri in clip_triangle_near_plane_f64(clip_tri, 1e-4) {
            if let (Some(p0), Some(p1), Some(p2)) = (
                frame.clip_to_viewport(ctri[0], vp),
                frame.clip_to_viewport(ctri[1], vp),
                frame.clip_to_viewport(ctri[2], vp),
            ) {
                let _ = writeln!(
                    svg,
                    r#"    <polygon points="{:.2},{:.2} {:.2},{:.2} {:.2},{:.2}" fill="{}" fill-opacity="{:.2}" stroke="{}" stroke-width="0.35" stroke-opacity="{:.2}"/>"#,
                    p0.screen.x,
                    p0.screen.y,
                    p1.screen.x,
                    p1.screen.y,
                    p2.screen.x,
                    p2.screen.y,
                    hex,
                    base[3],
                    hex,
                    base[3]
                );
            }
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 5. Watertight Poché section-cut caps & bold cut outlines
    let poche_fill_attr = if palette.poche_hatch_rgb.is_some() {
        "url(#poche-hatch)".to_string()
    } else {
        StylePalette::hex(poche_fill_rgb)
    };
    let cut_hex = StylePalette::hex(palette.section_cut_rgb);
    let _ = writeln!(
        svg,
        r#"  <g id="poche-cut" stroke-linecap="round" stroke-linejoin="round" clip-path="url(#content-clip)">"#
    );
    for cap in &scene.poche_triangles {
        let clip_tri = [
            frame.world_to_clip_f64(cap.v[0]),
            frame.world_to_clip_f64(cap.v[1]),
            frame.world_to_clip_f64(cap.v[2]),
        ];
        for ctri in clip_triangle_near_plane_f64(clip_tri, 1e-4) {
            if let (Some(p0), Some(p1), Some(p2)) = (
                frame.clip_to_viewport(ctri[0], vp),
                frame.clip_to_viewport(ctri[1], vp),
                frame.clip_to_viewport(ctri[2], vp),
            ) {
                let _ = writeln!(
                    svg,
                    r#"    <polygon points="{:.2},{:.2} {:.2},{:.2} {:.2},{:.2}" fill="{}" stroke="none"/>"#,
                    p0.screen.x,
                    p0.screen.y,
                    p1.screen.x,
                    p1.screen.y,
                    p2.screen.x,
                    p2.screen.y,
                    poche_fill_attr
                );
            }
        }
    }
    let cut_tol = projected_depth_precision_tol(&frame, EdgeTier::SectionCut);
    for edge in &scene.edges {
        if classify_edge_tier(edge, &frame) == Some(EdgeTier::SectionCut) {
            write_svg_edge(
                &mut svg,
                &frame,
                vp,
                &vis_buf,
                edge.a,
                edge.b,
                &cut_hex,
                palette.section_cut_px,
                cut_tol,
            );
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 5b. Subtle NURBS Isocurve layer (group-level opacity avoids beaded segment-joint darkening)
    let iso_hex = StylePalette::hex(palette.isocurve_rgb);
    let iso_tol = projected_depth_precision_tol(&frame, EdgeTier::Isocurve);
    let _ = writeln!(
        svg,
        r#"  <g id="isocurves" fill="none" stroke-linecap="round" opacity="{:.2}" clip-path="url(#content-clip)">"#,
        palette.isocurve_alpha
    );
    for edge in &scene.edges {
        if classify_edge_tier(edge, &frame) == Some(EdgeTier::Isocurve) {
            write_svg_edge(
                &mut svg,
                &frame,
                vp,
                &vis_buf,
                edge.a,
                edge.b,
                &iso_hex,
                palette.isocurve_px,
                iso_tol,
            );
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 6. Crease & boundary lines (hidden segments occluded by opaque surfaces)
    let crease_hex = StylePalette::hex(palette.crease_rgb);
    let boundary_hex = StylePalette::hex(palette.boundary_rgb);
    let crease_tol = projected_depth_precision_tol(&frame, EdgeTier::Crease);
    let boundary_tol = projected_depth_precision_tol(&frame, EdgeTier::Boundary);
    let _ = writeln!(
        svg,
        r#"  <g id="creases" fill="none" stroke-linecap="round" clip-path="url(#content-clip)">"#
    );
    for edge in &scene.edges {
        match classify_edge_tier(edge, &frame) {
            Some(EdgeTier::Crease) => write_svg_edge(
                &mut svg,
                &frame,
                vp,
                &vis_buf,
                edge.a,
                edge.b,
                &crease_hex,
                palette.crease_px,
                crease_tol,
            ),
            Some(EdgeTier::Boundary) => write_svg_edge(
                &mut svg,
                &frame,
                vp,
                &vis_buf,
                edge.a,
                edge.b,
                &boundary_hex,
                palette.boundary_px,
                boundary_tol,
            ),
            _ => {}
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 7. Bold outer silhouettes (hidden segments occluded by opaque surfaces)
    let sil_hex = StylePalette::hex(palette.silhouette_rgb);
    let sil_tol = projected_depth_precision_tol(&frame, EdgeTier::Silhouette);
    let _ = writeln!(
        svg,
        r#"  <g id="silhouettes" fill="none" stroke-linecap="round" clip-path="url(#content-clip)">"#
    );
    for edge in &scene.edges {
        if classify_edge_tier(edge, &frame) == Some(EdgeTier::Silhouette) {
            write_svg_edge(
                &mut svg,
                &frame,
                vp,
                &vis_buf,
                edge.a,
                edge.b,
                &sil_hex,
                palette.silhouette_px,
                sil_tol,
            );
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 8. Annotations / Title Block
    let _ = writeln!(
        svg,
        r#"  <g id="annotations" clip-path="url(#content-clip)">"#
    );
    if opts.show_title_block && dims.content_w >= 192 && dims.content_h >= 128 {
        let bar_h = 28.0_f64.min(vp.height / 6.0).max(20.0);
        let y0 = vp.y + vp.height - bar_h;
        let _ = writeln!(
            svg,
            r#"    <rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="{}"/>"#,
            vp.x,
            y0,
            vp.width,
            bar_h,
            StylePalette::hex(palette.title_bg_rgb)
        );
        let _ = writeln!(
            svg,
            r#"    <line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{}" stroke-width="1"/>"#,
            vp.x,
            y0,
            vp.x + vp.width,
            y0,
            StylePalette::hex(palette.title_rule_rgb)
        );
        let full_title = format!("{} · {} · 岚·建筑设计", opts.title, opts.style.label());
        let escaped_title = xml_escape(&full_title);
        let _ = writeln!(
            svg,
            r#"    <text x="{:.1}" y="{:.1}" fill="{}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" letter-spacing="0.8">{}</text>"#,
            vp.x + 14.0,
            y0 + (bar_h * 0.64),
            StylePalette::hex(palette.title_fg_rgb),
            escaped_title
        );
    }
    let _ = writeln!(svg, "  </g>");
    let _ = writeln!(svg, "</svg>");

    Ok(svg)
}

struct SvgVisibilityDepth {
    w: usize,
    h: usize,
    scale: f64,
    vp_origin: Vec2d,
    depth: Vec<f64>,
}

fn build_svg_visibility_depth(
    scene: &crate::section::ClippedScene,
    frame: &CameraFrame,
    palette: &StylePalette,
    dims: AlignedDims,
) -> SvgVisibilityDepth {
    let max_dim = dims.content_w.max(dims.content_h).max(1) as f64;
    let scale = (1024.0 / max_dim).min(1.0);
    let w = ((f64::from(dims.content_w) * scale).round() as usize).max(1);
    let h = ((f64::from(dims.content_h) * scale).round() as usize).max(1);
    let vis_vp = ContentViewport {
        x: 0.0,
        y: 0.0,
        width: w as f64,
        height: h as f64,
    };
    let mut depth = vec![f64::INFINITY; w * h];

    for tri in &scene.triangles {
        let base = palette.material_base_rgba(tri.category, tri.color_rgba);
        if base[3] < 0.98 {
            continue;
        }
        rasterize_depth_only(&mut depth, w, h, frame, vis_vp, &tri.v, 0.0);
    }
    for cap in &scene.poche_triangles {
        rasterize_depth_only(&mut depth, w, h, frame, vis_vp, &cap.v, 1.0e-7);
    }

    SvgVisibilityDepth {
        w,
        h,
        scale,
        vp_origin: Vec2d::new(f64::from(dims.content_x), f64::from(dims.content_y)),
        depth,
    }
}

fn rasterize_depth_only(
    depth_buf: &mut [f64],
    w: usize,
    h: usize,
    frame: &CameraFrame,
    vp: ContentViewport,
    v: &[Vec3d; 3],
    bias: f64,
) {
    let clip_in = [
        frame.world_to_clip_f64(v[0]),
        frame.world_to_clip_f64(v[1]),
        frame.world_to_clip_f64(v[2]),
    ];
    for ctri in clip_triangle_near_plane_f64(clip_in, 1e-4) {
        let (Some(p0), Some(p1), Some(p2)) = (
            frame.clip_to_viewport(ctri[0], vp),
            frame.clip_to_viewport(ctri[1], vp),
            frame.clip_to_viewport(ctri[2], vp),
        ) else {
            continue;
        };
        let area = svg_edge_fn(p0.screen, p1.screen, p2.screen);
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
        let max_x = s0.x.max(s1.x).max(s2.x).ceil().min((w as f64) - 1.0) as i32;
        let min_y = s0.y.min(s1.y).min(s2.y).floor().max(0.0) as i32;
        let max_y = s0.y.max(s1.y).max(s2.y).ceil().min((h as f64) - 1.0) as i32;
        if min_x > max_x || min_y > max_y {
            continue;
        }
        for py in min_y..=max_y {
            let p_y = f64::from(py) + 0.5;
            let row = (py as usize) * w;
            for px in min_x..=max_x {
                let p = Vec2d::new(f64::from(px) + 0.5, p_y);
                let w0 = svg_edge_fn(s1, s2, p) * inv_area;
                let w1 = svg_edge_fn(s2, s0, p) * inv_area;
                let w2 = svg_edge_fn(s0, s1, p) * inv_area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let d = w0 * d0 + w1 * d1 + w2 * d2 - bias;
                if d.is_finite() && (0.0..=1.0).contains(&d) {
                    let idx = row + px as usize;
                    if d < depth_buf[idx] {
                        depth_buf[idx] = d;
                    }
                }
            }
        }
    }
}

#[inline]
fn svg_edge_fn(a: Vec2d, b: Vec2d, c: Vec2d) -> f64 {
    (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x)
}

impl SvgVisibilityDepth {
    fn is_visible(&self, screen_pt: Vec2d, edge_depth: f64, base_tol: f64) -> bool {
        let local_x = (screen_pt.x - self.vp_origin.x) * self.scale;
        let local_y = (screen_pt.y - self.vp_origin.y) * self.scale;
        if local_x < 0.0 || local_y < 0.0 || local_x >= self.w as f64 || local_y >= self.h as f64 {
            return true;
        }
        let px = (local_x.floor() as usize).min(self.w - 1);
        let py = (local_y.floor() as usize).min(self.h - 1);
        let z_buf = self.depth[py * self.w + px];
        if !z_buf.is_finite() {
            return true;
        }
        let slope = local_depth_slope(&self.depth, self.w, self.h, px, py);
        let sample_offset =
            (local_x - (px as f64 + 0.5)).abs() + (local_y - (py as f64 + 0.5)).abs();
        let tol = base_tol + slope * (sample_offset + 0.5);
        edge_depth <= z_buf + tol
    }
}

fn shadow_pt(p: Vec3d, ground_z: f64, sun_dir: Vec3d, inv_sz: f64) -> Vec3d {
    let dz = (p.z - ground_z).max(0.0);
    let t = dz * inv_sz;
    Vec3d::new(p.x - sun_dir.x * t, p.y - sun_dir.y * t, ground_z)
}

#[allow(clippy::too_many_arguments)]
fn write_svg_edge(
    svg: &mut String,
    frame: &CameraFrame,
    vp: ContentViewport,
    vis: &SvgVisibilityDepth,
    a: Vec3d,
    b: Vec3d,
    stroke_hex: &str,
    stroke_px: f32,
    base_tol: f64,
) {
    let ca = frame.world_to_clip_f64(a);
    let cb = frame.world_to_clip_f64(b);
    if let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) {
        if let (Some(pa), Some(pb)) = (
            frame.clip_to_viewport(ca, vp),
            frame.clip_to_viewport(cb, vp),
        ) {
            let seg_len_px = (pb.screen - pa.screen).length();
            let steps = (seg_len_px * vis.scale).ceil().clamp(2.0, 1024.0) as usize;
            let mut run_start: Option<usize> = None;

            for i in 0..=steps {
                let t = (i as f64) / (steps as f64);
                let pt = pa.screen.lerp(pb.screen, t);
                let d = pa.depth01 + (pb.depth01 - pa.depth01) * t;
                let visible = vis.is_visible(pt, d, base_tol);
                if visible {
                    if run_start.is_none() {
                        run_start = Some(i);
                    }
                } else if let Some(s) = run_start.take() {
                    if i > s {
                        let t0 = (s as f64) / (steps as f64);
                        let t1 = ((i - 1) as f64) / (steps as f64);
                        let p0 = pa.screen.lerp(pb.screen, t0);
                        let p1 = pa.screen.lerp(pb.screen, t1);
                        if (p1 - p0).length_squared() > 0.04 {
                            let _ = writeln!(
                                svg,
                                r#"    <line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{:.2}"/>"#,
                                p0.x, p0.y, p1.x, p1.y, stroke_hex, stroke_px
                            );
                        }
                    }
                }
            }
            if let Some(s) = run_start {
                let t0 = (s as f64) / (steps as f64);
                let p0 = pa.screen.lerp(pb.screen, t0);
                let p1 = pb.screen;
                if (p1 - p0).length_squared() > 0.04 || s == 0 {
                    let _ = writeln!(
                        svg,
                        r#"    <line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{:.2}"/>"#,
                        p0.x, p0.y, p1.x, p1.y, stroke_hex, stroke_px
                    );
                }
            }
        }
    }
}

/// Escapes XML 1.0 special characters and strips illegal XML 1.0 control characters
/// (`\x00..\x08`, `\x0B`, `\x0C`, `\x0E..\x1F`, `\u{FFFE}`, `\u{FFFF}`).
pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t'
            | '\n'
            | '\r'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => out.push(c),
            _ => {}
        }
    }
    out
}
