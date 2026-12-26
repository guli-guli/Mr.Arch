//! Right-handed Z-up `f64` camera math with floating-origin camera-relative
//! translation `R * (p - origin) - R * (eye - origin)` and near-plane segment clipping.

use glam::{DMat3, DMat4, DVec4, Mat4, Vec3, Vec4};
use mrarch_core::{BBox3d, CameraPreset, Vec2d, Vec3d};
use serde::{Deserialize, Serialize};

/// Sub-viewport rectangle inside a 64px-aligned canvas (in pixel coordinates, origin top-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContentViewport {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ContentViewport {
    pub fn aspect(&self) -> f64 {
        (self.width / self.height.max(1.0)).max(1e-4)
    }
}

/// Interactive & preset architectural camera state in canonical `f64` millimeters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraState {
    pub eye: Vec3d,
    pub target: Vec3d,
    pub up_hint: Vec3d,
    pub fov_deg: f64,
    pub orthographic: bool,
    pub ortho_half_height: f64,
    pub near: f64,
    pub far: f64,
}

impl Default for CameraState {
    fn default() -> Self {
        Self::from_preset(CameraPreset::IsometricNE, None, 1024.0 / 768.0)
    }
}

impl CameraState {
    /// Builds a clean, auto-framed architectural camera from a `CameraPreset` and optional scene bbox.
    pub fn from_preset(preset: CameraPreset, scene_bbox: Option<BBox3d>, aspect: f64) -> Self {
        let aspect = if aspect.is_finite() && aspect > 1e-3 {
            aspect
        } else {
            4.0 / 3.0
        };
        let bbox = scene_bbox.unwrap_or(BBox3d {
            min: Vec3d::new(-5000.0, -5000.0, 0.0),
            max: Vec3d::new(5000.0, 5000.0, 3500.0),
        });
        let center = bbox.center();
        let diag = bbox.diagonal().max(2500.0);

        match preset {
            CameraPreset::Custom {
                eye,
                target,
                fov_deg,
                orthographic,
            } => {
                let mut cam = Self {
                    eye,
                    target,
                    up_hint: Vec3d::Z,
                    fov_deg: if fov_deg.is_finite() {
                        fov_deg.clamp(10.0, 120.0)
                    } else {
                        38.0
                    },
                    orthographic,
                    ortho_half_height: (diag * 0.65).max(500.0),
                    near: 10.0,
                    far: (diag * 20.0).max(200_000.0),
                };
                cam.sanitize();
                cam.fit_clip_planes(Some(bbox));
                cam
            }
            _ => {
                let (dir, up_hint, orthographic, fov_deg) = match preset {
                    CameraPreset::IsometricNE => {
                        (Vec3d::new(1.0, 1.0, 0.80).normalize(), Vec3d::Z, true, 35.0)
                    }
                    CameraPreset::IsometricSW => (
                        Vec3d::new(-1.0, -1.0, 0.80).normalize(),
                        Vec3d::Z,
                        true,
                        35.0,
                    ),
                    CameraPreset::TopPlan => (Vec3d::Z, Vec3d::Y, true, 35.0),
                    CameraPreset::SouthElevation => (Vec3d::NEG_Y, Vec3d::Z, true, 35.0),
                    CameraPreset::EastElevation => (Vec3d::X, Vec3d::Z, true, 35.0),
                    CameraPreset::SectionPerspective => (
                        Vec3d::new(0.72, -1.18, 0.56).normalize(),
                        Vec3d::Z,
                        false,
                        38.0,
                    ),
                    CameraPreset::Custom { .. } => unreachable!(),
                };

                let mut cam = Self {
                    eye: center + dir * (diag * 2.2),
                    target: center,
                    up_hint,
                    fov_deg,
                    orthographic,
                    ortho_half_height: (diag * 0.65).max(500.0),
                    near: (diag * 0.01).clamp(10.0, 500.0),
                    far: (diag * 16.0).max(200_000.0),
                };
                cam.fit_to_bbox(bbox, aspect, 1.18);
                cam
            }
        }
    }

