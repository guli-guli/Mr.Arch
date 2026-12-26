//! Double-precision rational NURBS curve & surface constructors (`CIRCLE`, `ARC`,
//! `INTERPCRV`, `LOFT`, `VAULT`) producing spec-valid [`NurbsCurveData`] and
//! [`NurbsSurfaceData`] in right-handed Z-up `f64` millimeters.

use mrarch_core::{BimElement, CoreError, Document, NurbsCurveData, NurbsSurfaceData, Vec3d};

/// Evaluates Cox-de Boor B-spline basis functions `N_{0..n-1, p}(t)` on `knots` (`len == n + p + 1`).
pub fn cox_de_boor_basis(n: usize, degree: usize, knots: &[f64], t_raw: f64) -> Vec<f64> {
    let mut b = vec![0.0; n];
    if n == 0 || knots.len() != n + degree + 1 {
        return b;
    }
    let t_min = knots[degree];
    let t_max = knots[n];
    let t = t_raw.clamp(t_min, t_max);
    if (t - t_max).abs() <= 1e-12 {
        b[n - 1] = 1.0;
        return b;
    }

    for i in 0..n {
        if t >= knots[i] && t < knots[i + 1] {
            b[i] = 1.0;
        }
    }

    for d in 1..=degree {
        let mut next = vec![0.0; n];
        for i in 0..n {
            let d1 = knots[i + d] - knots[i];
            let t1 = if d1.abs() > 1e-12 {
                ((t - knots[i]) / d1) * b[i]
            } else {
                0.0
            };
            let t2 = if i + 1 < n {
                let d2 = knots[i + d + 1] - knots[i + 1];
                if d2.abs() > 1e-12 {
                    ((knots[i + d + 1] - t) / d2) * b[i + 1]
                } else {
                    0.0
                }
            } else {
                0.0
            };
            next[i] = t1 + t2;
        }
        b = next;
    }
    b
}

/// Evaluates a rational [`NurbsCurveData`] at parameter `t`.
pub fn eval_nurbs_curve(curve: &NurbsCurveData, t: f64) -> Vec3d {
    let n = curve.control_points.len();
    let basis = cox_de_boor_basis(n, curve.degree, &curve.knots, t);
    let mut num = Vec3d::ZERO;
    let mut den = 0.0;
    for i in 0..n {
        let w = basis[i] * curve.weights[i];
        num += curve.control_points[i] * w;
        den += w;
    }
    if den.abs() > 1e-15 {
        num / den
    } else {
        curve.control_points.first().copied().unwrap_or(Vec3d::ZERO)
    }
}

/// Evaluates a rational [`NurbsSurfaceData`] at parameters `(u, v)`.
pub fn eval_nurbs_surface(surface: &NurbsSurfaceData, u: f64, v: f64) -> Vec3d {
    let nu = surface.control_grid.len();
    let nv = surface.control_grid.first().map_or(0, Vec::len);
    let bu = cox_de_boor_basis(nu, surface.degree_u, &surface.knots_u, u);
    let bv = cox_de_boor_basis(nv, surface.degree_v, &surface.knots_v, v);

    let mut num = Vec3d::ZERO;
    let mut den = 0.0;
    for (i, &ui) in bu.iter().enumerate() {
        if ui.abs() <= 1e-15 {
            continue;
        }
        for (j, &vj) in bv.iter().enumerate() {
            if vj.abs() <= 1e-15 {
                continue;
            }
            let w = ui * vj * surface.weight_grid[i][j];
            num += surface.control_grid[i][j] * w;
            den += w;
        }
    }
    if den.abs() > 1e-15 {
        num / den
    } else {
        surface
            .control_grid
            .first()
            .and_then(|r| r.first())
            .copied()
            .unwrap_or(Vec3d::ZERO)
    }
}

/// Exact 9-point quadratic rational NURBS circle in the horizontal plane `z = center.z`.
pub fn build_nurbs_circle_curve(
    center: Vec3d,
    radius_mm: f64,
) -> Result<NurbsCurveData, CoreError> {
    if !radius_mm.is_finite() || radius_mm <= 0.0 {
        return Err(CoreError::InvalidGeometry(
            "NURBS circle radius must be > 0 mm".into(),
        ));
    }
    let r = radius_mm;
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let control_points = vec![
        center + Vec3d::new(r, 0.0, 0.0),
        center + Vec3d::new(r, r, 0.0),
        center + Vec3d::new(0.0, r, 0.0),
        center + Vec3d::new(-r, r, 0.0),
        center + Vec3d::new(-r, 0.0, 0.0),
        center + Vec3d::new(-r, -r, 0.0),
        center + Vec3d::new(0.0, -r, 0.0),
        center + Vec3d::new(r, -r, 0.0),
        center + Vec3d::new(r, 0.0, 0.0),
    ];
    let weights = vec![1.0, w, 1.0, w, 1.0, w, 1.0, w, 1.0];
    let knots = vec![
        0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0,
    ];
    let crv = NurbsCurveData {
        degree: 2,
        control_points,
        weights,
        knots,
    };
    debug_assert!(crv.is_valid_shape());
    Ok(crv)
}

fn validate_surface_thickness(thickness_mm: f64) -> Result<f64, CoreError> {
    if !thickness_mm.is_finite() || thickness_mm < 0.0 {
        return Err(CoreError::InvalidGeometry(
            "NURBS surface thickness must be finite and >= 0 mm".into(),
        ));
    }
    Ok(thickness_mm)
}

