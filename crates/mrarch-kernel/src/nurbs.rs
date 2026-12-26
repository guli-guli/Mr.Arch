//! Validated, positive-weight rational B-splines. Parameters use the original
//! knot domain. At a knot the right derivative is used, except at the end.
use crate::{nurbs_data as data, Geometry, KernelError};
use mrarch_core::{BodyMesh, EdgeKind, ElementCategory, ElementId, FeatureEdge, Plane3d, Vec3d};
pub use mrarch_core::{NurbsCurveData, NurbsSurfaceData};
use std::collections::BTreeMap;
use std::f64::consts::TAU;

type Result<T> = std::result::Result<T, KernelError>;
#[derive(Debug, Clone, PartialEq)]
pub struct NurbsCurve3d(NurbsCurveData);
#[derive(Debug, Clone, PartialEq)]
pub struct NurbsSurface3d(NurbsSurfaceData);

// Local nonzero basis and first two derivatives. Each Cox-de Boor step
// multiplies by an affine factor, so its second derivative vanishes.
fn basis(k: &[f64], p: usize, u: f64) -> (usize, Vec<[f64; 3]>) {
    let n = k.len() - p - 1;
    let u = u.max(k[p]).min(k[n]);
    let span = if u == k[n] {
        k.partition_point(|&t| t < u) - 1
    } else {
        k.partition_point(|&t| t <= u) - 1
    };
    let first = span - p;
    let mut b = vec![[0.; 3]; p + 1];
    b[p][0] = 1.;
    for d in 1..=p {
        for j in p - d..=p {
            let i = first + j;
            let mut a = [0.; 3];
            for (idx, lo, hi, sign) in [(j, i, i + d, 1.), (j + 1, i + 1, i + d + 1, -1.)] {
                // Only the previous degree's support contributes. Outside it
                // a tiny inactive span could evaluate as infinity times zero.
                if idx <= p - d || idx > p || k[lo] == k[hi] {
                    continue;
                }
                let t = if sign > 0. { u - k[lo] } else { k[hi] - u };
                let inv = 1. / (k[hi] - k[lo]);
                let [v, x, y] = b[idx];
                a[0] += t * inv * v;
                a[1] += (t * x + sign * v) * inv;
                a[2] += (t * y + 2. * sign * x) * inv;
            }
            b[j] = a;
        }
    }
    (first, b)
}

#[derive(Clone, Copy, Default)]
struct H(Vec3d, f64);
impl H {
    fn add(&mut self, p: Vec3d, w: f64) {
        self.0 += p * w;
        self.1 += w;
    }
    fn point(self) -> Vec3d {
        assert!(
            self.1 > 0. && self.1.is_finite(),
            "invalid homogeneous denominator"
        );
        self.0 / self.1
    }
    fn lerp(self, b: Self, t: f64) -> Self {
        Self(self.0.lerp(b.0, t), self.1 * (1. - t) + b.1 * t)
    }
}