    /// Ensures view direction, up vector, FOV, and near/far planes are finite and non-singular.
    pub fn sanitize(&mut self) {
        if !self.eye.is_finite() {
            self.eye = Vec3d::new(10_000.0, 10_000.0, 8_000.0);
        }
        if !self.target.is_finite() {
            self.target = Vec3d::ZERO;
        }
        if (self.target - self.eye).length() < 1e-4 {
            self.eye = self.target + Vec3d::new(10_000.0, 10_000.0, 8_000.0);
        }
        if !self.up_hint.is_finite() || self.up_hint.length() < 1e-6 {
            self.up_hint = Vec3d::Z;
        } else {
            self.up_hint = self.up_hint.normalize();
        }
        if !self.fov_deg.is_finite() {
            self.fov_deg = 38.0;
        }
        self.fov_deg = self.fov_deg.clamp(5.0, 120.0);
        if !self.ortho_half_height.is_finite() || self.ortho_half_height < 10.0 {
            self.ortho_half_height = 5000.0;
        }
        if !self.near.is_finite() || self.near < 1.0 {
            self.near = 10.0;
        }
        if !self.far.is_finite() || self.far <= self.near + 100.0 {
            self.far = self.near + 200_000.0;
        }
    }

    /// Fits the camera framing tightly around a 3D bounding box with clean architectural margin.
    pub fn fit_to_bbox(&mut self, bbox: BBox3d, aspect: f64, margin: f64) {
        self.sanitize();
        let aspect = aspect.max(1e-4);
        let margin = margin.clamp(1.02, 2.5);
        let center = bbox.center();
        let view_dir = (self.eye - self.target).normalize_or(Vec3d::new(1.0, 1.0, 0.8).normalize());
        let diag = bbox.diagonal().max(1000.0);
        self.target = center;
        self.eye = center + view_dir * (diag * 2.5);

        let frame = self.build_frame(aspect, Some(center));
        let corners = bbox_corners(bbox);
        let mut max_abs_x = 100.0_f64;
        let mut max_abs_y = 100.0_f64;
        let mut half_depth = 100.0_f64;
        for c in corners {
            let p_cam = frame.world_to_camera_f64(c);
            max_abs_x = max_abs_x.max(p_cam.x.abs());
            max_abs_y = max_abs_y.max(p_cam.y.abs());
            let d_rel = (c - center).dot(view_dir).abs();
            half_depth = half_depth.max(d_rel);
        }

        if self.orthographic {
            let needed_h = max_abs_y.max(max_abs_x / aspect) * margin;
            self.ortho_half_height = needed_h.max(250.0);
            let dist = (half_depth * 2.5 + diag).max(5000.0);
            self.eye = center + view_dir * dist;
            self.near = (dist - half_depth * 3.0 - 500.0).max(10.0);
            self.far = dist + half_depth * 3.0 + diag * 2.0;
        } else {
            let half_fov = (self.fov_deg.to_radians() * 0.5).tan().max(1e-3);
            let dist_y = (max_abs_y * margin) / half_fov;
            let dist_x = (max_abs_x * margin) / (half_fov * aspect);
            let dist = dist_y.max(dist_x) + half_depth * 1.15;
            let dist = dist.max(diag * 0.85);
            self.eye = center + view_dir * dist;
            self.near = (dist - half_depth * 2.2).clamp(20.0, dist * 0.25);
            self.far = dist + half_depth * 3.0 + diag * 4.0;
        }
    }

    /// Recomputes safe near/far clip planes around an optional scene bbox.
    pub fn fit_clip_planes(&mut self, bbox: Option<BBox3d>) {
        self.sanitize();
        let dist = (self.eye - self.target).length();
        let radius = bbox
            .map(|b| b.diagonal() * 0.75)
            .unwrap_or(dist * 0.8)
            .max(1000.0);
        if self.orthographic {
            self.near = (dist - radius * 3.0).max(1.0);
            self.far = (dist + radius * 4.0).max(self.near + 10_000.0);
        } else {
            self.near = (dist * 0.01).clamp(10.0, 500.0);
            self.far = (dist + radius * 5.0).max(self.near + 50_000.0);
        }
    }