/// Builds a planar rational NURBS circular disk surface (`v = 0` is the exact perimeter circle
/// so `LOFT` can extract the perimeter curve losslessly, and `v = 1` uses a small non-zero
/// inner micro-ring so `du × dv` remains strictly non-singular everywhere for `mrarch-kernel`).
pub fn build_nurbs_disk_surface(
    center: Vec3d,
    radius_mm: f64,
    thickness_mm: f64,
) -> Result<NurbsSurfaceData, CoreError> {
    let thickness_mm = validate_surface_thickness(thickness_mm)?;
    let circle = build_nurbs_circle_curve(center, radius_mm)?;
    let max_coord = center.abs().max_element().max(radius_mm).max(1.0);
    let min_safe_r = (max_coord * 1e-9).max(1e-3);
    let inner_r = (radius_mm * 1e-5).clamp(
        min_safe_r.min(radius_mm * 0.05),
        (radius_mm * 0.05)
            .min(0.05)
            .max(min_safe_r.min(radius_mm * 0.05)),
    );
    let inner_ratio = inner_r / radius_mm;

    let control_grid: Vec<Vec<Vec3d>> = circle
        .control_points
        .iter()
        .map(|&p| {
            let p_inner = center + (p - center) * inner_ratio;
            vec![p, p_inner]
        })
        .collect();
    let weight_grid: Vec<Vec<f64>> = circle.weights.iter().map(|&w| vec![w, w]).collect();
    let surf = NurbsSurfaceData {
        degree_u: 2,
        degree_v: 1,
        control_grid,
        weight_grid,
        knots_u: circle.knots,
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        thickness_mm,
    };
    debug_assert!(surf.is_valid_shape());
    Ok(surf)
}

/// Builds an exact rational quadratic NURBS circular arc in an arbitrary 3D plane
/// parameterized by `(center, e1, e2, radius_mm, start_rad, sweep_rad)`.
fn build_planar_nurbs_arc(
    center: Vec3d,
    e1: Vec3d,
    e2: Vec3d,
    radius_mm: f64,
    start_rad: f64,
    sweep_rad: f64,
) -> Result<NurbsCurveData, CoreError> {
    if !center.is_finite() || !radius_mm.is_finite() || radius_mm <= 0.0 {
        return Err(CoreError::InvalidGeometry(
            "NURBS arc radius must be > 0 mm".into(),
        ));
    }
    if !start_rad.is_finite()
        || !sweep_rad.is_finite()
        || sweep_rad.abs() < 1e-7
        || sweep_rad.abs() > std::f64::consts::TAU + 1e-9
    {
        return Err(CoreError::InvalidGeometry(
            "NURBS arc sweep angle must be non-zero and within [-360°, +360°]".into(),
        ));
    }

    let sweep_clamped = sweep_rad.clamp(-std::f64::consts::TAU, std::f64::consts::TAU);
    let half_pi = std::f64::consts::FRAC_PI_2;
    let n_segs = ((sweep_clamped.abs() / half_pi).ceil() as usize).clamp(1, 4);
    let seg_sweep = sweep_clamped / (n_segs as f64);
    let w_mid = (seg_sweep * 0.5).cos();
    if !w_mid.is_finite() || w_mid <= 1e-6 {
        return Err(CoreError::InvalidGeometry(
            "NURBS arc segment weight must be > 1e-6".into(),
        ));
    }

    let pt_at = |ang: f64, scale: f64| -> Vec3d {
        center + (e1 * ang.cos() + e2 * ang.sin()) * (radius_mm * scale)
    };

    let mut control_points = Vec::with_capacity(2 * n_segs + 1);
    let mut weights = Vec::with_capacity(2 * n_segs + 1);
    control_points.push(pt_at(start_rad, 1.0));
    weights.push(1.0);

    for k in 0..n_segs {
        let a0 = start_rad + (k as f64) * seg_sweep;
        let a1 = a0 + seg_sweep;
        let am = (a0 + a1) * 0.5;
        control_points.push(pt_at(am, 1.0 / w_mid));
        weights.push(w_mid);
        control_points.push(pt_at(a1, 1.0));
        weights.push(1.0);
    }

    let mut knots = Vec::with_capacity(control_points.len() + 3);
    knots.extend_from_slice(&[0.0, 0.0, 0.0]);
    for k in 1..n_segs {
        let u = (k as f64) / (n_segs as f64);
        knots.push(u);
        knots.push(u);
    }
    knots.extend_from_slice(&[1.0, 1.0, 1.0]);

    let crv = NurbsCurveData {
        degree: 2,
        control_points,
        weights,
        knots,
    };
    debug_assert!(crv.is_valid_shape());
    Ok(crv)
}

/// Exact rational quadratic NURBS circular arc in XY from `(center, radius_mm, start_deg, end_deg)`.
pub fn build_nurbs_arc_curve(
    center: Vec3d,
    radius_mm: f64,
    start_deg: f64,
    end_deg: f64,
) -> Result<NurbsCurveData, CoreError> {
    let start_rad = start_deg.to_radians();
    let sweep_rad = (end_deg - start_deg).to_radians();
    build_planar_nurbs_arc(center, Vec3d::X, Vec3d::Y, radius_mm, start_rad, sweep_rad)
}

