//! Clean layered publication vector SVG renderer (`viewBox="0 0 W H"`)
//! with painter-sorted surfaces, section-clipped shadows, watertight Poché caps,
//! and multi-tier architectural stroke layers.

use crate::camera::{
    clip_segment_near_plane_f64, clip_triangle_near_plane_f64, CameraState, ContentViewport,
};
use crate::raster::{classify_edge_tier, compute_grid_lines, EdgeTier};
use crate::section::clip_bodies_for_render;
use crate::style::StylePalette;
use crate::{RenderError, RenderOptions};
use mrarch_core::{AlignedDims, BodyMesh, NprStyle, Vec3d};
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
    let cam = CameraState::from_preset(opts.camera, scene.bbox, aspect);
    let origin = scene.bbox.map(|b| b.center()).unwrap_or(cam.target);
    let frame = cam.build_frame(aspect, Some(origin));

    let mut sun_dir = if opts.sun_direction.is_finite() && opts.sun_direction.length_squared() > 1e-6
    {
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

    // Definitions (cyclorama gradient & Poché hatch pattern)
    let _ = writeln!(svg, "  <defs>");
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

    // 2. Ground XY meter grid
    let _ = writeln!(svg, r#"  <g id="grid" fill="none">"#);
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
                if let (Some(pa), Some(pb)) =
                    (frame.clip_to_viewport(ca, vp), frame.clip_to_viewport(cb, vp))
                {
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
        r#"  <g id="shadow" fill="{}" fill-opacity="{:.2}" stroke="none">"#,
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

    let _ = writeln!(svg, r#"  <g id="surfaces" stroke-linejoin="round">"#);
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
    let _ = writeln!(svg, r#"  <g id="poche-cut" stroke-linecap="round" stroke-linejoin="round">"#);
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
    for edge in &scene.edges {
        if classify_edge_tier(edge, &frame) == EdgeTier::SectionCut {
            write_svg_edge(
                &mut svg,
                &frame,
                vp,
                edge.a,
                edge.b,
                &cut_hex,
                palette.section_cut_px,
            );
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 6. Crease & boundary lines
    let crease_hex = StylePalette::hex(palette.crease_rgb);
    let boundary_hex = StylePalette::hex(palette.boundary_rgb);
    let _ = writeln!(svg, r#"  <g id="creases" fill="none" stroke-linecap="round">"#);
    for edge in &scene.edges {
        match classify_edge_tier(edge, &frame) {
            EdgeTier::Crease => write_svg_edge(
                &mut svg,
                &frame,
                vp,
                edge.a,
                edge.b,
                &crease_hex,
                palette.crease_px,
            ),
            EdgeTier::Boundary => write_svg_edge(
                &mut svg,
                &frame,
                vp,
                edge.a,
                edge.b,
                &boundary_hex,
                palette.boundary_px,
            ),
            _ => {}
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 7. Bold outer silhouettes
    let sil_hex = StylePalette::hex(palette.silhouette_rgb);
    let _ = writeln!(svg, r#"  <g id="silhouettes" fill="none" stroke-linecap="round">"#);
    for edge in &scene.edges {
        if classify_edge_tier(edge, &frame) == EdgeTier::Silhouette {
            write_svg_edge(
                &mut svg,
                &frame,
                vp,
                edge.a,
                edge.b,
                &sil_hex,
                palette.silhouette_px,
            );
        }
    }
    let _ = writeln!(svg, "  </g>");

    // 8. Annotations / Title Block
    let _ = writeln!(svg, r#"  <g id="annotations">"#);
    if opts.show_title_block {
        let bar_h = 28.0;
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
        let escaped_title = xml_escape(&opts.title);
        let _ = writeln!(
            svg,
            r#"    <text x="{:.1}" y="{:.1}" fill="{}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" letter-spacing="0.8">{} · {} · 岚·建筑设计</text>"#,
            vp.x + 14.0,
            y0 + 18.0,
            StylePalette::hex(palette.title_fg_rgb),
            escaped_title,
            opts.style.label()
        );
    }
    let _ = writeln!(svg, "  </g>");
    let _ = writeln!(svg, "</svg>");

    Ok(svg)
}

fn shadow_pt(p: Vec3d, ground_z: f64, sun_dir: Vec3d, inv_sz: f64) -> Vec3d {
    let dz = (p.z - ground_z).max(0.0);
    let t = dz * inv_sz;
    Vec3d::new(p.x - sun_dir.x * t, p.y - sun_dir.y * t, ground_z)
}

fn write_svg_edge(
    svg: &mut String,
    frame: &crate::camera::CameraFrame,
    vp: ContentViewport,
    a: Vec3d,
    b: Vec3d,
    stroke_hex: &str,
    stroke_px: f32,
) {
    let ca = frame.world_to_clip_f64(a);
    let cb = frame.world_to_clip_f64(b);
    if let Some((ca, cb)) = clip_segment_near_plane_f64(ca, cb, 1e-4) {
        if let (Some(pa), Some(pb)) =
            (frame.clip_to_viewport(ca, vp), frame.clip_to_viewport(cb, vp))
        {
            let _ = writeln!(
                svg,
                r#"    <line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{:.2}"/>"#,
                pa.screen.x, pa.screen.y, pb.screen.x, pb.screen.y, stroke_hex, stroke_px
            );
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}