    /// Interactive turntable orbit around `target` preserving Z-up orientation.
    pub fn orbit(&mut self, yaw_delta_rad: f64, pitch_delta_rad: f64) {
        self.sanitize();
        let offset = self.eye - self.target;
        let radius = offset.length().max(100.0);
        let horiz = (offset.x * offset.x + offset.y * offset.y).sqrt();
        let mut yaw = offset.y.atan2(offset.x);
        let mut pitch = offset.z.atan2(horiz);

        yaw -= yaw_delta_rad;
        pitch = (pitch + pitch_delta_rad).clamp(-1.52, 1.52);

        let cos_p = pitch.cos();
        self.eye = self.target
            + Vec3d::new(
                radius * cos_p * yaw.cos(),
                radius * cos_p * yaw.sin(),
                radius * pitch.sin(),
            );
        self.up_hint = Vec3d::Z;
    }

    /// Interactive screen-plane pan in millimeters scaled to camera distance or ortho height.
    pub fn pan(&mut self, dx_px: f64, dy_px: f64, viewport_h_px: f64) {
        self.sanitize();
        let h = viewport_h_px.max(1.0);
        let frame = self.build_frame(1.0, Some(self.target));
        let world_per_px = if self.orthographic {
            (2.0 * self.ortho_half_height) / h
        } else {
            let dist = (self.eye - self.target).length();
            let full_h = 2.0 * dist * (self.fov_deg.to_radians() * 0.5).tan();
            full_h / h
        };
        let shift = (-frame.right * dx_px + frame.up * dy_px) * world_per_px;
        self.eye += shift;
        self.target += shift;
    }

    /// Interactive zoom (`factor < 1.0` zooms in, `factor > 1.0` zooms out).
    pub fn zoom(&mut self, factor: f64) {
        self.sanitize();
        let factor = factor.clamp(0.25, 4.0);
        if self.orthographic {
            self.ortho_half_height = (self.ortho_half_height * factor).clamp(100.0, 500_000.0);
        } else {
            let offset = self.eye - self.target;
            let new_len = (offset.length() * factor).clamp(200.0, 1_000_000.0);
            self.eye = self.target + offset.normalize() * new_len;
        }
    }