/// Exact rational quadratic NURBS circular arc passing through 3 non-collinear 3D points
/// `(p_start, p_through, p_end)` (supports both horizontal plan arcs and vertical 3D arches).
pub fn build_nurbs_arc_3pt(
    p_start: Vec3d,
    p_through: Vec3d,
    p_end: Vec3d,
) -> Result<NurbsCurveData, CoreError> {
    let u_vec = p_through - p_start;
    let v_vec = p_end - p_start;
    let normal = u_vec.cross(v_vec);
    let u_len = u_vec.length();
    if u_len < 1e-6 || v_vec.length() < 1e-6 || normal.length() < 1e-4 {
        return Err(CoreError::InvalidGeometry(
            "3-point NURBS arc requires 3 distinct, non-collinear points".into(),
        ));
    }

    let e1 = u_vec / u_len;
    let n_unit = normal.normalize();
    let e2 = n_unit.cross(e1).normalize();

    // Coordinates in local 2D plane with p_start = (0, 0), p_through = (x1, 0), p_end = (x2, y2)
    let x1 = u_len;
    let x2 = v_vec.dot(e1);
    let y2 = v_vec.dot(e2);
    if y2.abs() < 1e-6 {
        return Err(CoreError::InvalidGeometry(
            "3-point NURBS arc points are nearly collinear".into(),
        ));
    }

    // Circumcenter `(cx, cy)` equidistant from `(0,0)`, `(x1,0)`, and `(x2,y2)`
    let cx = 0.5 * x1;
    let cy = (x2 * x2 + y2 * y2 - x1 * x2) / (2.0 * y2);
    let radius = (cx * cx + cy * cy).sqrt();
    let center_3d = p_start + e1 * cx + e2 * cy;

    let ang0 = (-cy).atan2(-cx);
    let ang_mid = (-cy).atan2(x1 - cx);
    let ang2 = (y2 - cy).atan2(x2 - cx);

    let tau = std::f64::consts::TAU;
    let ccw_to_mid = (ang_mid - ang0).rem_euclid(tau);
    let ccw_to_end = (ang2 - ang0).rem_euclid(tau);
    let sweep = if ccw_to_mid < ccw_to_end {
        ccw_to_end
    } else {
        ccw_to_end - tau
    };

    build_planar_nurbs_arc(center_3d, e1, e2, radius, ang0, sweep)
}

/// Solves `A * X = B` (`n × n` dense matrix `A`, `n` 3D RHS vectors `B`) with partial pivoting.
fn solve_linear_vec3(mut a: Vec<Vec<f64>>, mut rhs: Vec<Vec3d>) -> Option<Vec<Vec3d>> {
    let n = rhs.len();
    for col in 0..n {
        let mut pivot = col;
        let mut max_abs = a[col][col].abs();
        for (row, r_vals) in a.iter().enumerate().take(n).skip(col + 1) {
            if r_vals[col].abs() > max_abs {
                max_abs = r_vals[col].abs();
                pivot = row;
            }
        }
        if max_abs < 1e-12 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            rhs.swap(col, pivot);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let factor = a[row][col] / diag;
            if factor.abs() <= 1e-15 {
                continue;
            }
            for k in col..n {
                a[row][k] -= factor * a[col][k];
            }
            let rhs_col = rhs[col];
            rhs[row] -= rhs_col * factor;
        }
    }

    let mut x = vec![Vec3d::ZERO; n];
    for row in (0..n).rev() {
        let mut sum = rhs[row];
        for k in (row + 1)..n {
            sum -= x[k] * a[row][k];
        }
        x[row] = sum / a[row][row];
    }
    Some(x)
}

/// Solves `A * X = B` (`n × n` dense matrix `A`, `n` 4D homogeneous RHS vectors `[wx, wy, wz, w]`).
fn solve_linear_vec4(mut a: Vec<Vec<f64>>, mut rhs: Vec<[f64; 4]>) -> Option<Vec<[f64; 4]>> {
    let n = rhs.len();
    for col in 0..n {
        let mut pivot = col;
        let mut max_abs = a[col][col].abs();
        for (row, r_vals) in a.iter().enumerate().take(n).skip(col + 1) {
            if r_vals[col].abs() > max_abs {
                max_abs = r_vals[col].abs();
                pivot = row;
            }
        }
        if !max_abs.is_finite() || max_abs < 1e-12 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            rhs.swap(col, pivot);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let factor = a[row][col] / diag;
            if factor.abs() <= 1e-15 {
                continue;
            }
            for k in col..n {
                a[row][k] -= factor * a[col][k];
            }
            let rhs_col = rhs[col];
            for c in 0..4 {
                rhs[row][c] -= rhs_col[c] * factor;
            }
        }
    }

    let mut x = vec![[0.0; 4]; n];
    for row in (0..n).rev() {
        let mut sum = rhs[row];
        for k in (row + 1)..n {
            let coeff = a[row][k];
            for c in 0..4 {
                sum[c] -= x[k][c] * coeff;
            }
        }
        let inv = 1.0 / a[row][row];
        for c in 0..4 {
            x[row][c] = sum[c] * inv;
        }
    }
    Some(x)
}

