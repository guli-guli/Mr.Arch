//! Strict macOS Apple Silicon OpenGL 3.2 Core / GLSL 150 architectural NPR viewport.
//!
//! Safeguards enforced:
//! - `#version 150` shaders with explicit `in`/`out` and `bind_frag_data_location(prog, 0, "out_color")`
//! - Explicit live VAO bound for every draw call
//! - 6 expanded triangle vertices per thick line segment (zero `glVertexAttribDivisor` or `glLineWidth > 1.0`)
//! - Near-plane segment clipping (`w > eps`, `z + w >= 0`) BEFORE `/ w`
//! - Camera-relative floating-origin `f64 -> f32` translation `R * (p - origin) - R * (eye - origin)`
//! - Complete `egui_glow` GL state save/restore guard

use eframe::glow::{self, HasContext};
use glam::{Vec2, Vec3, Vec4};
use mrarch_core::{EdgeKind, NprStyle, SectionPlane, Vec3d};
use mrarch_render::{
    clip_segment_near_plane_f32, CPlaneOrientation, CameraFrame, CameraState, ClippedScene,
    StylePalette,
};
use std::sync::Arc;

/// Strict GLSL 150 mesh vertex shader with `gl_ClipDistance[0]` section-plane support.
pub const MESH_VERT_GLSL: &str = r#"#version 150
in vec3 in_pos_rel;
in vec3 in_normal;
in vec4 in_color;
in float in_is_poche;

uniform mat4 u_view_proj;
uniform float u_clip_enabled;
uniform vec3 u_clip_origin_rel;
uniform vec3 u_clip_normal;

out vec3 v_pos_rel;
out vec3 v_normal;
out vec4 v_color;
out float v_is_poche;

void main() {
    v_pos_rel = in_pos_rel;
    v_normal = in_normal;
    v_color = in_color;
    v_is_poche = in_is_poche;
    if (u_clip_enabled > 0.5 && in_is_poche < 0.5) {
        gl_ClipDistance[0] = -dot(in_pos_rel - u_clip_origin_rel, u_clip_normal);
    } else {
        gl_ClipDistance[0] = 1.0;
    }
    gl_Position = u_view_proj * vec4(in_pos_rel, 1.0);
}
"#;

/// Strict GLSL 150 mesh fragment shader supporting all 4 signature NPR styles live on GPU.
pub const MESH_FRAG_GLSL: &str = r#"#version 150
in vec3 v_pos_rel;
in vec3 v_normal;
in vec4 v_color;
in float v_is_poche;

uniform int u_style;
uniform vec3 u_sun_dir;
uniform float u_ground_z_rel;
uniform vec3 u_poche_rgb;
uniform vec3 u_poche_hatch_rgb;
uniform float u_use_poche_hatch;

out vec4 out_color;

float hash_grain(vec2 p) {
    vec2 q = fract(p * vec2(0.1031, 0.1030));
    q += dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x) * 2.0 - 1.0;
}

void main() {
    if (v_is_poche > 0.5) {
        vec3 col = u_poche_rgb;
        if (u_use_poche_hatch > 0.5) {
            float stripe = mod(floor(gl_FragCoord.x + gl_FragCoord.y), 8.0);
            if (stripe < 2.5) {
                col = u_poche_hatch_rgb;
            }
        }
        out_color = vec4(col, 1.0);
        return;
    }

    vec3 n = normalize(v_normal);
    vec3 sun = normalize(u_sun_dir);
    float ndotl = clamp(dot(n, sun), 0.0, 1.0);
    float back_fill = clamp(dot(-n, sun), 0.0, 1.0);
    float hemi = clamp(n.z * 0.5 + 0.5, 0.0, 1.0);
    float height_above_ground = max(v_pos_rel.z - u_ground_z_rel, 0.0);

    float sun_contrast = 0.14;
    float contact_strength = 0.04;
    float grain_amp = 0.0;
    vec3 sky_tint = vec3(0.96, 0.98, 1.00);
    vec3 sun_tint = vec3(1.02, 1.00, 0.96);

    if (u_style == 1) {
        // InkWashAo
        sun_contrast = 0.34;
        contact_strength = 0.28;
        grain_amp = 0.022;
        sky_tint = vec3(0.86, 0.91, 0.98);
        sun_tint = vec3(1.06, 1.01, 0.91);
    } else if (u_style == 2) {
        // Blueprint
        sun_contrast = 0.22;
        contact_strength = 0.12;
        grain_amp = 0.006;
        sky_tint = vec3(0.85, 0.95, 1.08);
        sun_tint = vec3(1.05, 1.08, 1.12);
    } else if (u_style == 3) {
        // ClayStudio
        sun_contrast = 0.42;
        contact_strength = 0.34;
        grain_amp = 0.008;
        sky_tint = vec3(0.88, 0.93, 1.02);
        sun_tint = vec3(1.08, 1.02, 0.93);
    }

    float diffuse = (1.0 - sun_contrast) + sun_contrast * (0.28 + 0.72 * ndotl + 0.14 * back_fill);
    vec3 light_tint = mix(sky_tint, sun_tint, clamp(0.35 + 0.65 * ndotl, 0.0, 1.0));
    float hemi_scale = 0.88 + 0.12 * hemi;
    float contact_ao = 1.0 - contact_strength * exp(-height_above_ground / 380.0);
    float grain = grain_amp > 0.0 ? hash_grain(floor(gl_FragCoord.xy)) * grain_amp : 0.0;

    vec3 rgb = v_color.rgb * diffuse * light_tint * hemi_scale * contact_ao + vec3(grain);
    out_color = vec4(clamp(rgb, 0.0, 1.0), v_color.a);
}
"#;