    /// Builds a floating-origin `CameraFrame` where `R * (p - origin) - R * (eye - origin)`
    /// is evaluated in `f64` before packing `f32` matrices for GPU or raster use.
    pub fn build_frame(&self, aspect: f64, floating_origin: Option<Vec3d>) -> CameraFrame {
        let mut cam = *self;
        cam.sanitize();
        let aspect = if aspect.is_finite() && aspect > 1e-4 {
            aspect
        } else {
            4.0 / 3.0
        };

        let origin = floating_origin.unwrap_or(cam.target);
        let forward = (cam.target - cam.eye).normalize();
        let up_ref = if forward.dot(cam.up_hint).abs() > 0.998 {
            if forward.dot(Vec3d::Y).abs() > 0.998 {
                Vec3d::X
            } else {
                Vec3d::Y
            }
        } else {
            cam.up_hint
        };
        let right = forward.cross(up_ref).normalize();
        let up = right.cross(forward).normalize();
        let back = -forward;

        // Rotation matrix R whose rows are right, up, -forward (world -> camera orientation).
        // Stored column-major in glam::DMat3.
        let view_rot_f64 = DMat3::from_cols(
            Vec3d::new(right.x, up.x, back.x),
            Vec3d::new(right.y, up.y, back.y),
            Vec3d::new(right.z, up.z, back.z),
        );

        let eye_rel = cam.eye - origin;
        let r_eye = view_rot_f64 * eye_rel;

        // View matrix acting on origin-shifted points `p_rel = p - origin`:
        // M_view * [p_rel, 1] = [R * p_rel - R * eye_rel, 1]
        let view_rel_f64 = DMat4::from_cols(
            DVec4::new(right.x, up.x, back.x, 0.0),
            DVec4::new(right.y, up.y, back.y, 0.0),
            DVec4::new(right.z, up.z, back.z, 0.0),
            DVec4::new(-r_eye.x, -r_eye.y, -r_eye.z, 1.0),
        );

        let proj_f64 = if cam.orthographic {
            let half_h = cam.ortho_half_height.max(10.0);
            let half_w = half_h * aspect;
            let n = cam.near;
            let f = cam.far;
            let inv_fn = 1.0 / (f - n);
            DMat4::from_cols(
                DVec4::new(1.0 / half_w, 0.0, 0.0, 0.0),
                DVec4::new(0.0, 1.0 / half_h, 0.0, 0.0),
                DVec4::new(0.0, 0.0, -2.0 * inv_fn, 0.0),
                DVec4::new(0.0, 0.0, -(f + n) * inv_fn, 1.0),
            )
        } else {
            let f_scale = 1.0 / (cam.fov_deg.to_radians() * 0.5).tan();
            let n = cam.near;
            let f = cam.far;
            let inv_fn = 1.0 / (f - n);
            DMat4::from_cols(
                DVec4::new(f_scale / aspect, 0.0, 0.0, 0.0),
                DVec4::new(0.0, f_scale, 0.0, 0.0),
                DVec4::new(0.0, 0.0, -(f + n) * inv_fn, -1.0),
                DVec4::new(0.0, 0.0, -2.0 * f * n * inv_fn, 0.0),
            )
        };

        let vp_rel_f64 = proj_f64 * view_rel_f64;

        CameraFrame {
            origin,
            eye: cam.eye,
            target: cam.target,
            right,
            up,
            forward,
            orthographic: cam.orthographic,
            near: cam.near,
            far: cam.far,
            ortho_half_height: cam.ortho_half_height,
            view_rot_f64,
            eye_rel_f64: eye_rel,
            r_eye_f64: r_eye,
            view_rel_f64,
            proj_f64,
            vp_rel_f64,
            view_rel_f32: view_rel_f64.as_mat4(),
            proj_f32: proj_f64.as_mat4(),
            vp_rel_f32: vp_rel_f64.as_mat4(),
        }
    }
}

/// Precomputed floating-origin camera matrices in both `f64` and `f32`.
#[derive(Debug, Clone, Copy)]
pub struct CameraFrame {
    pub origin: Vec3d,
    pub eye: Vec3d,
    pub target: Vec3d,
    pub right: Vec3d,
    pub up: Vec3d,
    pub forward: Vec3d,
    pub orthographic: bool,
    pub near: f64,
    pub far: f64,
    pub ortho_half_height: f64,
    pub view_rot_f64: DMat3,
    pub eye_rel_f64: Vec3d,
    pub r_eye_f64: Vec3d,
    pub view_rel_f64: DMat4,
    pub proj_f64: DMat4,
    pub vp_rel_f64: DMat4,
    pub view_rel_f32: Mat4,
    pub proj_f32: Mat4,
    pub vp_rel_f32: Mat4,
}

/// Projected 2D screen point with depth (`ndc_z` in `[0, 1]`, smaller = closer) and `inv_w`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedPoint {
    pub screen: Vec2d,
    pub depth01: f64,
    pub inv_w: f64,
    pub cam_z: f64,
}

impl CameraFrame {
    /// Computes exact camera-space coordinates via `R * (p - origin) - R * (eye - origin)` in `f64`.
    #[inline]
    pub fn world_to_camera_f64(&self, p: Vec3d) -> Vec3d {
        let p_rel = p - self.origin;
        self.view_rot_f64 * p_rel - self.r_eye_f64
    }

    /// Shifts a world `f64` point by the floating origin before packing to `f32` for GPU buffers.
    #[inline]
    pub fn world_to_relative_f32(&self, p: Vec3d) -> Vec3 {
        (p - self.origin).as_vec3()
    }

