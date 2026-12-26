//! Constructors shared by the graph and kernel. Only core data types are needed.
use mrarch_core::{NurbsCurveData as Curve, NurbsSurfaceData as Surface, Vec3d};
use std::f64::consts::{FRAC_PI_2, TAU};
type Result<T> = std::result::Result<T, &'static str>;

pub fn valid_axis(k: &[f64], p: usize, n: usize) -> bool {
    p > 0
        && p < n
        && k.len() == n + p + 1
        && k.iter().all(|x| x.is_finite())
        && k.windows(2).all(|x| x[0] <= x[1])
        && k[p] < k[n]
        && (k[n + p] - k[0]).is_finite()
        && k[n + p] - k[0] <= 1e18
        && k.windows(2)
            .all(|v| v[0] == v[1] || (v[1] - v[0]).recip().is_finite())
        && (0..n).all(|i| k[i] < k[i + p + 1])
        && (p + 1..n).all(|i| k[i] == k[p] || k[i] == k[n] || k[i] > k[i - p])
}
fn valid_point(p: &Vec3d, w: &f64) -> bool {
    (1e-12..=1e12).contains(w) && p.is_finite() && p.abs().max_element() <= 1e15
}
pub fn valid_curve(c: &Curve) -> bool {
    c.is_valid_shape()
        && valid_axis(&c.knots, c.degree, c.weights.len())
        && c.control_points
            .iter()
            .zip(&c.weights)
            .all(|(p, w)| valid_point(p, w))
}
pub fn valid_surface(s: &Surface) -> bool {
    s.is_valid_shape()
        && s.thickness_mm.is_finite()
        && s.thickness_mm >= 0.
        && valid_axis(&s.knots_u, s.degree_u, s.control_grid.len())
        && valid_axis(&s.knots_v, s.degree_v, s.control_grid[0].len())
        && s.control_grid
            .iter()
            .flatten()
            .zip(s.weight_grid.iter().flatten())
            .all(|(p, w)| valid_point(p, w))
}
pub fn bezier_knots(p: usize, pieces: usize) -> Vec<f64> {
    std::iter::once(0.)
        .chain((0..=pieces).flat_map(|i| std::iter::repeat_n(i as f64 / pieces as f64, p)))
        .chain([1.])
        .collect()
}
pub fn arc(
    center: Vec3d,
    normal: Vec3d,
    start: Option<Vec3d>,
    radius: f64,
    sweep: f64,
) -> Result<Curve> {
    let n = normal.try_normalize().ok_or("invalid normal")?;
    let x = start.unwrap_or(if n.x.abs() < 0.95 { Vec3d::X } else { Vec3d::Y });
    let x = (x - n * n.dot(x))
        .try_normalize()
        .ok_or("invalid start direction")?;
    if !radius.is_finite() || radius <= 0. || !sweep.is_finite() || sweep == 0. || sweep.abs() > TAU
    {
        return Err("invalid arc radius or sweep");
    }
    let y = n.cross(x);
    let pieces = (sweep.abs() / FRAC_PI_2).ceil() as usize;
    let half = sweep / (2 * pieces) as f64;
    let mut control_points = vec![];
    let mut weights = vec![];
    for i in 0..=pieces * 2 {
        let w = if i % 2 == 0 { 1. } else { half.cos() };
        let a = half * i as f64;
        // Snap exact quadrant controls, including the repeated seam. This
        // avoids introducing tiny offsets at tangent plane intersections.
        let (cx, cy) = if sweep.abs() == TAU {
            let (u, v) = [
                (1., 0.),
                (1., 1.),
                (0., 1.),
                (-1., 1.),
                (-1., 0.),
                (-1., -1.),
                (0., -1.),
                (1., -1.),
                (1., 0.),
            ][i];
            (u, v * sweep.signum())
        } else {
            (a.cos() / w, a.sin() / w)
        };
        control_points.push(center + (x * cx + y * cy) * radius);
        weights.push(w);
    }
    let c = Curve {
        degree: 2,
        control_points,
        weights,
        knots: bezier_knots(2, pieces),
    };
    valid_curve(&c).then_some(c).ok_or("invalid arc controls")
}