/// Builds a clamped B-spline knot vector (`len == n + degree + 1`) via Piegl & Tiller knot averaging.
fn averaged_clamped_knots(params: &[f64], degree: usize) -> Vec<f64> {
    let n = params.len();
    let mut knots = vec![0.0; n + degree + 1];
    for j in 1..(n - degree) {
        let sum: f64 = params[j..(j + degree)].iter().sum();
        knots[j + degree] = sum / (degree as f64);
    }
    for k in &mut knots[n..] {
        *k = 1.0;
    }
    knots
}

/// Fits an interpolating NURBS curve (`degree` in `1..=3`) passing directly through `points`.
pub fn build_nurbs_interp_curve(
    points: &[Vec3d],
    requested_degree: usize,
) -> Result<NurbsCurveData, CoreError> {
    if points.len() < 2 {
        return Err(CoreError::InvalidGeometry(
            "INTERPCRV requires at least 2 points".into(),
        ));
    }
    if points.len() > 64 {
        return Err(CoreError::InvalidGeometry(
            "INTERPCRV supports at most 64 interpolation points".into(),
        ));
    }

    // Filter consecutive duplicate points within 1e-6 mm
    let mut clean: Vec<Vec3d> = Vec::with_capacity(points.len());
    for &p in points {
        if !p.is_finite() {
            return Err(CoreError::InvalidGeometry(
                "non-finite point in INTERPCRV".into(),
            ));
        }
        if clean.last().is_none_or(|last| last.distance(p) > 1e-6) {
            clean.push(p);
        }
    }
    let n = clean.len();
    if n < 2 {
        return Err(CoreError::InvalidGeometry(
            "INTERPCRV points cannot all be identical".into(),
        ));
    }

    let degree = requested_degree.clamp(1, 3).min(n - 1);
    let mut chords = vec![0.0; n];
    let mut total_len = 0.0;
    for i in 1..n {
        total_len += clean[i].distance(clean[i - 1]);
        chords[i] = total_len;
    }
    if total_len < 1e-6 {
        return Err(CoreError::InvalidGeometry(
            "INTERPCRV total curve length must be > 0".into(),
        ));
    }
    for c in &mut chords {
        *c /= total_len;
    }
    chords[n - 1] = 1.0;

    let knots = averaged_clamped_knots(&chords, degree);
    let mut mat = Vec::with_capacity(n);
    for &t in &chords {
        mat.push(cox_de_boor_basis(n, degree, &knots, t));
    }

    let control_points = solve_linear_vec3(mat, clean).ok_or_else(|| {
        CoreError::InvalidGeometry("failed to solve NURBS curve interpolation system".into())
    })?;
    let crv = NurbsCurveData {
        degree,
        weights: vec![1.0; n],
        control_points,
        knots,
    };
    debug_assert!(crv.is_valid_shape());
    Ok(crv)
}

/// Extrudes a [`NurbsCurveData`] along `extrude_vec` into a valid tensor-product
/// [`NurbsSurfaceData`] (`v = 0` preserves the exact input curve).
pub fn build_nurbs_extruded_curve_surface(
    curve: &NurbsCurveData,
    extrude_vec: Vec3d,
    thickness_mm: f64,
) -> Result<NurbsSurfaceData, CoreError> {
    let thickness_mm = validate_surface_thickness(thickness_mm)?;
    if !curve.is_valid_shape() {
        return Err(CoreError::InvalidGeometry(
            "invalid input NurbsCurveData".into(),
        ));
    }
    if !extrude_vec.is_finite() || extrude_vec.length() < 1e-3 {
        return Err(CoreError::InvalidGeometry(
            "NURBS extrusion vector length must be > 0".into(),
        ));
    }
    let control_grid = curve
        .control_points
        .iter()
        .map(|&p| vec![p, p + extrude_vec])
        .collect();
    let weight_grid = curve.weights.iter().map(|&w| vec![w, w]).collect();
    let surf = NurbsSurfaceData {
        degree_u: curve.degree,
        degree_v: 1,
        control_grid,
        weight_grid,
        knots_u: curve.knots.clone(),
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        thickness_mm,
    };
    debug_assert!(surf.is_valid_shape());
    Ok(surf)
}