    /// Transforms a world `f64` point into OpenGL clip space `(x, y, z, w)` in `f64`.
    #[inline]
    pub fn world_to_clip_f64(&self, p: Vec3d) -> DVec4 {
        let p_cam = self.world_to_camera_f64(p);
        self.proj_f64 * DVec4::new(p_cam.x, p_cam.y, p_cam.z, 1.0)
    }

    /// Transforms a world `f64` point using the floating-origin `f32` GPU VP matrix.
    #[inline]
    pub fn world_to_clip_f32(&self, p: Vec3d) -> Vec4 {
        let p_rel = self.world_to_relative_f32(p);
        self.vp_rel_f32 * Vec4::new(p_rel.x, p_rel.y, p_rel.z, 1.0)
    }

    /// Unit vector pointing from a world point toward the viewer (constant `-forward` in ortho).
    #[inline]
    pub fn view_dir_toward_camera(&self, world_p: Vec3d) -> Vec3d {
        if self.orthographic {
            -self.forward
        } else {
            (self.eye - world_p).normalize_or(-self.forward)
        }
    }

    /// Projects a clip-space point (assumed `w > eps`) to viewport pixel coordinates (origin top-left).
    #[inline]
    pub fn clip_to_viewport(&self, clip: DVec4, vp: ContentViewport) -> Option<ProjectedPoint> {
        if !clip.is_finite() || clip.w <= 1e-6 {
            return None;
        }
        let inv_w = 1.0 / clip.w;
        let ndc_x = clip.x * inv_w;
        let ndc_y = clip.y * inv_w;
        let ndc_z = clip.z * inv_w;
        let sx = vp.x + (ndc_x * 0.5 + 0.5) * vp.width;
        let sy = vp.y + (0.5 - ndc_y * 0.5) * vp.height;
        let depth01 = ndc_z * 0.5 + 0.5;
        if !sx.is_finite() || !sy.is_finite() || !depth01.is_finite() || !inv_w.is_finite() {
            return None;
        }
        Some(ProjectedPoint {
            screen: Vec2d::new(sx, sy),
            depth01,
            inv_w,
            cam_z: -clip.w,
        })
    }

    /// Projects a world point to viewport pixel coordinates if in front of the near plane.
    pub fn project_point(&self, p: Vec3d, vp: ContentViewport) -> Option<ProjectedPoint> {
        let clip = self.world_to_clip_f64(p);
        if clip.w <= 1e-5 || clip.z + clip.w < -1e-6 {
            return None;
        }
        self.clip_to_viewport(clip, vp)
    }
}

/// Clips a clip-space line segment `(a, b)` against the camera near plane (`w >= eps` and `z + w >= 0`)
/// BEFORE dividing by `w`, eliminating NaN/Inf eye-crossing streaks.
pub fn clip_segment_near_plane_f64(
    mut a: DVec4,
    mut b: DVec4,
    w_eps: f64,
) -> Option<(DVec4, DVec4)> {
    if !a.is_finite() || !b.is_finite() || !w_eps.is_finite() {
        return None;
    }
    let eps = w_eps.max(1e-6);
    // Clip 1: w - eps >= 0
    let da = a.w - eps;
    let db = b.w - eps;
    if da < 0.0 && db < 0.0 {
        return None;
    }
    if da < 0.0 {
        let t = (da / (da - db)).clamp(0.0, 1.0);
        a = a.lerp(b, t);
    } else if db < 0.0 {
        let t = (da / (da - db)).clamp(0.0, 1.0);
        b = a.lerp(b, t);
    }

    // Clip 2: z + w >= 0 (OpenGL NDC z >= -1)
    let za = a.z + a.w;
    let zb = b.z + b.w;
    if za < 0.0 && zb < 0.0 {
        return None;
    }
    if za < 0.0 {
        let t = (za / (za - zb)).clamp(0.0, 1.0);
        a = a.lerp(b, t);
    } else if zb < 0.0 {
        let t = (za / (za - zb)).clamp(0.0, 1.0);
        b = a.lerp(b, t);
    }

    if a.w < eps * 0.5 || b.w < eps * 0.5 || !a.is_finite() || !b.is_finite() {
        return None;
    }
    Some((a, b))
}