/// Strict GLSL 150 vertex shader for 6-vertex CPU-expanded thick architectural line quads.
pub const LINE_VERT_GLSL: &str = r#"#version 150
in vec3 in_ndc_pos;
in vec4 in_color;

out vec4 v_color;

void main() {
    v_color = in_color;
    gl_Position = vec4(in_ndc_pos, 1.0);
}
"#;

/// Strict GLSL 150 fragment shader for thick architectural line quads.
pub const LINE_FRAG_GLSL: &str = r#"#version 150
in vec4 v_color;
out vec4 out_color;

void main() {
    out_color = v_color;
}
"#;

/// Single 3D world-space line segment prior to near-plane clipping and 6-vertex quad expansion.
#[derive(Debug, Clone, Copy)]
pub struct GlLineSegment {
    pub a: Vec3d,
    pub b: Vec3d,
    pub color: [f32; 4],
    pub width_px: f32,
    pub depth_bias: f32,
}

/// Packed vertex for thick line quad triangles (`in_ndc_pos`, `in_color`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineVertex {
    pub ndc_pos: [f32; 3],
    pub color: [f32; 4],
}

/// Packed vertex for filled mesh & Poché cap triangles.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MeshVertex {
    pub pos_rel: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
    pub is_poche: f32,
}

/// Clips every 3D segment against the camera near plane (`w >= near_w_eps` and `z + w >= 0`)
/// BEFORE dividing by `w`, and expands each visible segment into exactly **6 triangle vertices**
/// (2 triangles forming a screen-space quad of pixel width `width_px`).
pub fn expand_clipped_line_segments(
    segments: &[GlLineSegment],
    frame: &CameraFrame,
    viewport_px: [f32; 2],
    near_w_eps: f32,
) -> Vec<LineVertex> {
    let vp_w = viewport_px[0].max(1.0);
    let vp_h = viewport_px[1].max(1.0);
    let mut out = Vec::with_capacity(segments.len() * 6);

    for seg in segments {
        let a_rel = frame.world_to_relative_f32(seg.a);
        let b_rel = frame.world_to_relative_f32(seg.b);
        let ca = frame.vp_rel_f32 * Vec4::new(a_rel.x, a_rel.y, a_rel.z, 1.0);
        let cb = frame.vp_rel_f32 * Vec4::new(b_rel.x, b_rel.y, b_rel.z, 1.0);

        let Some((ca, cb)) = clip_segment_near_plane_f32(ca, cb, near_w_eps) else {
            continue;
        };

        let ndc_a = Vec3::new(ca.x / ca.w, ca.y / ca.w, (ca.z / ca.w) - seg.depth_bias);
        let ndc_b = Vec3::new(cb.x / cb.w, cb.y / cb.w, (cb.z / cb.w) - seg.depth_bias);
        if !ndc_a.is_finite() || !ndc_b.is_finite() {
            continue;
        }

        // Convert NDC direction to pixel space for uniform screen-space stroke thickness
        let dir_px = Vec2::new(
            (ndc_b.x - ndc_a.x) * 0.5 * vp_w,
            (ndc_b.y - ndc_a.y) * 0.5 * vp_h,
        );
        let len_px = dir_px.length();
        let perp_px = if len_px > 1e-4 {
            Vec2::new(-dir_px.y / len_px, dir_px.x / len_px)
        } else {
            Vec2::new(0.0, 1.0)
        };
        let half_w = seg.width_px.max(0.55) * 0.5;
        let offset_ndc = Vec2::new(
            (perp_px.x * half_w * 2.0) / vp_w,
            (perp_px.y * half_w * 2.0) / vp_h,
        );

        let v0 = LineVertex {
            ndc_pos: [ndc_a.x - offset_ndc.x, ndc_a.y - offset_ndc.y, ndc_a.z],
            color: seg.color,
        };
        let v1 = LineVertex {
            ndc_pos: [ndc_a.x + offset_ndc.x, ndc_a.y + offset_ndc.y, ndc_a.z],
            color: seg.color,
        };
        let v2 = LineVertex {
            ndc_pos: [ndc_b.x + offset_ndc.x, ndc_b.y + offset_ndc.y, ndc_b.z],
            color: seg.color,
        };
        let v3 = LineVertex {
            ndc_pos: [ndc_b.x - offset_ndc.x, ndc_b.y - offset_ndc.y, ndc_b.z],
            color: seg.color,
        };

        // 2 triangles = 6 vertices per segment
        out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
    }

    out
}