/// Lofts 2 or more [`NurbsCurveData`] section profiles into a smooth tensor-product
/// [`NurbsSurfaceData`], interpolating rational profiles in homogeneous `(w*P, w)` space.
pub fn build_nurbs_loft_surface(
    profiles: &[NurbsCurveData],
    thickness_mm: f64,
) -> Result<NurbsSurfaceData, CoreError> {
    let thickness_mm = validate_surface_thickness(thickness_mm)?;
    if profiles.len() < 2 {
        return Err(CoreError::InvalidGeometry(
            "LOFT requires at least 2 section curves".into(),
        ));
    }
    if profiles.iter().any(|c| {
        !c.is_valid_shape()
            || c.weights.iter().any(|&w| !w.is_finite() || w <= 0.0)
            || c.control_points.iter().any(|p| !p.is_finite())
    }) {
        return Err(CoreError::InvalidGeometry(
            "all LOFT profile curves must have valid NURBS topology and positive weights".into(),
        ));
    }

    let first = &profiles[0];
    let compatible = profiles.iter().all(|c| {
        c.degree == first.degree
            && c.control_points.len() == first.control_points.len()
            && c.knots.len() == first.knots.len()
            && c.knots
                .iter()
                .zip(&first.knots)
                .all(|(a, b)| (a - b).abs() < 1e-9)
    });

    // Homogenize profiles along `u` if degrees or knot vectors differ
    let unified: Vec<NurbsCurveData> = if compatible {
        profiles.to_vec()
    } else {
        let sample_count = profiles
            .iter()
            .map(|c| c.control_points.len())
            .max()
            .unwrap_or(9)
            .clamp(5, 25);
        let target_deg = profiles
            .iter()
            .map(|c| c.degree)
            .max()
            .unwrap_or(3)
            .clamp(1, 3)
            .min(sample_count - 1);
        let uniform_params: Vec<f64> = (0..sample_count)
            .map(|i| i as f64 / (sample_count - 1) as f64)
            .collect();
        let shared_knots_u = averaged_clamped_knots(&uniform_params, target_deg);
        let mut basis_mat = Vec::with_capacity(sample_count);
        for &u in &uniform_params {
            basis_mat.push(cox_de_boor_basis(
                sample_count,
                target_deg,
                &shared_knots_u,
                u,
            ));
        }

        let mut out = Vec::with_capacity(profiles.len());
        for c in profiles {
            let u_min = c.knots[c.degree];
            let u_max = c.knots[c.control_points.len()];
            let sampled: Vec<Vec3d> = uniform_params
                .iter()
                .map(|&s| eval_nurbs_curve(c, u_min + (u_max - u_min) * s))
                .collect();
            let cps = solve_linear_vec3(basis_mat.clone(), sampled).ok_or_else(|| {
                CoreError::InvalidGeometry(
                    "failed to solve heterogeneous loft profile resampling".into(),
                )
            })?;
            out.push(NurbsCurveData {
                degree: target_deg,
                control_points: cps,
                weights: vec![1.0; sample_count],
                knots: shared_knots_u.clone(),
            });
        }
        out
    };

    let nu = unified[0].control_points.len();
    let nv = unified.len();
    let degree_u = unified[0].degree;
    let knots_u = unified[0].knots.clone();
    let degree_v = (nv - 1).clamp(1, 3);
    let v_params: Vec<f64> = (0..nv).map(|j| j as f64 / (nv - 1) as f64).collect();
    let knots_v = averaged_clamped_knots(&v_params, degree_v);

    let mut control_grid = vec![vec![Vec3d::ZERO; nv]; nu];
    let mut weight_grid = vec![vec![1.0; nv]; nu];

    if nv >= 3 {
        let mut mat_v = Vec::with_capacity(nv);
        for &vp in &v_params {
            mat_v.push(cox_de_boor_basis(nv, degree_v, &knots_v, vp));
        }
        for i in 0..nu {
            let rhs_4d: Vec<[f64; 4]> = unified
                .iter()
                .map(|c| {
                    let w = c.weights[i];
                    let p = c.control_points[i];
                    [p.x * w, p.y * w, p.z * w, w]
                })
                .collect();
            let solved = solve_linear_vec4(mat_v.clone(), rhs_4d).ok_or_else(|| {
                CoreError::InvalidGeometry(
                    "failed to solve homogeneous V-interpolation system for LOFT".into(),
                )
            })?;
            for (j, hom) in solved.into_iter().enumerate() {
                let w = hom[3];
                if !w.is_finite() || w <= 1e-6 {
                    return Err(CoreError::InvalidGeometry(
                        "LOFT homogeneous interpolation yielded non-positive rational weight"
                            .into(),
                    ));
                }
                let p = Vec3d::new(hom[0], hom[1], hom[2]) / w;
                if !p.is_finite() {
                    return Err(CoreError::InvalidGeometry(
                        "LOFT homogeneous interpolation yielded non-finite control point".into(),
                    ));
                }
                control_grid[i][j] = p;
                weight_grid[i][j] = w;
            }
        }
    } else {
        for i in 0..nu {
            for j in 0..nv {
                let w = unified[j].weights[i];
                let p = unified[j].control_points[i];
                if !w.is_finite() || w <= 1e-6 || !p.is_finite() {
                    return Err(CoreError::InvalidGeometry(
                        "invalid control point or weight in LOFT section".into(),
                    ));
                }
                control_grid[i][j] = p;
                weight_grid[i][j] = w;
            }
        }
    }

    let surf = NurbsSurfaceData {
        degree_u,
        degree_v,
        control_grid,
        weight_grid,
        knots_u,
        knots_v,
        thickness_mm,
    };
    if !surf.is_valid_shape() {
        return Err(CoreError::InvalidGeometry(
            "failed to construct valid lofted NurbsSurfaceData".into(),
        ));
    }
    Ok(surf)
}