/// `f32` companion of `clip_segment_near_plane_f64` for GPU line quad expansion.
pub fn clip_segment_near_plane_f32(a: Vec4, b: Vec4, w_eps: f32) -> Option<(Vec4, Vec4)> {
    let (ca, cb) = clip_segment_near_plane_f64(a.as_dvec4(), b.as_dvec4(), f64::from(w_eps))?;
    Some((ca.as_vec4(), cb.as_vec4()))
}

/// Clips a clip-space triangle against the near plane (`z + w >= 0` and `w >= eps`), returning 0, 1, or 2 triangles.
pub fn clip_triangle_near_plane_f64(tri: [DVec4; 3], w_eps: f64) -> Vec<[DVec4; 3]> {
    clip_triangle_near_plane_with_attr_f64([(tri[0], 0.0), (tri[1], 0.0), (tri[2], 0.0)], w_eps)
        .into_iter()
        .map(|[(a, _), (b, _), (c, _)]| [a, b, c])
        .collect()
}

/// Clips a clip-space triangle carrying a per-vertex scalar attribute (e.g. world Z height)
/// against the near plane (`w >= eps` and `z + w >= 0`), interpolating the attribute with the
/// exact clip parameter so contact AO / shading never jumps across the near plane.
pub fn clip_triangle_near_plane_with_attr_f64(
    tri: [(DVec4, f64); 3],
    w_eps: f64,
) -> Vec<[(DVec4, f64); 3]> {
    if !w_eps.is_finite()
        || !tri
            .iter()
            .all(|(p, attr)| p.is_finite() && attr.is_finite())
    {
        return Vec::new();
    }
    let eps = w_eps.max(1e-6);
    let poly = clip_poly_halfspace_dvec4_attr(&tri, |p| p.w - eps);
    if poly.len() < 3 {
        return Vec::new();
    }
    let poly = clip_poly_halfspace_dvec4_attr(&poly, |p| p.z + p.w);
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() - 2);
    for i in 1..(poly.len() - 1) {
        let a = poly[0];
        let b = poly[i];
        let c = poly[i + 1];
        if a.0.is_finite()
            && b.0.is_finite()
            && c.0.is_finite()
            && a.1.is_finite()
            && b.1.is_finite()
            && c.1.is_finite()
        {
            out.push([a, b, c]);
        }
    }
    out
}

fn clip_poly_halfspace_dvec4_attr(
    poly: &[(DVec4, f64)],
    eval: impl Fn(DVec4) -> f64,
) -> Vec<(DVec4, f64)> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    if poly.is_empty() {
        return out;
    }
    let n = poly.len();
    for i in 0..n {
        let (a, za) = poly[i];
        let (b, zb) = poly[(i + 1) % n];
        let da = eval(a);
        let db = eval(b);
        let a_in = da >= 0.0;
        let b_in = db >= 0.0;
        if a_in {
            out.push((a, za));
            if !b_in {
                let denom = da - db;
                if denom.abs() > 1e-12 {
                    let t = (da / denom).clamp(0.0, 1.0);
                    out.push((a.lerp(b, t), za + (zb - za) * t));
                }
            }
        } else if b_in {
            let denom = da - db;
            if denom.abs() > 1e-12 {
                let t = (da / denom).clamp(0.0, 1.0);
                out.push((a.lerp(b, t), za + (zb - za) * t));
            }
        }
    }
    out
}

pub fn bbox_corners(b: BBox3d) -> [Vec3d; 8] {
    [
        Vec3d::new(b.min.x, b.min.y, b.min.z),
        Vec3d::new(b.max.x, b.min.y, b.min.z),
        Vec3d::new(b.max.x, b.max.y, b.min.z),
        Vec3d::new(b.min.x, b.max.y, b.min.z),
        Vec3d::new(b.min.x, b.min.y, b.max.z),
        Vec3d::new(b.max.x, b.min.y, b.max.z),
        Vec3d::new(b.max.x, b.max.y, b.max.z),
        Vec3d::new(b.min.x, b.max.y, b.max.z),
    ]
}