/// Computes the framebuffer-pixel intersection `[left, bottom, width, height]` of a GL
/// viewport rectangle and a clip/scissor rectangle. Returns `None` if either rectangle has
/// non-positive extent or the intersection is empty.
pub fn intersect_gl_pixel_rects(vp: [i32; 4], clip: [i32; 4]) -> Option<[i32; 4]> {
    if vp[2] <= 0 || vp[3] <= 0 || clip[2] <= 0 || clip[3] <= 0 {
        return None;
    }
    let vp_x0 = i64::from(vp[0]);
    let vp_y0 = i64::from(vp[1]);
    let vp_x1 = vp_x0 + i64::from(vp[2]);
    let vp_y1 = vp_y0 + i64::from(vp[3]);

    let cl_x0 = i64::from(clip[0]);
    let cl_y0 = i64::from(clip[1]);
    let cl_x1 = cl_x0 + i64::from(clip[2]);
    let cl_y1 = cl_y0 + i64::from(clip[3]);

    let ix0 = vp_x0.max(cl_x0);
    let iy0 = vp_y0.max(cl_y0);
    let ix1 = vp_x1.min(cl_x1);
    let iy1 = vp_y1.min(cl_y1);

    let iw = ix1 - ix0;
    let ih = iy1 - iy0;
    if iw <= 0 || ih <= 0 {
        return None;
    }
    Some([ix0 as i32, iy0 as i32, iw as i32, ih as i32])
}

/// Snapshot of cached scene data passed into `egui_glow::CallbackFn` each frame.
///
/// Holds an `Arc<ClippedScene>` cached by `(doc.revision, doc.section_plane)` so interactive
/// 60/120 Hz camera orbiting never re-runs `earcutr` triangulation per frame.
#[derive(Debug, Clone)]
pub struct ViewportFrameData {
    pub scene: Arc<ClippedScene>,
    pub camera: CameraState,
    pub style: NprStyle,
    pub section: SectionPlane,
    pub show_grid: bool,
    pub cplane: CPlaneOrientation,
    pub sun_direction: Vec3d,
}

/// Builds `(opaque_verts, poche_verts, glass_verts)` in camera-relative `f32` coordinates,
/// sorting translucent glazing triangles back-to-front by camera-space depth (`cam_z` ascending).
pub fn build_gl_mesh_buffers(
    scene: &ClippedScene,
    frame: &CameraFrame,
    palette: &StylePalette,
) -> (Vec<MeshVertex>, Vec<MeshVertex>, Vec<MeshVertex>) {
    let mut opaque_verts: Vec<MeshVertex> = Vec::with_capacity(scene.triangles.len() * 3);
    let mut poche_verts: Vec<MeshVertex> = Vec::with_capacity(scene.poche_triangles.len() * 3);
    let mut translucent: Vec<(f64, &mrarch_render::ClippedTriangle, [f32; 4])> = Vec::new();

    for tri in &scene.triangles {
        let rgba = palette.material_base_rgba(tri.category, tri.color_rgba);
        if rgba[3] < 0.98 {
            let centroid = (tri.v[0] + tri.v[1] + tri.v[2]) / 3.0;
            let cam_z = frame.world_to_camera_f64(centroid).z;
            translucent.push((cam_z, tri, rgba));
        } else {
            let n = tri.normal.normalize_or(Vec3d::Z).as_vec3().to_array();
            for &p in &tri.v {
                opaque_verts.push(MeshVertex {
                    pos_rel: frame.world_to_relative_f32(p).to_array(),
                    normal: n,
                    color: rgba,
                    is_poche: 0.0,
                });
            }
        }
    }

    for cap in &scene.poche_triangles {
        let n = cap.normal.normalize_or(Vec3d::Z).as_vec3().to_array();
        for &p in &cap.v {
            poche_verts.push(MeshVertex {
                pos_rel: frame.world_to_relative_f32(p).to_array(),
                normal: n,
                color: [1.0, 1.0, 1.0, 1.0],
                is_poche: 1.0,
            });
        }
    }

    // Back-to-front sort: more negative camera-space Z is farther from the viewer -> draw first.
    translucent.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut glass_verts: Vec<MeshVertex> = Vec::with_capacity(translucent.len() * 3);
    for (_, tri, rgba) in translucent {
        let n = tri.normal.normalize_or(Vec3d::Z).as_vec3().to_array();
        for &p in &tri.v {
            glass_verts.push(MeshVertex {
                pos_rel: frame.world_to_relative_f32(p).to_array(),
                normal: n,
                color: rgba,
                is_poche: 0.0,
            });
        }
    }

    (opaque_verts, poche_verts, glass_verts)
}

/// Builds ordered 3D `GlLineSegment`s for the horizontal `WorldXY` ground grid, Red `+X` /
/// Green `+Y` world axes, subtle NURBS `Isocurve` curves, creases, silhouettes, and section cuts.
pub fn build_gl_line_segments(
    scene: &ClippedScene,
    frame: &CameraFrame,
    palette: &StylePalette,
    show_grid: bool,
    show_axes: bool,
) -> Vec<GlLineSegment> {
    build_gl_line_segments_with_cplane(
        scene,
        frame,
        palette,
        show_grid,
        show_axes,
        CPlaneOrientation::WorldXY,
    )
}

