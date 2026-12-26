use super::*;

pub fn offset_polygon_2d(loop_pts: &[Vec2d], delta_mm: f64) -> Result<Vec<Vec2d>, KernelError> {
    let area = signed_area_2d(loop_pts);
    let points = oriented(loop_pts, area > 0.);
    if points.len() < 3
        || area.abs() < EPS
        || !delta_mm.is_finite()
        || points.iter().any(|p| !p.is_finite())
    {
        return Err(Geometry("invalid offset polygon"));
    }
    let n = points.len();
    let mut result = Vec::with_capacity(n);
    for (i, p) in points.iter().enumerate() {
        let a = (*p - points[(i + n - 1) % n])
            .try_normalize()
            .ok_or(Geometry("duplicate point"))?;
        let b = (points[(i + 1) % n] - *p)
            .try_normalize()
            .ok_or(Geometry("duplicate point"))?;
        let denom = 1. + a.dot(b);
        if denom < 1e-14 {
            return Err(Geometry("reversed edge"));
        }
        let miter = -(a + b).perp() / denom * area.signum();
        result.push(*p + delta_mm * miter.clamp_length_max(2.5));
    }
    if signed_area_2d(&result) * area <= 0.
        || pairs(&result)
            .zip(pairs(&points))
            .any(|((a, b), (c, d))| (b - a).dot(d - c) <= 0.)
    {
        return Err(Geometry("offset collapsed"));
    }
    Ok(result)
}
fn inside(p: Vec3d, ring: &[Vec3d], n: Vec3d) -> bool {
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let mut hit = false;
    for (a, b) in pairs(ring) {
        let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0., 1.);
        if a.lerp(b, t).distance(p) < EPS {
            return true;
        }
        let (x, y) = ((a - p).dot(u), (a - p).dot(v));
        let (s, t) = ((b - p).dot(u), (b - p).dot(v));
        if (y > 0.) != (t > 0.) && x + (s - x) * y / (y - t) > 0. {
            hit = !hit
        }
    }
    hit
}
fn contains(f: &FacePolygon, p: Vec3d) -> bool {
    inside(p, &f.outer_loop, f.normal) && !f.holes.iter().any(|h| inside(p, h, f.normal))
}
fn loops(f: &FacePolygon) -> impl Iterator<Item = &Vec<Vec3d>> {
    std::iter::once(&f.outer_loop).chain(&f.holes)
}
/// Move the cap of a prism, or sweep an inset region. Through-cuts remove
/// both coincident caps and leave the opposite face perforated.
pub fn push_pull_face(
    mesh: &BodyMesh,
    face_id: usize,
    distance_mm: f64,
) -> Result<BodyMesh, KernelError> {
    let f = mesh
        .faces
        .iter()
        .find(|f| f.id == face_id)
        .ok_or(KernelError::MissingFace(face_id))?;
    let n = f.normal.try_normalize().ok_or(Geometry("bad normal"))?;
    let o = *f.outer_loop.first().ok_or(Geometry("empty face"))?;
    if !distance_mm.is_finite() || loops(f).flatten().any(|p| (*p - o).dot(n).abs() > EPS) {
        return Err(Geometry("invalid extrusion"));
    }
    let mut m = mesh.clone();
    if distance_mm.abs() < EPS {
        return Ok(m);
    }
    let opposite = mesh
        .faces
        .iter()
        .filter_map(|g| {
            if g.normal.dot(n) > -1. + EPS {
                return None;
            }
            let d = (*g.outer_loop.first()? - o).dot(n);
            (d < -EPS
                && distance_mm <= d + EPS
                && f.outer_loop.iter().all(|p| contains(g, *p + n * d)))
            .then_some((g.id, d))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1));
    let delta = n * opposite.map_or(distance_mm, |(_, d)| d);
    // A split cap can meet a portion of a longer exterior edge. Insert
    // matching vertices first, then move only the shared intervals.
    conform(&mut m);
    let selected = m.faces.iter().find(|g| g.id == face_id).unwrap().clone();
    let mut extra: Vec<_> = loops(&selected).flat_map(|r| pairs(r)).collect();
    for g in &mut m.faces {
        if g.id == face_id {
            for p in g.outer_loop.iter_mut().chain(g.holes.iter_mut().flatten()) {
                *p += delta;
            }
        } else if g.normal.dot(n).abs() < EPS {
            for ring in std::iter::once(&mut g.outer_loop).chain(&mut g.holes) {
                let mut updated = vec![];
                for (p, q) in pairs(ring) {
                    updated.push(p);
                    if let Some(i) = extra
                        .iter()
                        .position(|(a, b)| a.distance(q) < EPS && b.distance(p) < EPS)
                    {
                        extra.swap_remove(i);
                        updated.extend([p + delta, q + delta]);
                    }
                }
                if updated.len() != ring.len() {
                    simplify_loop(&mut updated);
                    *ring = updated;
                }
            }
        }
    }
    if let Some((id, _)) = opposite {
        // A cut touching the rim is a notch, not a hole sharing an edge.
        conform(&mut m);
        let cut = m
            .faces
            .iter()
            .find(|g| g.id == face_id)
            .unwrap()
            .outer_loop
            .clone();
        let g = m.faces.iter_mut().find(|g| g.id == id).unwrap();
        let boundaries = merge_loops(&[std::mem::take(&mut g.outer_loop), cut])?;
        for ring in boundaries {
            if normal(&ring).dot(g.normal) > 0. {
                if !g.outer_loop.is_empty() {
                    return Err(Geometry("cut splits opposite face"));
                }
                g.outer_loop = ring;
            } else {
                g.holes.push(ring);
            }
        }
        m.faces
            .retain(|g| g.id != face_id && normal(&g.outer_loop) != Vec3d::ZERO);
    }
    for (a, b) in extra {
        quad(&mut m, a, b, b + delta, a + delta)
    }
    for (i, g) in m.faces.iter_mut().enumerate() {
        g.id = i;
    }
    conform(&mut m);
    rebuild(&mut m)?;
    Ok(m)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RayHit {
    pub element_id: ElementId,
    pub face_id: usize,
    pub hit_point: Vec3d,
    pub normal: Vec3d,
    pub distance: f64,
}

pub fn raycast_bodies(bodies: &[BodyMesh], origin: Vec3d, dir: Vec3d) -> Option<RayHit> {
    let dir = dir.try_normalize()?;
    let mut best = None;
    let mut nearest = f64::INFINITY;
    for m in bodies {
        for &[i, j, k] in &m.triangles {
            let [Some(&a), Some(&b), Some(&c)] = [i, j, k].map(|i| m.vertices.get(i as usize))
            else {
                continue;
            };
            let (e, t) = (b - a, c - a);
            let h = dir.cross(t);
            let det = e.dot(h);
            if det.abs() < 1e-12 {
                continue;
            }
            let s = origin - a;
            let u = s.dot(h) / det;
            let q = s.cross(e);
            let v = dir.dot(q) / det;
            let d = t.dot(q) / det;
            if u < -1e-10 || v < -1e-10 || u + v > 1. + 1e-10 || d < EPS || d >= nearest {
                continue;
            }
            let p = origin + dir * d;
            let normal = e.cross(t).normalize();
            let f = m.faces.iter().find(|f| {
                f.normal.dot(normal) > 1. - EPS
                    && f.outer_loop
                        .first()
                        .is_some_and(|o| (p - *o).dot(normal).abs() < EPS)
                    && contains(f, p)
            });
            if f.is_some_and(|f| f.internal_contact) {
                continue;
            }
            nearest = d;
            best = Some(RayHit {
                element_id: m.element_id,
                face_id: f.map_or(usize::MAX, |f| f.id),
                hit_point: p,
                normal,
                distance: d,
            });
        }
    }
    best
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapKind {
    Endpoint,
    Midpoint,
    Center,
    Perpendicular,
    Parallel,
    AxisLock,
    Grid,
    GoldenSection,
    None,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SnapResult {
    pub kind: SnapKind,
    pub point: Vec3d,
    pub element_id: Option<ElementId>,
}

/// Use infer_snap_with_anchor for an axis through the current drawing point.
/// Feature points take priority over continuous edge projections.
pub fn infer_snap(
    cursor: Vec3d,
    bodies: &[BodyMesh],
    axis_lock: Option<Vec3d>,
    grid_mm: f64,
    tolerance_mm: f64,
) -> SnapResult {
    infer_snap_with_anchor(cursor, None, bodies, axis_lock, grid_mm, tolerance_mm)
}

pub fn infer_snap_with_anchor(
    cursor: Vec3d,
    anchor: Option<Vec3d>,
    bodies: &[BodyMesh],
    axis_lock: Option<Vec3d>,
    grid_mm: f64,
    tolerance_mm: f64,
) -> SnapResult {
    use SnapKind as K;
    let project = |base: Vec3d, u: Vec3d| base + u * (cursor - base).dot(u);
    if let Some(u) = axis_lock.and_then(|d| d.try_normalize()) {
        return SnapResult {
            kind: K::AxisLock,
            point: project(anchor.unwrap_or(Vec3d::ZERO), u),
            element_id: None,
        };
    }
    let mut result = SnapResult {
        kind: K::None,
        point: cursor,
        element_id: None,
    };
    let mut rank = (u8::MAX, f64::INFINITY);
    for body in bodies {
        let mut candidate = |point: Vec3d, kind, priority| {
            let d = point.distance(cursor);
            if d <= tolerance_mm && (priority, d) < rank {
                rank = (priority, d);
                result = SnapResult {
                    kind,
                    point,
                    element_id: Some(body.element_id),
                };
            }
        };
        for e in &body.edges {
            candidate(e.a, K::Endpoint, 0);
            candidate(e.b, K::Endpoint, 0);
            candidate(e.a.midpoint(e.b), K::Midpoint, 0);
            for t in [0.3819660112501051, 0.6180339887498949] {
                candidate(e.a.lerp(e.b, t), K::GoldenSection, 0);
            }
            if let Some(u) = (e.b - e.a).try_normalize() {
                let s = (cursor - e.a).dot(u);
                if (0.0..=e.a.distance(e.b)).contains(&s) {
                    candidate(e.a + u * s, K::Perpendicular, 1)
                } else {
                    candidate(e.a + u * s, K::Parallel, 2);
                }
                if let Some(base) = anchor {
                    candidate(project(base, u), K::Parallel, 2);
                }
            }
        }
        if let Some(bb) = body.bbox() {
            candidate(bb.center(), K::Center, 0)
        }
        for f in &body.faces {
            if !f.internal_contact && !f.outer_loop.is_empty() {
                let o = f.outer_loop[0];
                let mut moment = Vec3d::ZERO;
                let mut area = 0.;
                for (a, b) in loops(f).flat_map(|r| pairs(r)) {
                    let (a, b) = (a - o, b - o);
                    let weight = a.cross(b).dot(f.normal);
                    moment += (a + b) * weight;
                    area += weight;
                }
                if area.abs() < EPS {
                    continue;
                }
                let center = o + moment / (3. * area);
                if contains(f, center) {
                    candidate(center, K::Center, 0)
                }
            }
        }
    }
    if result.kind == K::None && grid_mm > 0. && grid_mm.is_finite() {
        result.kind = K::Grid;
        result.point = (cursor / grid_mm).round() * grid_mm;
    }
    result
}
