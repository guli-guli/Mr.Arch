//! Validated, positive-weight rational B-splines. Parameters use the original
//! knot domain. At a knot the right derivative is used, except at the end.
use crate::{nurbs_data as data, Geometry, KernelError};
use mrarch_core::{BodyMesh, EdgeKind, ElementCategory, ElementId, FeatureEdge, Plane3d, Vec3d};
pub use mrarch_core::{NurbsCurveData, NurbsSurfaceData};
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
                if idx > p || k[lo] == k[hi] {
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
    fn bezier(&self, a: f64, b: f64) -> Vec<H> {
        let c = &self.0;
        let p = c.degree;
        let k = c.knots.partition_point(|&t| t <= a) - 1;
        (0..=p)
            .map(|r| {
                let mut d: Vec<_> = (k - p..=k).map(|i| self.h(i)).collect();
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
            let h = self.bezier(a, b);
            let x: Vec<_> = h.iter().map(|q| q.0 - p * q.1).collect();
            let w: Vec<_> = h.iter().map(|q| q.1).collect();
            let dx: Vec<_> = x.windows(2).map(|v| v[1] - v[0]).collect();
            let dw: Vec<_> = w.windows(2).map(|v| v[1] - v[0]).collect();
            let mut d = product(&dx, &w, |v, t| v * t);
            for (v, r) in d.iter_mut().zip(product(&x, &dw, |v, t| v * t)) {
                *v -= r;
            }
            for t in [0., 1.]
                .into_iter()
                .chain(roots(&product(&x, &d, Vec3d::dot)))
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
        let mut hits = vec![];
        for (a, b) in self.spans() {
            let f: Vec<_> = self
                .bezier(a, b)
                .iter()
                .map(|h| plane.normal.dot(h.0 - plane.origin * h.1))
                .collect();
            for t in roots(&f) {
                let u = a + (b - a) * t;
                hits.push((u, self.eval(u)));
            }
        }
        let (lo, hi) = self.domain();
        hits.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-12 * (hi - lo));
        if hits.len() > 1
            && hits[0].0 == lo
            && hits.last().unwrap().0 == hi
            && hits[0].1.distance(hits.last().unwrap().1) < 1e-8
        {
            hits.pop();
        }
        hits
    }
    pub fn tessellate_adaptive(&self, chord_tol_mm: f64) -> Vec<Vec3d> {
        let mut out = vec![self.eval(self.domain().0)];
        for (a, b) in self.spans() {
            flatten(self.bezier(a, b), chord_tol_mm.max(1e-9), 20, &mut out)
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
fn roots(f: &[f64]) -> Vec<f64> {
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
    let mut last = 0.;
    let eps = scale * 2e-14;
    for t in std::iter::once(0.)
        .chain(roots(&d).into_iter().filter(|&x| x > 0. && x < 1.))
        .chain([1.])
    {
        let (l, r) = (eval(last), eval(t));
        if l.abs() > eps && r.abs() > eps && l.signum() != r.signum() {
            let (mut lo, mut hi) = (last, t);
            for _ in 0..55 {
                let mid = (lo + hi) * 0.5;
                if eval(mid).signum() == l.signum() {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            out.push((lo + hi) * 0.5);
        }
        if r.abs() <= eps {
            out.push(t)
        }
        last = t;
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
    /// equal V stations, using natural cubic interpolation for 3+ profiles.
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
                let n = du
                    .cross(dv)
                    .try_normalize()
                    .ok_or(Geometry("singular surface normal"))?;
                mesh.vertices.push(p);
                mesh.normals.push(if solid { -n } else { n });
            }
        }
        if solid {
            for i in 0..count {
                mesh.vertices
                    .push(mesh.vertices[i] - thickness * mesh.normals[i]);
                mesh.normals.push(-mesh.normals[i]);
            }
        }
        let joined = |a: usize, b: usize| {
            mesh.vertices[a].distance(mesh.vertices[b]) < 1e-7
                && mesh.normals[a].dot(mesh.normals[b]) > 1. - 1e-9
        };
        let closed_u = (0..h).all(|j| joined(j * w, j * w + w - 1));
        let closed_v = (0..w).all(|i| joined(i, i + w * (h - 1)));
        let top = if solid { count } else { 0 };
        for j in 0..h {
            for i in 0..w {
                let a = j * w + i;
                if i + 1 < w && j + 1 < h {
                    panel(&mut mesh, [a, a + 1, a + w + 1, a + w].map(|x| x + top));
                    if solid {
                        panel(&mut mesh, [a, a + w, a + w + 1, a + 1])
                    }
                }
                // Orient each exposed edge CCW around the upper skin.
                for (step, pos, limit, closed, reverse) in
                    [(1, j, h, closed_v, j == h - 1), (w, i, w, closed_u, i == 0)]
                {
                    if (step == 1 && i + 1 == w) || (step == w && j + 1 == h) {
                        continue;
                    }
                    let boundary = pos == 0 || pos + 1 == limit;
                    if boundary && closed {
                        continue;
                    }
                    if !boundary && !pos.is_multiple_of(((limit - 1) / 8).max(1)) {
                        continue;
                    }
                    let (x, y) = if reverse {
                        (a + step, a)
                    } else {
                        (a, a + step)
                    };
                    let kind = if boundary {
                        EdgeKind::SharpCrease
                    } else {
                        EdgeKind::Isocurve
                    };
                    let mut side = None;
                    if boundary && solid {
                        let pts = [x, y, y + top, x + top].map(|k| mesh.vertices[k]);
                        let n = crate::normal(&pts);
                        let base = mesh.vertices.len();
                        mesh.vertices.extend(pts);
                        mesh.normals.extend([n; 4]);
                        panel(&mut mesh, [base, base + 1, base + 2, base + 3]);
                        side = Some(n);
                        feature(&mut mesh, x, y, kind, side);
                    }
                    feature(&mut mesh, x + top, y + top, kind, side);
                }
            }
        }
        if solid && !closed_u && !closed_v {
            for corner in [0, w - 1, count - w, count - 1] {
                feature(&mut mesh, corner, corner + top, EdgeKind::SharpCrease, None);
            }
        }
        Ok(mesh)
    }
}
fn feature(m: &mut BodyMesh, x: usize, y: usize, kind: EdgeKind, normal_b: Option<Vec3d>) {
    m.edges.push(FeatureEdge {
        a: m.vertices[x],
        b: m.vertices[y],
        kind,
        normal_a: Some(m.normals[x]),
        normal_b,
    })
}
fn panel(m: &mut BodyMesh, [a, b, c, d]: [usize; 4]) {
    for t in [[a, b, c], [a, c, d]] {
        m.triangles.push(t.map(|i| i as u32));
        crate::face(m, t.map(|i| m.vertices[i]).to_vec());
    }
}