/// Builds ordered 3D `GlLineSegment`s using the active pane's CPlane orientation (`WorldXY` for
/// Top/Perspective, `FrontXZ` for Front, `RightYZ` for Right).
pub fn build_gl_line_segments_with_cplane(
    scene: &ClippedScene,
    frame: &CameraFrame,
    palette: &StylePalette,
    show_grid: bool,
    show_axes: bool,
    cplane: CPlaneOrientation,
) -> Vec<GlLineSegment> {
    let mut line_segs: Vec<GlLineSegment> = Vec::with_capacity(scene.edges.len() + 80);

    if show_grid || show_axes {
        let gz = scene.ground_z;
        let (center, span) = if let Some(bb) = scene.bbox {
            let sz = bb.size();
            (bb.center(), sz.x.max(sz.y).max(sz.z).max(6000.0))
        } else {
            (Vec3d::new(0.0, 0.0, 1500.0), 8000.0)
        };
        let cx = (center.x / 1000.0).round() * 1000.0;
        let cy = (center.y / 1000.0).round() * 1000.0;
        let half = ((span * 0.9) / 1000.0).ceil().clamp(5.0, 15.0) * 1000.0;
        let z_min = ((gz - 1000.0) / 1000.0).floor() * 1000.0;
        let z_max = ((center.z + half * 0.75) / 1000.0).ceil() * 1000.0;

        if show_grid {
            let gc_minor = rgb_f32(palette.grid_rgb, palette.grid_alpha * 0.65);
            let gc_major = rgb_f32(palette.grid_rgb, (palette.grid_alpha * 1.05).min(0.95));
            let steps = (half * 2.0 / 1000.0).round() as i32;
            let nz = ((z_max - z_min) / 1000.0).round().max(1.0) as i32;
            match cplane {
                CPlaneOrientation::WorldXY => {
                    for i in 0..=steps {
                        let offset = -half + f64::from(i) * 1000.0;
                        let major_x = ((cx + offset) / 5000.0).fract().abs() < 1e-4;
                        let major_y = ((cy + offset) / 5000.0).fract().abs() < 1e-4;
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(cx + offset, cy - half, gz),
                            b: Vec3d::new(cx + offset, cy + half, gz),
                            color: if major_x { gc_major } else { gc_minor },
                            width_px: if major_x { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(cx - half, cy + offset, gz),
                            b: Vec3d::new(cx + half, cy + offset, gz),
                            color: if major_y { gc_major } else { gc_minor },
                            width_px: if major_y { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                    }
                }
                CPlaneOrientation::FrontXZ => {
                    let y_plane = center.y;
                    for i in 0..=steps {
                        let x = cx - half + f64::from(i) * 1000.0;
                        let major = (x / 5000.0).fract().abs() < 1e-4;
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(x, y_plane, z_min),
                            b: Vec3d::new(x, y_plane, z_max),
                            color: if major { gc_major } else { gc_minor },
                            width_px: if major { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                    }
                    for k in 0..=nz {
                        let z = z_min + f64::from(k) * 1000.0;
                        let major = (z / 5000.0).fract().abs() < 1e-4;
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(cx - half, y_plane, z),
                            b: Vec3d::new(cx + half, y_plane, z),
                            color: if major { gc_major } else { gc_minor },
                            width_px: if major { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                    }
                }
                CPlaneOrientation::RightYZ => {
                    let x_plane = center.x;
                    for i in 0..=steps {
                        let y = cy - half + f64::from(i) * 1000.0;
                        let major = (y / 5000.0).fract().abs() < 1e-4;
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(x_plane, y, z_min),
                            b: Vec3d::new(x_plane, y, z_max),
                            color: if major { gc_major } else { gc_minor },
                            width_px: if major { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                    }
                    for k in 0..=nz {
                        let z = z_min + f64::from(k) * 1000.0;
                        let major = (z / 5000.0).fract().abs() < 1e-4;
                        line_segs.push(GlLineSegment {
                            a: Vec3d::new(x_plane, cy - half, z),
                            b: Vec3d::new(x_plane, cy + half, z),
                            color: if major { gc_major } else { gc_minor },
                            width_px: if major { 1.15 } else { 0.8 },
                            depth_bias: 0.0,
                        });
                    }
                }
            }
        }

        if show_axes {
            let axis_len = half.max(4000.0);
            let red_x = rgb_f32([214, 64, 58], 0.90);
            let green_y = rgb_f32([56, 168, 86], 0.90);
            let blue_z = rgb_f32([66, 134, 232], 0.90);
            match cplane {
                CPlaneOrientation::WorldXY => {
                    // Red +X axis, Green +Y axis (Rhino World Top CPlane convention)
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(0.0, 0.0, gz),
                        b: Vec3d::new(axis_len, 0.0, gz),
                        color: red_x,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(0.0, 0.0, gz),
                        b: Vec3d::new(0.0, axis_len, gz),
                        color: green_y,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                }
                CPlaneOrientation::FrontXZ => {
                    // Red +X axis, Blue +Z axis (Rhino Front XZ CPlane convention)
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(0.0, center.y, gz),
                        b: Vec3d::new(axis_len, center.y, gz),
                        color: red_x,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(0.0, center.y, gz),
                        b: Vec3d::new(0.0, center.y, gz + axis_len * 0.65),
                        color: blue_z,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                }
                CPlaneOrientation::RightYZ => {
                    // Green +Y axis, Blue +Z axis (Rhino Right YZ CPlane convention)
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(center.x, 0.0, gz),
                        b: Vec3d::new(center.x, axis_len, gz),
                        color: green_y,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                    line_segs.push(GlLineSegment {
                        a: Vec3d::new(center.x, 0.0, gz),
                        b: Vec3d::new(center.x, 0.0, gz + axis_len * 0.65),
                        color: blue_z,
                        width_px: 1.6,
                        depth_bias: 0.0,
                    });
                }
            }
        }
    }

    // Bucket edges by visual tier so thin NURBS isocurves render cleanly beneath creases/silhouettes
    let mut iso_segs = Vec::new();
    let mut mid_segs = Vec::new();
    let mut bold_segs = Vec::new();

    for edge in &scene.edges {
        match edge.kind {
            EdgeKind::Isocurve => {
                if let (Some(na), None) = (edge.normal_a, edge.normal_b) {
                    let mid = (edge.a + edge.b) * 0.5;
                    let view = frame.view_dir_toward_camera(mid);
                    if na.dot(view) < -0.05 {
                        continue;
                    }
                }
                iso_segs.push(GlLineSegment {
                    a: edge.a,
                    b: edge.b,
                    color: rgb_f32(palette.isocurve_rgb, palette.isocurve_alpha),
                    width_px: palette.isocurve_px,
                    depth_bias: 0.0,
                });
            }
            EdgeKind::GridLine => {
                iso_segs.push(GlLineSegment {
                    a: edge.a,
                    b: edge.b,
                    color: rgb_f32(palette.grid_rgb, palette.grid_alpha),
                    width_px: 0.85,
                    depth_bias: 0.0,
                });
            }
            EdgeKind::Boundary => {
                mid_segs.push(GlLineSegment {
                    a: edge.a,
                    b: edge.b,
                    color: rgb_f32(palette.boundary_rgb, 1.0),
                    width_px: palette.boundary_px,
                    depth_bias: 0.0,
                });
            }
            EdgeKind::SectionCut => {
                bold_segs.push(GlLineSegment {
                    a: edge.a,
                    b: edge.b,
                    color: rgb_f32(palette.section_cut_rgb, 1.0),
                    width_px: palette.section_cut_px,
                    depth_bias: 0.0,
                });
            }
            EdgeKind::SharpCrease => {
                let (is_sil, is_smooth) =
                    if let (Some(na), Some(nb)) = (edge.normal_a, edge.normal_b) {
                        let mid = (edge.a + edge.b) * 0.5;
                        let v = frame.view_dir_toward_camera(mid);
                        let fa = na.dot(v);
                        let fb = nb.dot(v);
                        let sil = (fa >= -1e-4 && fb <= 1e-4) || (fb >= -1e-4 && fa <= 1e-4);
                        (sil, na.dot(nb) > 0.85)
                    } else {
                        (false, false)
                    };
                if is_sil {
                    bold_segs.push(GlLineSegment {
                        a: edge.a,
                        b: edge.b,
                        color: rgb_f32(palette.silhouette_rgb, 1.0),
                        width_px: palette.silhouette_px,
                        depth_bias: 0.0,
                    });
                } else if !is_smooth {
                    mid_segs.push(GlLineSegment {
                        a: edge.a,
                        b: edge.b,
                        color: rgb_f32(palette.crease_rgb, 1.0),
                        width_px: palette.crease_px,
                        depth_bias: 0.0,
                    });
                }
            }
        }
    }

    line_segs.extend(iso_segs);
    line_segs.extend(mid_segs);
    line_segs.extend(bold_segs);
    line_segs
}

/// OpenGL 3.2 Core renderer owned inside an `Arc<Mutex<ViewportGlRenderer>>`.
pub struct ViewportGlRenderer {
    mesh_program: glow::Program,
    mesh_vao: glow::VertexArray,
    mesh_vbo: glow::Buffer,
    line_program: glow::Program,
    line_vao: glow::VertexArray,
    line_vbo: glow::Buffer,
}

impl ViewportGlRenderer {
    /// Compiles strict GLSL 150 programs with explicit `bind_frag_data_location(prog, 0, "out_color")`
    /// and allocates live VAOs & VBOs.
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            let mesh_program = compile_core_program(
                gl,
                MESH_VERT_GLSL,
                MESH_FRAG_GLSL,
                &[
                    (0, "in_pos_rel"),
                    (1, "in_normal"),
                    (2, "in_color"),
                    (3, "in_is_poche"),
                ],
            )?;
            let line_program = compile_core_program(
                gl,
                LINE_VERT_GLSL,
                LINE_FRAG_GLSL,
                &[(0, "in_ndc_pos"), (1, "in_color")],
            )?;

            let mesh_vao = gl.create_vertex_array()?;
            let mesh_vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(mesh_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mesh_vbo));
            let mesh_stride = std::mem::size_of::<MeshVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, mesh_stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, mesh_stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, mesh_stride, 24);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, mesh_stride, 40);

            let line_vao = gl.create_vertex_array()?;
            let line_vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(line_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(line_vbo));
            let line_stride = std::mem::size_of::<LineVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, line_stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, line_stride, 12);

            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            Ok(Self {
                mesh_program,
                mesh_vao,
                mesh_vbo,
                line_program,
                line_vao,
                line_vbo,
            })
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.mesh_program);
            gl.delete_vertex_array(self.mesh_vao);
            gl.delete_buffer(self.mesh_vbo);
            gl.delete_program(self.line_program);
            gl.delete_vertex_array(self.line_vao);
            gl.delete_buffer(self.line_vbo);
        }
    }

    /// Paints the live 3D architectural scene inside `egui_glow`'s callback with full GL state save/restore.
    pub fn paint(
        &self,
        gl: &glow::Context,
        viewport_px: [i32; 4],
        clip_px: [i32; 4],
        data: &ViewportFrameData,
    ) {
        let Some(scissor_px) = intersect_gl_pixel_rects(viewport_px, clip_px) else {
            return;
        };

        let palette = StylePalette::for_style(data.style);
        let scene = &data.scene;
        let vp_w = (viewport_px[2].max(1)) as f64;
        let vp_h = (viewport_px[3].max(1)) as f64;
        let origin = scene.bbox.map(|b| b.center()).unwrap_or(data.camera.target);
        let frame = data.camera.build_frame(vp_w / vp_h, Some(origin));

        // Build camera-relative f32 mesh buffers (with back-to-front sorted translucent glazing)
        let (opaque_verts, poche_verts, glass_verts) =
            build_gl_mesh_buffers(scene, &frame, &palette);

        // Build CPlane grid, world axes, NURBS isocurves, & architectural silhouette/crease/section-cut segments.
        // Lines keep true geometric clip depth (`depth_bias: 0.0`) while filled surfaces use
        // hardware `glPolygonOffset` so coplanar lines never z-fight and hidden lines never bleed.
        let line_segs = build_gl_line_segments_with_cplane(
            scene,
            &frame,
            &palette,
            data.show_grid,
            data.show_grid,
            data.cplane,
        );

        let line_verts =
            expand_clipped_line_segments(&line_segs, &frame, [vp_w as f32, vp_h as f32], 1e-3);

        unsafe {
            let _guard = GlStateGuard::save(gl);

            gl.viewport(
                viewport_px[0],
                viewport_px[1],
                viewport_px[2],
                viewport_px[3],
            );
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(scissor_px[0], scissor_px[1], scissor_px[2], scissor_px[3]);

            // Clear viewport background & depth buffer
            let bg = rgb_f32(palette.background, 1.0);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.clear_color(bg[0], bg[1], bg[2], 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_equation_separate(glow::FUNC_ADD, glow::FUNC_ADD);
            gl.blend_func_separate(
                glow::SRC_ALPHA,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );

            if data.section.enabled {
                gl.enable(glow::CLIP_DISTANCE0);
            } else {
                gl.disable(glow::CLIP_DISTANCE0);
            }

            // 1. Draw filled meshes & watertight Poché caps with hardware slope-scaled polygon offset
            gl.use_program(Some(self.mesh_program));
            gl.bind_vertex_array(Some(self.mesh_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.mesh_vbo));

            set_mesh_uniforms(
                gl,
                self.mesh_program,
                &frame,
                data,
                &palette,
                scene.ground_z,
            );

            if !opaque_verts.is_empty() {
                gl.enable(glow::POLYGON_OFFSET_FILL);
                gl.polygon_offset(1.5, 2.0);
                gl.depth_mask(true);
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&opaque_verts),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays(glow::TRIANGLES, 0, opaque_verts.len() as i32);
            }

            if !poche_verts.is_empty() {
                gl.enable(glow::POLYGON_OFFSET_FILL);
                gl.polygon_offset(1.0, 1.0);
                gl.depth_mask(true);
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&poche_verts),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays(glow::TRIANGLES, 0, poche_verts.len() as i32);
            }

            gl.disable(glow::POLYGON_OFFSET_FILL);

            if !glass_verts.is_empty() {
                gl.depth_mask(false);
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&glass_verts),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays(glow::TRIANGLES, 0, glass_verts.len() as i32);
                gl.depth_mask(true);
            }

            // 2. Draw 6-vertex expanded thick architectural lines at true depth (depth-tested!)
            gl.disable(glow::CLIP_DISTANCE0);
            if !line_verts.is_empty() {
                gl.use_program(Some(self.line_program));
                gl.bind_vertex_array(Some(self.line_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.line_vbo));
                gl.depth_mask(false);
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&line_verts),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays(glow::TRIANGLES, 0, line_verts.len() as i32);
                gl.depth_mask(true);
            }
        }
    }
}