/// Builds a doubly-curved quadratic rational NURBS vault / canopy (`3 × 3` control grid,
/// `degree_u = 2`, `degree_v = 2`) spanning `[origin.x .. origin.x + span_mm] × [origin.y .. origin.y + depth_mm]`,
/// springing from `origin.z` at all 4 corner supports and reaching exact evaluated apex elevation
/// `origin.z + rise_mm` at `(u = 0.5, v = 0.5)`.
pub fn build_nurbs_vault_surface(
    origin: Vec3d,
    span_mm: f64,
    depth_mm: f64,
    rise_mm: f64,
    eave_rise_ratio: f64,
    thickness_mm: f64,
) -> Result<NurbsSurfaceData, CoreError> {
    if !span_mm.is_finite()
        || !depth_mm.is_finite()
        || !rise_mm.is_finite()
        || span_mm <= 0.0
        || depth_mm <= 0.0
        || rise_mm <= 0.0
    {
        return Err(CoreError::InvalidGeometry(
            "vault span, depth, and rise must all be > 0 mm".into(),
        ));
    }
    let thickness_mm = validate_surface_thickness(thickness_mm)?;

    let x0 = origin.x;
    let xm = origin.x + span_mm * 0.5;
    let x1 = origin.x + span_mm;
    let y0 = origin.y;
    let ym = origin.y + depth_mm * 0.5;
    let y1 = origin.y + depth_mm;
    let z0 = origin.z;

    let ratio = eave_rise_ratio.clamp(0.25, 1.25);
    let w_edge = 0.85_f64;

    // A barrel vault (`ratio ~= 1.0`) maintains an invariant cross-section profile along depth (`v`),
    // keeping straight side eaves at `z0` and constant crown height `z0 + rise_mm`.
    if (ratio - 1.0).abs() <= 1e-6 {
        let z_ctrl_arch = z0 + ((1.0 + w_edge) / w_edge) * rise_mm;
        let control_grid = vec![
            vec![
                Vec3d::new(x0, y0, z0),
                Vec3d::new(x0, ym, z0),
                Vec3d::new(x0, y1, z0),
            ],
            vec![
                Vec3d::new(xm, y0, z_ctrl_arch),
                Vec3d::new(xm, ym, z_ctrl_arch),
                Vec3d::new(xm, y1, z_ctrl_arch),
            ],
            vec![
                Vec3d::new(x1, y0, z0),
                Vec3d::new(x1, ym, z0),
                Vec3d::new(x1, y1, z0),
            ],
        ];
        let weight_grid = vec![
            vec![1.0, 1.0, 1.0],
            vec![w_edge, w_edge, w_edge],
            vec![1.0, 1.0, 1.0],
        ];
        let surf = NurbsSurfaceData {
            degree_u: 2,
            degree_v: 2,
            control_grid,
            weight_grid,
            knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            knots_v: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            thickness_mm,
        };
        debug_assert!(surf.is_valid_shape());
        return Ok(surf);
    }

    let eave_arch_rise = rise_mm * ratio;
    let side_edge_rise = rise_mm * 0.18 * (1.0 - (ratio - 0.85).abs()).max(0.0);
    let w_center = 0.75_f64;

    // For a 3-point rational quadratic curve with weights [1, w_edge, 1] and ends at z0:
    // z(0.5) = (z0 + w_edge * z_ctrl) / (1 + w_edge) = z0 + target_rise
    let z_ctrl_arch_end = z0 + ((1.0 + w_edge) / w_edge) * eave_arch_rise;
    let z_ctrl_side_mid = z0 + ((1.0 + w_edge) / w_edge) * side_edge_rise;

    // Solve central control height `z_c` so tensor-product surface `S(0.5, 0.5).z == z0 + rise_mm`!
    // At u=0.5, v=0.5, B = [0.25, 0.5, 0.25]:
    let weights = [
        [1.0, w_edge, 1.0],
        [w_edge, w_center, w_edge],
        [1.0, w_edge, 1.0],
    ];
    let b = [0.25, 0.5, 0.25];
    let mut known_num_dz = 0.0;
    let mut total_den = 0.0;
    let prelim_dz = [
        [0.0, z_ctrl_side_mid - z0, 0.0],
        [z_ctrl_arch_end - z0, 0.0, z_ctrl_arch_end - z0],
        [0.0, z_ctrl_side_mid - z0, 0.0],
    ];
    for i in 0..3 {
        for j in 0..3 {
            let bw = b[i] * b[j] * weights[i][j];
            total_den += bw;
            if !(i == 1 && j == 1) {
                known_num_dz += bw * prelim_dz[i][j];
            }
        }
    }
    let center_bw = b[1] * b[1] * w_center;
    let z_ctrl_center = z0 + (total_den * rise_mm - known_num_dz) / center_bw;

    let control_grid = vec![
        vec![
            Vec3d::new(x0, y0, z0),
            Vec3d::new(x0, ym, z_ctrl_side_mid),
            Vec3d::new(x0, y1, z0),
        ],
        vec![
            Vec3d::new(xm, y0, z_ctrl_arch_end),
            Vec3d::new(xm, ym, z_ctrl_center),
            Vec3d::new(xm, y1, z_ctrl_arch_end),
        ],
        vec![
            Vec3d::new(x1, y0, z0),
            Vec3d::new(x1, ym, z_ctrl_side_mid),
            Vec3d::new(x1, y1, z0),
        ],
    ];
    let weight_grid = weights.into_iter().map(|r| r.to_vec()).collect();

    let surf = NurbsSurfaceData {
        degree_u: 2,
        degree_v: 2,
        control_grid,
        weight_grid,
        knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        thickness_mm,
    };
    debug_assert!(surf.is_valid_shape());
    Ok(surf)
}