// Natural end conditions. Solve the tridiagonal C2 system for knot
// tangents, then convert each Hermite interval to cubic Bezier form.
fn cubic_controls<T>(pts: &[T]) -> Vec<T>
where
    T: Copy
        + std::ops::Sub<Output = T>
        + std::ops::Add<Output = T>
        + std::ops::Mul<f64, Output = T>,
{
    let n = pts.len() - 1;
    let mut c = vec![0.5];
    let mut d = vec![(pts[1] - pts[0]) * 1.5];
    for i in 1..=n {
        let inv = 1. / (if i == n { 2. } else { 4. } - c[i - 1]);
        c.push(inv);
        d.push(((pts[(i + 1).min(n)] - pts[i - 1]) * 3. - d[i - 1]) * inv);
    }
    for i in (0..n).rev() {
        d[i] = d[i] - d[i + 1] * c[i];
    }
    let mut out = vec![pts[0]];
    for i in 0..n {
        out.extend([
            pts[i] + d[i] * (1. / 3.),
            pts[i + 1] - d[i + 1] * (1. / 3.),
            pts[i + 1],
        ])
    }
    out
}
pub fn interpolate(pts: &[Vec3d]) -> Result<Curve> {
    if pts.len() < 2 || pts.windows(2).any(|p| p[0] == p[1]) {
        return Err("distinct consecutive interpolation points required");
    }
    let control_points = cubic_controls(pts);
    let c = Curve {
        degree: 3,
        weights: vec![1.; control_points.len()],
        control_points,
        knots: bezier_knots(3, pts.len() - 1),
    };
    valid_curve(&c)
        .then_some(c)
        .ok_or("invalid interpolation controls")
}
/// Section parameter is U. V interpolates equally spaced stations in homogeneous space.
pub fn loft(curves: &[Curve], thickness_mm: f64) -> Result<Surface> {
    if curves.len() < 2 {
        return Err("loft needs at least two sections");
    }
    let a = &curves[0];
    if !curves
        .iter()
        .all(|c| valid_curve(c) && c.degree == a.degree && c.knots == a.knots)
    {
        return Err("incompatible loft sections");
    }
    if curves
        .windows(2)
        .any(|pair| pair[0].control_points == pair[1].control_points)
    {
        return Err("coincident loft sections");
    }
    // If a natural cubic overshoots the admissible weight range, switch
    // the entire homogeneous surface to piecewise linear interpolation.
    // This keeps each section exact and the numerator and weights in sync.
    let mut weight_grid = (0..a.weights.len())
        .map(|i| curves.iter().map(|c| c.weights[i]).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut degree_v = 1;
    if curves.len() > 2 {
        let cubic: Vec<_> = weight_grid.iter().map(|w| cubic_controls(w)).collect();
        if cubic.iter().flatten().all(|w| (1e-12..=1e12).contains(w)) {
            degree_v = 3;
            weight_grid = cubic;
        }
    }
    let mut control_grid = vec![];
    for (i, weights) in weight_grid.iter().enumerate() {
        let mut row: Vec<_> = curves.iter().map(|c| c.control_points[i]).collect();
        if degree_v == 3 {
            for (p, section) in row.iter_mut().zip(curves) {
                *p *= section.weights[i]
            }
            row = cubic_controls(&row);
            for (p, &weight) in row.iter_mut().zip(weights) {
                *p /= weight
            }
        }
        control_grid.push(row);
    }
    let s = Surface {
        degree_u: a.degree,
        degree_v,
        control_grid,
        weight_grid,
        knots_u: a.knots.clone(),
        knots_v: bezier_knots(degree_v, curves.len() - 1),
        thickness_mm,
    };
    valid_surface(&s)
        .then_some(s)
        .ok_or("invalid loft weights or thickness")
}