unsafe fn set_mesh_uniforms(
    gl: &glow::Context,
    prog: glow::Program,
    frame: &CameraFrame,
    data: &ViewportFrameData,
    palette: &StylePalette,
    ground_z: f64,
) {
    if let Some(loc) = gl.get_uniform_location(prog, "u_view_proj") {
        gl.uniform_matrix_4_f32_slice(Some(&loc), false, &frame.vp_rel_f32.to_cols_array());
    }
    let style_id = match data.style {
        NprStyle::TechnicalPen => 0,
        NprStyle::InkWashAo => 1,
        NprStyle::Blueprint => 2,
        NprStyle::ClayStudio => 3,
    };
    if let Some(loc) = gl.get_uniform_location(prog, "u_style") {
        gl.uniform_1_i32(Some(&loc), style_id);
    }
    let sun = data
        .sun_direction
        .normalize_or(Vec3d::new(0.55, -0.45, 0.70).normalize())
        .as_vec3();
    if let Some(loc) = gl.get_uniform_location(prog, "u_sun_dir") {
        gl.uniform_3_f32(Some(&loc), sun.x, sun.y, sun.z);
    }
    if let Some(loc) = gl.get_uniform_location(prog, "u_ground_z_rel") {
        gl.uniform_1_f32(Some(&loc), (ground_z - frame.origin.z) as f32);
    }
    if let Some(loc) = gl.get_uniform_location(prog, "u_clip_enabled") {
        gl.uniform_1_f32(Some(&loc), if data.section.enabled { 1.0 } else { 0.0 });
    }
    let clip_orig_rel = frame.world_to_relative_f32(data.section.origin);
    if let Some(loc) = gl.get_uniform_location(prog, "u_clip_origin_rel") {
        gl.uniform_3_f32(
            Some(&loc),
            clip_orig_rel.x,
            clip_orig_rel.y,
            clip_orig_rel.z,
        );
    }
    let clip_n = data.section.normal.normalize_or(Vec3d::Z).as_vec3();
    if let Some(loc) = gl.get_uniform_location(prog, "u_clip_normal") {
        gl.uniform_3_f32(Some(&loc), clip_n.x, clip_n.y, clip_n.z);
    }
    let poche_rgb = if data.style == NprStyle::Blueprint {
        palette.poche_fill_rgb
    } else if data.section.poche_rgb != [42, 42, 44] {
        data.section.poche_rgb
    } else {
        palette.poche_fill_rgb
    };
    if let Some(loc) = gl.get_uniform_location(prog, "u_poche_rgb") {
        gl.uniform_3_f32(
            Some(&loc),
            f32::from(poche_rgb[0]) / 255.0,
            f32::from(poche_rgb[1]) / 255.0,
            f32::from(poche_rgb[2]) / 255.0,
        );
    }
    let hatch = palette.poche_hatch_rgb.unwrap_or(poche_rgb);
    if let Some(loc) = gl.get_uniform_location(prog, "u_poche_hatch_rgb") {
        gl.uniform_3_f32(
            Some(&loc),
            f32::from(hatch[0]) / 255.0,
            f32::from(hatch[1]) / 255.0,
            f32::from(hatch[2]) / 255.0,
        );
    }
    if let Some(loc) = gl.get_uniform_location(prog, "u_use_poche_hatch") {
        gl.uniform_1_f32(
            Some(&loc),
            if palette.poche_hatch_rgb.is_some() {
                1.0
            } else {
                0.0
            },
        );
    }
}