/// Extracts the primary `u`-iso profile [`NurbsCurveData`] from a [`BimElement`]
/// (`NurbsSurface` `v = 0` boundary curve or circular `Column` base circle) so `LOFT`
/// works seamlessly even across stateless command invocations.
pub fn extract_element_profile_curve(doc: &Document, el: &BimElement) -> Option<NurbsCurveData> {
    match el {
        BimElement::NurbsSurface { surface, .. } => {
            if !surface.is_valid_shape() {
                return None;
            }
            let control_points: Vec<Vec3d> = surface.control_grid.iter().map(|r| r[0]).collect();
            let weights: Vec<f64> = surface.weight_grid.iter().map(|r| r[0]).collect();
            let crv = NurbsCurveData {
                degree: surface.degree_u,
                control_points,
                weights,
                knots: surface.knots_u.clone(),
            };
            crv.is_valid_shape().then_some(crv)
        }
        BimElement::Column {
            story_id,
            center,
            width_mm,
            depth_mm,
            circular: true,
            ..
        } => {
            let z = doc.story_elevation(*story_id);
            build_nurbs_circle_curve(
                Vec3d::new(center.x, center.y, z),
                (*width_mm + *depth_mm) * 0.25,
            )
            .ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_and_disk_surface_exact_rational_quadrature() {
        let center = Vec3d::new(1500.0, -2500.0, 900.0);
        let r = 2400.0;
        let crv = build_nurbs_circle_curve(center, r).unwrap();
        assert!(crv.is_valid_shape());

        for k in 0..=16 {
            let t = k as f64 / 16.0;
            let p = eval_nurbs_curve(&crv, t);
            assert!((p.z - center.z).abs() < 1e-9);
            assert!(
                ((p - center).length() - r).abs() < 1e-7,
                "deviation at t={t}: got {}",
                (p - center).length()
            );
        }

        let disk = build_nurbs_disk_surface(center, r, 50.0).unwrap();
        assert!(disk.is_valid_shape());
        let inner_dist = (eval_nurbs_surface(&disk, 0.37, 1.0) - center).length();
        assert!(
            inner_dist > 0.0 && inner_dist < 0.1,
            "got inner_dist={inner_dist}"
        );
        assert!(((eval_nurbs_surface(&disk, 0.37, 0.0) - center).length() - r).abs() < 1e-7);
        assert!(build_nurbs_circle_curve(center, 0.0).is_err());
    }

    #[test]
    fn three_point_and_angle_arcs_handle_arbitrary_3d_planes_and_reject_collinear() {
        // 270-degree multi-span arc in XY
        let arc270 = build_nurbs_arc_curve(Vec3d::ZERO, 1000.0, 0.0, 270.0).unwrap();
        assert!(arc270.is_valid_shape());
        assert_eq!(arc270.control_points.len(), 7); // 3 quadratic spans
        for k in 0..=12 {
            let p = eval_nurbs_curve(&arc270, k as f64 / 12.0);
            assert!((p.length() - 1000.0).abs() < 1e-6);
        }

        // Vertical semicircle arch in XZ plane from (-3000,0,0) through (0,0,3000) to (3000,0,0)
        let arch = build_nurbs_arc_3pt(
            Vec3d::new(-3000.0, 0.0, 0.0),
            Vec3d::new(0.0, 0.0, 3000.0),
            Vec3d::new(3000.0, 0.0, 0.0),
        )
        .unwrap();
        assert!(arch.is_valid_shape());
        let apex = eval_nurbs_curve(&arch, 0.5);
        assert!((apex - Vec3d::new(0.0, 0.0, 3000.0)).length() < 1e-5);

        // Collinear points must be rejected
        assert!(build_nurbs_arc_3pt(
            Vec3d::ZERO,
            Vec3d::new(1000.0, 0.0, 0.0),
            Vec3d::new(2000.0, 0.0, 0.0)
        )
        .is_err());
    }

    #[test]
    fn interp_curve_passes_through_all_input_points() {
        let pts = [
            Vec3d::new(0.0, 0.0, 0.0),
            Vec3d::new(2000.0, 1500.0, 1200.0),
            Vec3d::new(5000.0, -500.0, 2400.0),
            Vec3d::new(9000.0, 1000.0, 600.0),
        ];
        let crv = build_nurbs_interp_curve(&pts, 3).unwrap();
        assert!(crv.is_valid_shape());

        // Compute normalized chord parameters and verify exact interpolation
        let mut d = [0.0; 4];
        for i in 1..4 {
            d[i] = d[i - 1] + pts[i].distance(pts[i - 1]);
        }
        for i in 0..4 {
            let t = d[i] / d[3];
            let got = eval_nurbs_curve(&crv, t);
            assert!(
                got.distance(pts[i]) < 1e-5,
                "point {i} mismatch: expected {:?}, got {:?}",
                pts[i],
                got
            );
        }
    }

    #[test]
    fn heterogeneous_loft_unifies_rational_circle_and_cubic_spline() {
        let base_circle = build_nurbs_circle_curve(Vec3d::new(0.0, 0.0, 0.0), 2000.0).unwrap();
        let top_wave = build_nurbs_interp_curve(
            &[
                Vec3d::new(2500.0, 0.0, 4000.0),
                Vec3d::new(0.0, 2500.0, 4800.0),
                Vec3d::new(-2500.0, 0.0, 4000.0),
                Vec3d::new(0.0, -2500.0, 3400.0),
                Vec3d::new(2500.0, 0.0, 4000.0),
            ],
            3,
        )
        .unwrap();

        let surf = build_nurbs_loft_surface(&[base_circle, top_wave], 100.0).unwrap();
        assert!(surf.is_valid_shape());
        let p_bot = eval_nurbs_surface(&surf, 0.25, 0.0);
        let p_top = eval_nurbs_surface(&surf, 0.25, 1.0);
        assert!(p_bot.z.abs() < 1e-3);
        assert!(p_top.z > 3000.0);
    }

    #[test]
    fn c16_p0_1_p0_2_c18_p2_3_disk_non_singularity_arc_sweep_rational_loft_and_thickness() {
        // 1. C16 & [PR11-P0-1]: Disk surface has non-singular analytical normal (du x dv) even at v = 1.0
        let center = Vec3d::new(6000.0, 4000.0, 0.0);
        let disk = build_nurbs_disk_surface(center, 3000.0, 0.0).unwrap();
        for &v in &[0.0_f64, 0.5, 1.0] {
            for iu in 0..=8 {
                let u = iu as f64 / 8.0;
                let eps = 1e-5;
                let u0 = (u - eps).max(0.0);
                let u1 = (u + eps).min(1.0);
                let v0 = (v - eps).max(0.0);
                let v1 = (v + eps).min(1.0);
                let du = (eval_nurbs_surface(&disk, u1, v) - eval_nurbs_surface(&disk, u0, v))
                    / (u1 - u0);
                let dv = (eval_nurbs_surface(&disk, u, v1) - eval_nurbs_surface(&disk, u, v0))
                    / (v1 - v0);
                let n = du
                    .cross(dv)
                    .try_normalize()
                    .expect("disk normal must be non-singular at every (u, v) including v = 1.0");
                assert!((n - Vec3d::Z).length() < 1e-6, "u={u}, v={v}, n={n:?}");
            }
        }

        // 2. [PR11-P0-2]: Arc sweeps > 360 deg (720, 800, -400) are rejected cleanly
        assert!(build_nurbs_arc_curve(Vec3d::ZERO, 2000.0, 0.0, 720.0).is_err());
        assert!(build_nurbs_arc_curve(Vec3d::ZERO, 2000.0, 0.0, 800.0).is_err());
        assert!(build_nurbs_arc_curve(Vec3d::ZERO, 2000.0, 0.0, -400.0).is_err());
        assert!(build_nurbs_arc_curve(Vec3d::ZERO, 2000.0, 0.0, 360.0).is_ok());

        // 3. C18: Rational loft across 3 coaxial circles (r = 1000, 2000, 1000 at Z = 0, 1000, 2000)
        // hits the intermediate r = 2000 mm station accurately at all u!
        let c0 = build_nurbs_circle_curve(Vec3d::new(0.0, 0.0, 0.0), 1000.0).unwrap();
        let c1 = build_nurbs_circle_curve(Vec3d::new(0.0, 0.0, 1000.0), 2000.0).unwrap();
        let c2 = build_nurbs_circle_curve(Vec3d::new(0.0, 0.0, 2000.0), 1000.0).unwrap();
        let loft3 = build_nurbs_loft_surface(&[c0.clone(), c1, c2], 120.0).unwrap();
        for &(v, expected_r, expected_z) in &[
            (0.0, 1000.0, 0.0),
            (0.5, 2000.0, 1000.0),
            (1.0, 1000.0, 2000.0),
        ] {
            for &u in &[0.0, 0.125, 0.25, 0.625] {
                let p = eval_nurbs_surface(&loft3, u, v);
                let r_xy = (p.x * p.x + p.y * p.y).sqrt();
                assert!(
                    (r_xy - expected_r).abs() < 1e-6,
                    "at u={u}, v={v}: expected r={expected_r}, got {r_xy}"
                );
                assert!((p.z - expected_z).abs() < 1e-6);
            }
        }

        // 4. Barrel vault (`eave_rise_ratio == 1.0`) keeps constant cross-section along depth
        let barrel = build_nurbs_vault_surface(
            Vec3d::new(0.0, 0.0, 3300.0),
            12_000.0,
            8_000.0,
            2_000.0,
            1.0,
            120.0,
        )
        .unwrap();
        for &v in &[0.0, 0.25, 0.5, 0.75, 1.0] {
            assert!((eval_nurbs_surface(&barrel, 0.0, v).z - 3300.0).abs() < 1e-6);
            assert!((eval_nurbs_surface(&barrel, 1.0, v).z - 3300.0).abs() < 1e-6);
            assert!((eval_nurbs_surface(&barrel, 0.5, v).z - 5300.0).abs() < 1e-6);
        }

        // 5. [PR11-P2-3]: Negative or non-finite thickness_mm rejected across ALL NURBS surface constructors
        let ext_vec = Vec3d::new(0.0, 0.0, 500.0);
        let c_top = build_nurbs_circle_curve(Vec3d::new(0.0, 0.0, 1000.0), 1000.0).unwrap();
        for bad_t in [-1.0, -0.001, f64::NAN, f64::INFINITY] {
            assert!(build_nurbs_disk_surface(Vec3d::ZERO, 1000.0, bad_t).is_err());
            assert!(build_nurbs_extruded_curve_surface(&c0, ext_vec, bad_t).is_err());
            assert!(build_nurbs_loft_surface(&[c0.clone(), c_top.clone()], bad_t).is_err());
            assert!(
                build_nurbs_vault_surface(Vec3d::ZERO, 6000.0, 4000.0, 1500.0, 0.85, bad_t)
                    .is_err()
            );
        }
    }
}