impl NurbsCurve3d {
    /// Validate raw core data. All weights must be positive and finite.
    pub fn new(data: NurbsCurveData) -> Result<Self> {
        if !data::valid_curve(&data) {
            return Err(Geometry("invalid NURBS curve, knots or weights"));
        }
        Ok(Self(data))
    }
    pub fn data(&self) -> &NurbsCurveData {
        &self.0
    }
    pub fn into_data(self) -> NurbsCurveData {
        self.0
    }
    pub fn domain(&self) -> (f64, f64) {
        let c = &self.0;
        (c.knots[c.degree], c.knots[c.weights.len()])
    }
    fn spans(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        let c = &self.0;
        c.knots[c.degree..=c.weights.len()]
            .windows(2)
            .filter(|w| w[0] < w[1])
            .map(|w| (w[0], w[1]))
    }
    fn jet(&self, u: f64) -> [Vec3d; 3] {
        let c = &self.0;
        let (i, b) = basis(&c.knots, c.degree, u);
        let mut h = [H::default(); 3];
        for (j, row) in b.iter().enumerate() {
            for (a, t) in h.iter_mut().zip(row) {
                a.add(c.control_points[i + j], c.weights[i + j] * t)
            }
        }
        let x = h[0].point();
        let d = (h[1].0 - x * h[1].1) / h[0].1;
        [x, d, (h[2].0 - x * h[2].1 - d * (2. * h[1].1)) / h[0].1]
    }
    pub fn eval(&self, u: f64) -> Vec3d {
        self.jet(u)[0]
    }
    pub fn deriv1(&self, u: f64) -> Vec3d {
        self.jet(u)[1]
    }
    pub fn deriv2(&self, u: f64) -> Vec3d {
        self.jet(u)[2]
    }
    pub fn tangent(&self, u: f64) -> Vec3d {
        self.deriv1(u).normalize_or_zero()
    }
    pub fn curvature(&self, u: f64) -> f64 {
        let [_, a, b] = self.jet(u);
        if a.length_squared() == 0. {
            0.
        } else {
            a.cross(b).length() / a.length().powi(3)
        }
    }
    pub fn line(a: Vec3d, b: Vec3d) -> Result<Self> {
        Self::polyline([a, b])
    }
    pub fn polyline(pts: impl AsRef<[Vec3d]>) -> Result<Self> {
        let p = pts.as_ref();
        if p.len() < 2 || p.windows(2).any(|q| q[0] == q[1]) {
            return Err(Geometry("degenerate polyline"));
        }
        Self::new(NurbsCurveData {
            degree: 1,
            control_points: p.to_vec(),
            weights: vec![1.; p.len()],
            knots: data::bezier_knots(1, p.len() - 1),
        })
    }
    pub fn circle(center: Vec3d, normal: Vec3d, radius: f64) -> Result<Self> {
        Self::new(data::arc(center, normal, None, radius, TAU).map_err(Geometry)?)
    }
    pub fn arc_center_sweep(
        center: Vec3d,
        normal: Vec3d,
        start_dir: Vec3d,
        radius: f64,
        sweep_rad: f64,
    ) -> Result<Self> {
        Self::new(data::arc(center, normal, Some(start_dir), radius, sweep_rad).map_err(Geometry)?)
    }
    pub fn arc_3pt(p0: Vec3d, pm: Vec3d, p1: Vec3d) -> Result<Self> {
        let (a, b) = (pm - p0, p1 - p0);
        let n = a.cross(b);
        let axis = n.try_normalize().ok_or(Geometry("collinear arc points"))?;
        let c = p0
            + (b.cross(n) * a.length_squared() + n.cross(a) * b.length_squared())
                / (2. * n.length_squared());
        let (x, y) = (p0 - c, p1 - c);
        let sweep = axis.dot(x.cross(y)).atan2(x.dot(y)).rem_euclid(TAU);
        Self::arc_center_sweep(c, axis, x, x.length(), sweep)
    }
    pub fn ellipse(center: Vec3d, u_axis: Vec3d, v_axis: Vec3d) -> Result<Self> {
        if u_axis.cross(v_axis).try_normalize().is_none() {
            return Err(Geometry("degenerate ellipse axes"));
        }
        let mut c = Self::circle(Vec3d::ZERO, Vec3d::Z, 1.)?.0;
        for p in &mut c.control_points {
            *p = center + u_axis * p.x + v_axis * p.y;
        }
        Self::new(c)
    }
    pub fn cubic_interpolate(pts: impl AsRef<[Vec3d]>) -> Result<Self> {
        Self::new(data::interpolate(pts.as_ref()).map_err(Geometry)?)
    }
    pub fn insert_knot(&self, u: f64) -> Result<Self> {
        let c = &self.0;
        let (a, b) = self.domain();
        let s = c.knots.iter().filter(|&&t| t == u).count();
        if !(a < u && u < b) || s >= c.degree {
            return Err(Geometry(
                "outside open domain or knot at maximum multiplicity",
            ));
        }
        let k = c.knots.partition_point(|&t| t <= u) - 1;
        let mut out = c.clone();
        out.knots.insert(k + 1, u);
        out.control_points.insert(k - s, c.control_points[k - s]);
        out.weights.insert(k - s, c.weights[k - s]);
        for i in k - c.degree + 1..=k - s {
            let t = (u - c.knots[i]) / (c.knots[i + c.degree] - c.knots[i]);
            let h = self.h(i - 1).lerp(self.h(i), t);
            out.control_points[i] = h.point();
            out.weights[i] = h.1;
        }
        Self::new(out)
    }
    fn h(&self, i: usize) -> H {
        let w = self.0.weights[i];
        H(self.0.control_points[i] * w, w)
    }
    // Polar form on a single knot span. Repeating the two endpoints in
    // different proportions yields all Bezier controls without global insertion.
    fn bezier(&self, a: f64, b: f64, origin: Vec3d) -> Vec<H> {
        let c = &self.0;
        let p = c.degree;
        let k = c.knots.partition_point(|&t| t <= a) - 1;
        (0..=p)
            .map(|r| {
                let mut d: Vec<_> = (k - p..=k)
                    .map(|i| {
                        let w = c.weights[i];
                        H((c.control_points[i] - origin) * w, w)
                    })
                    .collect();
                for j in 1..=p {
                    let u = if j <= r { b } else { a };
                    for i in (j..=p).rev() {
                        let l = k - p + i;
                        let t = (u - c.knots[l]) / (c.knots[l + p - j + 1] - c.knots[l]);
                        d[i] = d[i - 1].lerp(d[i], t);
                    }
                }
                d[p]
            })
            .collect()
    }
    fn gauss(&self, a: f64, b: f64) -> f64 {
        let h = (b - a) * 0.5;
        let c = a + h;
        [
            (0.1834346424956498, 0.362683783378362),
            (0.525532409916329, 0.3137066458778873),
            (0.7966664774136267, 0.2223810344533745),
            (0.9602898564975363, 0.1012285362903763),
        ]
        .iter()
        .map(|&(x, w)| w * (self.deriv1(c - h * x).length() + self.deriv1(c + h * x).length()))
        .sum::<f64>()
            * h
    }
    fn integrate(&self, a: f64, b: f64, whole: f64, depth: u8) -> f64 {
        let m = a + (b - a) * 0.5;
        let (l, r) = (self.gauss(a, m), self.gauss(m, b));
        if depth == 0 || (l + r - whole).abs() < 1e-13 * (1. + l + r) {
            l + r
        } else {
            self.integrate(a, m, l, depth - 1) + self.integrate(m, b, r, depth - 1)
        }
    }
    pub fn arc_length(&self, u0: f64, u1: f64) -> f64 {
        self.spans()
            .map(|(a, b)| {
                let (l, r) = (a.max(u0.min(u1)), b.min(u0.max(u1)));
                if l >= r {
                    0.
                } else {
                    self.integrate(l, r, self.gauss(l, r), 14)
                }
            })
            .sum()
    }
    pub fn closest_point(&self, p: Vec3d) -> (f64, Vec3d, f64) {
        let mut best = (self.domain().0, Vec3d::ZERO, f64::INFINITY);
        for (a, b) in self.spans() {
            // Stationarity numerator (X-pW) dot (X'W-XW') in Bernstein form.
            let h = self.bezier(a, b, p);
            let x: Vec<_> = h.iter().map(|q| q.0).collect();
            let w: Vec<_> = h.iter().map(|q| q.1).collect();
            let dx: Vec<_> = x.windows(2).map(|v| v[1] - v[0]).collect();
            let dw: Vec<_> = w.windows(2).map(|v| v[1] - v[0]).collect();
            let mut d = product(&dx, &w, |v, t| v * t);
            for (v, r) in d.iter_mut().zip(product(&x, &dw, |v, t| v * t)) {
                *v -= r;
            }
            for t in [0., 1.]
                .into_iter()
                .chain(roots(&product(&x, &d, Vec3d::dot), 0.))
            {
                let u = a + (b - a) * t;
                let q = self.eval(u);
                let dist = p.distance(q);
                if dist < best.2 {
                    best = (u, q, dist);
                }
            }
        }
        best
    }
    /// Coplanar spans contribute endpoints. Coincident closed-curve seam
    /// hits are returned once at the start parameter.
    pub fn intersect_plane(&self, plane: &Plane3d) -> Vec<(f64, Vec3d)> {
        let Some(n) = plane.normal.try_normalize() else {
            return vec![];
        };
        if !plane.origin.is_finite() {
            return vec![];
        }
        let mut hits = vec![];
        // Subtraction before blossoming avoids survey-origin cancellation,
        // but the supplied plane origin itself is rounded to world precision.
        let uncertainty = n.abs().dot(plane.origin.abs()) * f64::EPSILON;
        for (a, b) in self.spans() {
            let controls = self.bezier(a, b, plane.origin);
            let weight = controls.iter().map(|h| h.1).fold(0., f64::max);
            let f: Vec<_> = controls.iter().map(|h| n.dot(h.0)).collect();
            for t in roots(&f, uncertainty * weight) {
                let u = a + (b - a) * t;
                hits.push((u, self.eval(u)));
            }
        }
        let (lo, hi) = self.domain();
        let near = 1e-8 * (hi - lo);
        // Adjacent spans can bracket the same crossing at different scales.
        // Keep the better residual without merging distant self-intersections.
        hits.dedup_by(|a, b| {
            if (a.0 - b.0).abs() > near || a.1.distance(b.1) > 1e-7 {
                return false;
            }
            if n.dot(a.1 - plane.origin).abs() < n.dot(b.1 - plane.origin).abs() {
                *b = *a;
            }
            true
        });
        if hits.len() > 1
            && hits[0].0 - lo <= near
            && hi - hits.last().unwrap().0 <= near
            && hits[0].1.distance(hits.last().unwrap().1) < 1e-8
        {
            hits.pop();
        }
        hits
    }
    pub fn tessellate_adaptive(&self, chord_tol_mm: f64) -> Vec<Vec3d> {
        let mut out = vec![self.eval(self.domain().0)];
        for (a, b) in self.spans() {
            flatten(
                self.bezier(a, b, Vec3d::ZERO),
                chord_tol_mm.max(1e-9),
                20,
                &mut out,
            )
        }
        out
    }
}
// Positive weights bound the entire span by the Euclidean control hull.
fn flatten(mut h: Vec<H>, tol: f64, depth: u8, out: &mut Vec<Vec3d>) {
    let a = h[0].point();
    let b = h.last().unwrap().point();
    let v = b - a;
    if depth == 0
        || h[1..h.len() - 1].iter().all(|q| {
            let p = q.point() - a;
            let t = (v.dot(p) / v.length_squared().max(f64::MIN_POSITIVE)).clamp(0., 1.);
            (p - v * t).length() <= tol
        })
    {
        out.push(b);
        return;
    }
    let mut left = vec![h[0]];
    let mut right = vec![*h.last().unwrap()];
    for n in (1..h.len()).rev() {
        for i in 0..n {
            h[i] = h[i].lerp(h[i + 1], 0.5)
        }
        left.push(h[0]);
        right.push(h[n - 1]);
    }
    right.reverse();
    flatten(left, tol, depth - 1, out);
    flatten(right, tol, depth - 1, out);
}