unsafe fn compile_core_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
    attribs: &[(u32, &str)],
) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    let vs = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
    let fs = compile_shader(gl, glow::FRAGMENT_SHADER, frag_src)?;
    gl.attach_shader(program, vs);
    gl.attach_shader(program, fs);

    for &(loc, name) in attribs {
        gl.bind_attrib_location(program, loc, name);
    }
    // Mandatory macOS OpenGL 3.2 Core / GLSL 150 fragment output binding BEFORE linking
    gl.bind_frag_data_location(program, 0, "out_color");

    gl.link_program(program);
    let ok = gl.get_program_link_status(program);
    let log = gl.get_program_info_log(program);
    gl.detach_shader(program, vs);
    gl.detach_shader(program, fs);
    gl.delete_shader(vs);
    gl.delete_shader(fs);
    if !ok {
        gl.delete_program(program);
        return Err(format!("GLSL 150 program link error: {log}"));
    }
    Ok(program)
}

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    src: &str,
) -> Result<glow::Shader, String> {
    let shader = gl.create_shader(shader_type)?;
    gl.shader_source(shader, src);
    gl.compile_shader(shader);
    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("GLSL 150 shader compile error: {log}"));
    }
    Ok(shader)
}

/// RAII guard saving & restoring all OpenGL state touched inside `egui_glow::CallbackFn`,
/// including separate RGB/Alpha blend factors & equations, clear color, and polygon offset.
struct GlStateGuard<'a> {
    gl: &'a glow::Context,
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    array_buf: Option<glow::Buffer>,
    element_buf: Option<glow::Buffer>,
    viewport: [i32; 4],
    scissor_enabled: bool,
    scissor_box: [i32; 4],
    depth_test: bool,
    depth_func: u32,
    depth_mask: bool,
    blend: bool,
    blend_src_rgb: u32,
    blend_dst_rgb: u32,
    blend_src_alpha: u32,
    blend_dst_alpha: u32,
    blend_eq_rgb: u32,
    blend_eq_alpha: u32,
    clear_color: [f32; 4],
    color_mask: [bool; 4],
    cull_face: bool,
    clip_dist0: bool,
    polygon_offset_fill: bool,
    polygon_offset_factor: f32,
    polygon_offset_units: f32,
}

impl<'a> GlStateGuard<'a> {
    unsafe fn save(gl: &'a glow::Context) -> Self {
        let mut viewport = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        let mut scissor_box = [0i32; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut scissor_box);
        let mut clear_color = [0.0f32; 4];
        gl.get_parameter_f32_slice(glow::COLOR_CLEAR_VALUE, &mut clear_color);
        Self {
            gl,
            program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
            vao: gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING),
            array_buf: gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING),
            element_buf: gl.get_parameter_buffer(glow::ELEMENT_ARRAY_BUFFER_BINDING),
            viewport,
            scissor_enabled: gl.is_enabled(glow::SCISSOR_TEST),
            scissor_box,
            depth_test: gl.is_enabled(glow::DEPTH_TEST),
            depth_func: gl.get_parameter_i32(glow::DEPTH_FUNC) as u32,
            depth_mask: gl.get_parameter_bool(glow::DEPTH_WRITEMASK),
            blend: gl.is_enabled(glow::BLEND),
            blend_src_rgb: gl.get_parameter_i32(glow::BLEND_SRC_RGB) as u32,
            blend_dst_rgb: gl.get_parameter_i32(glow::BLEND_DST_RGB) as u32,
            blend_src_alpha: gl.get_parameter_i32(glow::BLEND_SRC_ALPHA) as u32,
            blend_dst_alpha: gl.get_parameter_i32(glow::BLEND_DST_ALPHA) as u32,
            blend_eq_rgb: gl.get_parameter_i32(glow::BLEND_EQUATION_RGB) as u32,
            blend_eq_alpha: gl.get_parameter_i32(glow::BLEND_EQUATION_ALPHA) as u32,
            clear_color,
            color_mask: gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK),
            cull_face: gl.is_enabled(glow::CULL_FACE),
            clip_dist0: gl.is_enabled(glow::CLIP_DISTANCE0),
            polygon_offset_fill: gl.is_enabled(glow::POLYGON_OFFSET_FILL),
            polygon_offset_factor: gl.get_parameter_f32(glow::POLYGON_OFFSET_FACTOR),
            polygon_offset_units: gl.get_parameter_f32(glow::POLYGON_OFFSET_UNITS),
        }
    }
}