fn binom(n: usize, i: usize) -> f64 {
    (1..=i.min(n - i)).fold(1., |a, j| a * (n + 1 - j) as f64 / j as f64)
}
fn product<A: Copy, B: Copy, T>(a: &[A], b: &[B], mul: impl Fn(A, B) -> T) -> Vec<T>
where
    T: Copy + Default + std::ops::AddAssign + std::ops::Mul<f64, Output = T>,
{
    let (m, n) = (a.len() - 1, b.len() - 1);
    let mut out = vec![T::default(); m + n + 1];
    for (i, &x) in a.iter().enumerate() {
        for (j, &y) in b.iter().enumerate() {
            out[i + j] += mul(x, y) * (binom(m, i) * binom(n, j) / binom(m + n, i + j));
        }
    }
    out
}
// Derivative roots partition a Bernstein polynomial into monotone intervals.
// Testing the partition points also finds even-multiplicity tangencies.
fn roots(f: &[f64], uncertainty: f64) -> Vec<f64> {
    let scale = f.iter().map(|v| v.abs()).fold(0., f64::max);
    if scale == 0. {
        return vec![0., 1.];
    }
    if f.len() == 1 || f.iter().all(|&x| x > 0.) || f.iter().all(|&x| x < 0.) {
        return vec![];
    }
    let d: Vec<_> = f.windows(2).map(|p| p[1] - p[0]).collect();
    let eval = |t: f64| {
        let mut c = f.to_vec();
        for n in (1..c.len()).rev() {
            for i in 0..n {
                c[i] = c[i] * (1. - t) + c[i + 1] * t
            }
        }
        c[0]
    };
    let mut out = vec![];
    let eps = scale * 2e-14;
    let mut breaks: Vec<_> = std::iter::once(0.)
        .chain(roots(&d, 0.).into_iter().filter(|&x| x > 0. && x < 1.))
        .chain([1.])
        .map(|t| (t, eval(t)))
        .collect();
    // A near-zero extremum with the same sign on both sides is a
    // tangency to working precision. A flat inflection still brackets a
    // crossing on one side: keep its sign until we bisect that interval.
    let roundoff = uncertainty.min(eps).max(scale * (4. * f64::EPSILON));
    for i in 1..breaks.len() - 1 {
        if breaks[i].1.abs() <= roundoff && breaks[i - 1].1.signum() == breaks[i + 1].1.signum() {
            breaks[i].1 = 0.;
        }
    }
    for (i, &(t, r)) in breaks.iter().enumerate() {
        if r == 0. {
            out.push(t);
            continue;
        }
        let crossing = |v: f64| v != 0. && v.signum() != r.signum();
        if i > 0 && crossing(breaks[i - 1].1) {
            let (mut lo, mut hi) = (breaks[i - 1].0, t);
            for _ in 0..55 {
                let mid = (lo + hi) * 0.5;
                let value = eval(mid);
                if value == 0. {
                    lo = mid;
                    hi = mid;
                    break;
                } else if crossing(value) {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            out.push((lo + hi) * 0.5);
        } else if r.abs() <= eps && !breaks.get(i + 1).is_some_and(|&(_, v)| crossing(v)) {
            out.push(t)
        }
    }
    out
}

impl NurbsSurface3d {
    pub fn new(data: NurbsSurfaceData) -> Result<Self> {
        if !data::valid_surface(&data) {
            return Err(Geometry(
                "invalid NURBS surface, knots, weights or thickness",
            ));
        }
        Ok(Self(data))
    }
    pub fn data(&self) -> &NurbsSurfaceData {
        &self.0
    }
    pub fn into_data(self) -> NurbsSurfaceData {
        self.0
    }
    fn jet(&self, u: f64, v: f64) -> (Vec3d, Vec3d, Vec3d) {
        let s = &self.0;
        let (i, bu) = basis(&s.knots_u, s.degree_u, u);
        let (j, bv) = basis(&s.knots_v, s.degree_v, v);
        let [mut h, mut x, mut y] = [H::default(); 3];
        for (r, a) in bu.iter().enumerate() {
            for (c, b) in bv.iter().enumerate() {
                let p = s.control_grid[i + r][j + c];
                let w = s.weight_grid[i + r][j + c];
                h.add(p, w * a[0] * b[0]);
                x.add(p, w * a[1] * b[0]);
                y.add(p, w * a[0] * b[1]);
            }
        }
        let p = h.point();
        (p, (x.0 - p * x.1) / h.1, (y.0 - p * y.1) / h.1)
    }
    pub fn eval(&self, u: f64, v: f64) -> Vec3d {
        self.jet(u, v).0
    }
    pub fn partials(&self, u: f64, v: f64) -> (Vec3d, Vec3d) {
        let (_, x, y) = self.jet(u, v);
        (x, y)
    }
    pub fn normal(&self, u: f64, v: f64) -> Vec3d {
        let (x, y) = self.partials(u, v);
        x.cross(y).normalize_or_zero()
    }
    fn iso(&self, t: f64, fixed_u: bool) -> NurbsCurve3d {
        let s = &self.0;
        let (k, p, knots, degree) = if fixed_u {
            (&s.knots_u, s.degree_u, &s.knots_v, s.degree_v)
        } else {
            (&s.knots_v, s.degree_v, &s.knots_u, s.degree_u)
        };
        let (start, b) = basis(k, p, t);
        let mut c = NurbsCurveData {
            degree,
            knots: knots.clone(),
            control_points: vec![],
            weights: vec![],
        };
        for i in 0..knots.len() - degree - 1 {
            let mut h = H::default();
            for (j, a) in b.iter().enumerate() {
                let (r, col) = if fixed_u {
                    (start + j, i)
                } else {
                    (i, start + j)
                };
                h.add(s.control_grid[r][col], s.weight_grid[r][col] * a[0]);
            }
            c.control_points.push(h.point());
            c.weights.push(h.1);
        }
        NurbsCurve3d(c)
    }
    /// Fix U, preserving the V domain and rational weights.
    pub fn extract_isocurve_u(&self, u: f64) -> NurbsCurve3d {
        self.iso(u, true)
    }
    pub fn extract_isocurve_v(&self, v: f64) -> NurbsCurve3d {
        self.iso(v, false)
    }
    pub fn extrude(curve: &NurbsCurve3d, delta: Vec3d, thickness_mm: f64) -> Result<Self> {
        Self::sweep1(
            &NurbsCurve3d::line(Vec3d::ZERO, delta)?,
            curve,
            thickness_mm,
        )
    }
    /// Interpolate compatible profiles (same degree and knot vector) at
    /// equal V stations. Three or more profiles use a natural cubic unless
    /// weight overshoot requires a piecewise linear homogeneous loft.
    pub fn loft(curves: impl AsRef<[NurbsCurve3d]>, thickness_mm: f64) -> Result<Self> {
        let sections: Vec<_> = curves.as_ref().iter().map(|c| c.0.clone()).collect();
        data::loft(&sections, thickness_mm)
            .map(Self)
            .map_err(Geometry)
    }
    /// Translation sweep with a fixed world frame. The profile is already
    /// positioned at the rail start. U follows the profile, V the rail.
    pub fn sweep1(rail: &NurbsCurve3d, profile: &NurbsCurve3d, thickness_mm: f64) -> Result<Self> {
        let o = rail.eval(rail.domain().0);
        Self::tensor(profile, rail, thickness_mm, |p, q| p + (q - o))
    }
    pub fn revolve(
        profile: &NurbsCurve3d,
        axis_origin: Vec3d,
        axis_dir: Vec3d,
        angle_rad: f64,
        thickness_mm: f64,
    ) -> Result<Self> {
        let n = axis_dir
            .try_normalize()
            .ok_or(Geometry("invalid revolution axis"))?;
        let arc = NurbsCurve3d::arc_center_sweep(Vec3d::ZERO, Vec3d::Z, Vec3d::X, 1., angle_rad)?;
        Self::tensor(profile, &arc, thickness_mm, |p, q| {
            let center = axis_origin + n * n.dot(p - axis_origin);
            let r = p - center;
            center + r * q.x + n.cross(r) * q.y
        })
    }
    fn tensor(
        a: &NurbsCurve3d,
        b: &NurbsCurve3d,
        thickness_mm: f64,
        map: impl Fn(Vec3d, Vec3d) -> Vec3d,
    ) -> Result<Self> {
        let (a, b) = (&a.0, &b.0);
        Self::new(NurbsSurfaceData {
            degree_u: a.degree,
            degree_v: b.degree,
            knots_u: a.knots.clone(),
            knots_v: b.knots.clone(),
            thickness_mm,
            control_grid: a
                .control_points
                .iter()
                .map(|&p| b.control_points.iter().map(|&q| map(p, q)).collect())
                .collect(),
            weight_grid: a
                .weights
                .iter()
                .map(|x| b.weights.iter().map(|y| x * y).collect())
                .collect(),
        })
    }
    // Refine whole parameter strips to keep adjacent cells conforming.
    fn stations(&self, along_u: bool, n: usize, tol: f64) -> Result<Vec<f64>> {
        if !(1..=1024).contains(&n) {
            return Err(Geometry("invalid surface resolution"));
        }
        let s = &self.0;
        let (k, p, other, d) = if along_u {
            (&s.knots_u, s.degree_u, &s.knots_v, s.degree_v)
        } else {
            (&s.knots_v, s.degree_v, &s.knots_u, s.degree_u)
        };
        let (a, b) = (k[p], k[k.len() - p - 1]);
        let mut ts = k[p..k.len() - p].to_vec();
        ts.extend((1..n).map(|i| a + (b - a) * i as f64 / n as f64));
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|x, y| (*x - *y).abs() < 1e-12 * (b - a));
        if ts.len() < 2 {
            return Err(Geometry("empty knot domain"));
        }
        let mut i = 0;
        while i + 1 < ts.len() {
            let (l, r) = (ts[i], ts[i + 1]);
            let mid = l + 0.5 * (r - l);
            let refine = (0..=4).any(|j| {
                let t = other[d] + (other[other.len() - 1 - d] - other[d]) * j as f64 / 4.;
                let f = |x| {
                    if along_u {
                        self.eval(x, t)
                    } else {
                        self.eval(t, x)
                    }
                };
                // A cubic inflection can put the midpoint exactly on the chord.
                let (a, b) = (f(l), f(r));
                [0.5, 0.25, 0.75]
                    .into_iter()
                    .any(|t| f(l + (r - l) * t).distance(a.lerp(b, t)) > tol)
            });
            if refine && mid > l && mid < r && ts.len() < 1025 {
                ts.insert(i + 1, mid)
            } else {
                i += 1
            }
        }
        Ok(ts)
    }
    /// The design surface is the soffit. Positive thickness offsets its top
    /// along the analytical normal. Sampling counts are minimum subdivisions.
    pub fn to_body_mesh(
        &self,
        id: ElementId,
        name: impl Into<String>,
        color_rgba: [u8; 4],
        nu: usize,
        nv: usize,
    ) -> Result<BodyMesh> {
        let tol = (self.0.control_bbox().unwrap().diagonal() * 0.0004).max(1e-6);
        let us = self.stations(true, nu, tol)?;
        let vs = self.stations(false, nv, tol)?;
        let (w, h) = (us.len(), vs.len());
        let count = w * h;
        if count > 500_000 {
            return Err(Geometry("surface mesh too dense"));
        }
        let thickness = self.0.thickness_mm;
        let solid = thickness > 0.;
        let mut mesh = BodyMesh {
            name: name.into(),
            element_id: id,
            category: ElementCategory::NurbsSurface,
            color_rgba,
            vertices: vec![],
            normals: vec![],
            triangles: vec![],
            faces: vec![],
            edges: vec![],
            is_closed_solid: solid,
        };
        for &v in &vs {
            for &u in &us {
                let (p, du, dv) = self.jet(u, v);
                mesh.vertices.push(p);
                mesh.normals.push(du.cross(dv).normalize_or_zero());
            }
        }
        // A whole parameter edge may represent one pole. Even a mathematically
        // zero derivative can have a noisy direction after rational evaluation.
        let mut canonical: Vec<_> = (0..count).collect();
        for (start, step, len, inward) in [
            (0, 1, w, w),
            (count - w, 1, w, count - 2 * w),
            (0, w, h, 1),
            (w - 1, w, h, w - 2),
        ] {
            let strip = (0..len).map(|i| start + step * i);
            if !strip
                .clone()
                .all(|i| mesh.vertices[i].distance(mesh.vertices[start]) < 1e-7)
            {
                continue;
            }
            let mut sum = Vec3d::ZERO;
            for i in strip.clone() {
                let j = inward + (i - start);
                let u = us[i % w] + (us[j % w] - us[i % w]) * 1e-5;
                let v = vs[i / w] + (vs[j / w] - vs[i / w]) * 1e-5;
                let n = self.normal(u, v);
                mesh.normals[i] = if n == Vec3d::ZERO { mesh.normals[j] } else { n };
                // Trapezoidal weights avoid double-counting the seam.
                let t = if step == 1 { &us } else { &vs };
                let k = (i - start) / step;
                sum += mesh.normals[i] * (t[(k + 1).min(len - 1)] - t[k.saturating_sub(1)]);
            }
            // Give both skins a single apex, including non-smooth cone tips.
            let n = sum
                .try_normalize()
                .ok_or(Geometry("singular surface normal"))?;
            for i in strip {
                canonical[i] = start;
                mesh.vertices[i] = mesh.vertices[start];
                mesh.normals[i] = n;
            }
        }
        for i in 0..count {
            if mesh.normals[i] == Vec3d::ZERO {
                let (x, y) = (i % w, i / w);
                let du = mesh.vertices[y * w + (x + 1).min(w - 1)]
                    - mesh.vertices[y * w + x.saturating_sub(1)];
                let dv = mesh.vertices[(y + 1).min(h - 1) * w + x]
                    - mesh.vertices[y.saturating_sub(1) * w + x];
                mesh.normals[i] = du
                    .cross(dv)
                    .try_normalize()
                    .ok_or(Geometry("singular surface normal"))?;
            }
        }
        if solid {
            for i in 0..count {
                mesh.vertices
                    .push(mesh.vertices[i] + thickness * mesh.normals[i]);
                mesh.normals.push(mesh.normals[i]);
                mesh.normals[i] = -mesh.normals[i];
            }
        }
        let joined = |a: usize, b: usize| {
            mesh.vertices[a].distance(mesh.vertices[b]) < 1e-7
                && mesh.normals[a].dot(mesh.normals[b]) > 1. - 1e-9
        };
        let closed_u = (0..h).all(|j| joined(j * w, j * w + w - 1));
        let closed_v = (0..w).all(|i| joined(i, i + w * (h - 1)));
        if closed_u {
            for j in 0..h {
                canonical[j * w + w - 1] = canonical[j * w];
            }
        }
        if closed_v {
            for i in 0..w {
                canonical[count - w + i] = canonical[i];
            }
        }
        let iso_u = iso_stations(&us, closed_u);
        let iso_v = iso_stations(&vs, closed_v);
        let top = if solid { count } else { 0 };
        let mut adjacent = BTreeMap::new();
        for (j, &show_v) in iso_v.iter().enumerate() {
            for (i, &show_u) in iso_u.iter().enumerate() {
                let a = j * w + i;
                if i + 1 < w && j + 1 < h {
                    let cell = [a, a + 1, a + w + 1, a + w].map(|x| canonical[x]);
                    panel(&mut mesh, &mut adjacent, cell.map(|x| x + top), false);
                    if solid {
                        let [a, b, c, d] = cell;
                        panel(&mut mesh, &mut adjacent, [a, d, c, b], false);
                    }
                }
                for (step, pos, limit, closed, reverse, iso) in [
                    (1, j, h, closed_v, j == h - 1, show_v),
                    (w, i, w, closed_u, i == 0, show_u),
                ] {
                    if (step == 1 && i + 1 == w) || (step == w && j + 1 == h) {
                        continue;
                    }
                    let (x, y) = if reverse {
                        (canonical[a + step], canonical[a])
                    } else {
                        (canonical[a], canonical[a + step])
                    };
                    if x == y {
                        continue;
                    }
                    if solid && !closed && (pos == 0 || pos + 1 == limit) {
                        panel(&mut mesh, &mut adjacent, [x, y, y + top, x + top], true);
                    }
                    if iso {
                        for offset in [0, count].into_iter().take(if solid { 2 } else { 1 }) {
                            mesh.edges.push(FeatureEdge {
                                a: mesh.vertices[x + offset],
                                b: mesh.vertices[y + offset],
                                kind: EdgeKind::Isocurve,
                                normal_a: Some(mesh.normals[x + offset]),
                                normal_b: None,
                            });
                        }
                    }
                }
            }
        }
        for ((x, y), n) in adjacent {
            mesh.edges.push(FeatureEdge {
                a: mesh.vertices[x],
                b: mesh.vertices[y],
                kind: EdgeKind::Boundary,
                normal_a: Some(n),
                normal_b: None,
            });
        }
        Ok(mesh)
    }
}

// Pick the nearest sampled station to each uniform parameter target.
// The denser adaptive strips must not attract more drafting lines.
fn iso_stations(ts: &[f64], closed: bool) -> Vec<bool> {
    let mut show = vec![false; ts.len()];
    show[0] = closed;
    let last = ts.len() - 1;
    let steps = ts.len().div_ceil(2).min(8);
    for i in 1..steps {
        let target = ts[0] + (ts[last] - ts[0]) * i as f64 / steps as f64;
        let r = ts.partition_point(|&x| x < target).clamp(1, last);
        let k = if target - ts[r - 1] < ts[r] - target {
            r - 1
        } else {
            r
        };
        if k > 0 && k < last {
            show[k] = true;
        }
    }
    show
}

// Pair triangle edges by welded skin indices, including rims. Rim vertices
// retain separate shading normals, but share topology for feature extraction.
fn panel(
    m: &mut BodyMesh,
    adjacent: &mut BTreeMap<(usize, usize), Vec3d>,
    ids: [usize; 4],
    rim: bool,
) {
    let points = ids.map(|i| m.vertices[i]);
    let base = m.vertices.len();
    if rim {
        let n = crate::normal(&points);
        m.vertices.extend(points);
        m.normals.extend([n; 4]);
    }
    for tri in [[0, 1, 2], [0, 2, 3]] {
        let p = tri.map(|i| points[i]);
        let Some(n) = (p[1] - p[0]).cross(p[2] - p[0]).try_normalize() else {
            continue;
        };
        m.triangles.push(tri.map(|i| {
            if rim {
                (base + i) as u32
            } else {
                ids[i] as u32
            }
        }));
        crate::face(m, p.to_vec());
        let [a, b, c] = tri.map(|i| ids[i]);
        for (x, y) in [(a, b), (b, c), (c, a)] {
            let key = (x.min(y), x.max(y));
            if let Some(other) = adjacent.remove(&key) {
                if n.dot(other) < 1. - 1e-12 {
                    m.edges.push(FeatureEdge {
                        a: m.vertices[x],
                        b: m.vertices[y],
                        kind: EdgeKind::SharpCrease,
                        normal_a: Some(other),
                        normal_b: Some(n),
                    });
                }
            } else {
                adjacent.insert(key, n);
            }
        }
    }
}