impl Drop for GlStateGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let gl = self.gl;
            gl.use_program(self.program);
            gl.bind_vertex_array(self.vao);
            gl.bind_buffer(glow::ARRAY_BUFFER, self.array_buf);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, self.element_buf);
            gl.viewport(
                self.viewport[0],
                self.viewport[1],
                self.viewport[2],
                self.viewport[3],
            );
            set_gl_cap(gl, glow::SCISSOR_TEST, self.scissor_enabled);
            gl.scissor(
                self.scissor_box[0],
                self.scissor_box[1],
                self.scissor_box[2],
                self.scissor_box[3],
            );
            set_gl_cap(gl, glow::DEPTH_TEST, self.depth_test);
            gl.depth_func(self.depth_func);
            gl.depth_mask(self.depth_mask);
            set_gl_cap(gl, glow::BLEND, self.blend);
            gl.blend_func_separate(
                self.blend_src_rgb,
                self.blend_dst_rgb,
                self.blend_src_alpha,
                self.blend_dst_alpha,
            );
            gl.blend_equation_separate(self.blend_eq_rgb, self.blend_eq_alpha);
            gl.clear_color(
                self.clear_color[0],
                self.clear_color[1],
                self.clear_color[2],
                self.clear_color[3],
            );
            gl.color_mask(
                self.color_mask[0],
                self.color_mask[1],
                self.color_mask[2],
                self.color_mask[3],
            );
            set_gl_cap(gl, glow::CULL_FACE, self.cull_face);
            set_gl_cap(gl, glow::CLIP_DISTANCE0, self.clip_dist0);
            set_gl_cap(gl, glow::POLYGON_OFFSET_FILL, self.polygon_offset_fill);
            gl.polygon_offset(self.polygon_offset_factor, self.polygon_offset_units);
        }
    }
}

unsafe fn set_gl_cap(gl: &glow::Context, cap: u32, enabled: bool) {
    if enabled {
        gl.enable(cap);
    } else {
        gl.disable(cap);
    }
}

fn rgb_f32(rgb: [u8; 3], a: f32) -> [f32; 4] {
    [
        f32::from(rgb[0]) / 255.0,
        f32::from(rgb[1]) / 255.0,
        f32::from(rgb[2]) / 255.0,
        a,
    ]
}

fn as_byte_slice<T: Copy>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr() as *const u8, std::mem::size_of_val(slice)) }
}
