//! Double precision building solids, editing and inference in world millimeters.
use mrarch_core::units::signed_area_2d;
pub use mrarch_core::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod edit;
pub mod nurbs;
mod nurbs_data;
pub use nurbs::{NurbsCurve3d, NurbsSurface3d};
mod walls;
pub use edit::*;

const EPS: f64 = 1e-6;
#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("Invalid geometry: {0}")]
    Geometry(&'static str),
    #[error("No face with id {0}")]
    MissingFace(usize),
}
use KernelError::Geometry;

fn empty(e: &BimElement, color: [u8; 4]) -> BodyMesh {
    BodyMesh {
        name: e.name().into(),
        element_id: e.id(),
        category: e.category(),
        color_rgba: color,
        vertices: vec![],
        normals: vec![],
        triangles: vec![],
        faces: vec![],
        edges: vec![],
        is_closed_solid: true,
    }
}
fn pairs<T: Copy>(p: &[T]) -> impl Iterator<Item = (T, T)> + '_ {
    p.iter().copied().zip(p.iter().cycle().skip(1).copied())
}
fn normal(p: &[Vec3d]) -> Vec3d {
    pairs(p)
        .map(|(a, b)| (a - p[0]).cross(b - p[0]))
        .sum::<Vec3d>()
        .normalize_or_zero()
}
fn face(m: &mut BodyMesh, p: Vec<Vec3d>) {
    let n = normal(&p);
    if n != Vec3d::ZERO {
        m.faces.push(FacePolygon {
            id: m.faces.len(),
            outer_loop: p,
            holes: vec![],
            normal: n,
            category: m.category,
            internal_contact: false,
        });
    }
}
fn quad(m: &mut BodyMesh, a: Vec3d, b: Vec3d, c: Vec3d, d: Vec3d) {
    face(m, vec![a, b, c, d]);
}

/// Band boundaries and T-junctions may split just one of two coincident
/// sides. Share every station on both loops so triangulation is conforming
/// and feature classification can cancel partial coplanar seams.
fn conform(m: &mut BodyMesh) {
    let mut vertices: Vec<_> = m
        .faces
        .iter()
        .flat_map(|f| f.outer_loop.iter().chain(f.holes.iter().flatten()))
        .copied()
        .collect();
    vertices.sort_by(|a, b| {
        a.x.total_cmp(&b.x)
            .then(a.y.total_cmp(&b.y))
            .then(a.z.total_cmp(&b.z))
    });
    vertices.dedup_by(|a, b| a.distance(*b) < EPS);
    for f in &mut m.faces {
        for ring in std::iter::once(&mut f.outer_loop).chain(&mut f.holes) {
            let mut points = vec![];
            for (a, b) in pairs(ring) {
                let len = a.distance(b);
                if len < EPS {
                    continue;
                }
                let u = (b - a) / len;
                let lo = a.min(b) - Vec3d::splat(EPS);
                let hi = a.max(b) + Vec3d::splat(EPS);
                let from = vertices.partition_point(|p| p.x < lo.x);
                let to = vertices.partition_point(|p| p.x <= hi.x);
                let mut splits = vec![];
                for &p in &vertices[from..to] {
                    if p.y < lo.y || p.y > hi.y || p.z < lo.z || p.z > hi.z {
                        continue;
                    }
                    let t = (p - a).dot(u);
                    if t > EPS && t < len - EPS && (p - a - u * t).length() < EPS {
                        splits.push(t)
                    }
                }
                splits.sort_by(f64::total_cmp);
                splits.dedup_by(|x, y| (*x - *y).abs() < EPS);
                points.push(a);
                points.extend(splits.into_iter().map(|t| a + u * t));
            }
            *ring = points;
        }
    }
}

/// All derived buffers come from the same oriented face loops. Local projection
/// keeps triangulation stable even for projects with large survey coordinates.
fn rebuild(m: &mut BodyMesh) -> Result<(), KernelError> {
    if matches!(m.category, ElementCategory::Wall | ElementCategory::Roof) {
        conform(m)
    }
    m.vertices.clear();
    m.normals.clear();
    m.triangles.clear();
    m.edges.clear();
    let key = |p: Vec3d| (p / EPS).round().to_array().map(|v| v as i64);
    let mut edges = BTreeMap::new();
    for f in &m.faces {
        let n = f.normal.normalize_or_zero();
        let o = *f.outer_loop.first().ok_or(Geometry("empty face"))?;
        if n == Vec3d::ZERO {
            return Err(Geometry("invalid face normal"));
        }
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);
        let base = m.vertices.len() as u32;
        let mut xy = vec![];
        let mut holes = vec![];
        for (i, ring) in std::iter::once(&f.outer_loop).chain(&f.holes).enumerate() {
            if ring.len() < 3 {
                return Err(Geometry("short loop"));
            }
            if i > 0 {
                holes.push(xy.len() / 2);
            }
            for (a, b) in pairs(ring) {
                if !a.is_finite() || (a - o).dot(n).abs() > EPS {
                    return Err(Geometry("non-planar face"));
                }
                xy.extend([(a - o).dot(u), (a - o).dot(v)]);
                m.vertices.push(a);
                m.normals.push(n);
                if f.internal_contact || a.distance(b) < EPS {
                    continue;
                }
                let (x, y) = (key(a), key(b));
                let edge = edges.entry((x.min(y), x.max(y))).or_insert(FeatureEdge {
                    a,
                    b,
                    kind: EdgeKind::Boundary,
                    normal_a: None,
                    normal_b: None,
                });
                if edge.normal_a.is_none() {
                    edge.normal_a = Some(n)
                } else {
                    edge.normal_b = Some(n);
                    edge.kind = EdgeKind::SharpCrease;
                }
            }
        }
        let indices =
            earcutr::earcut(&xy, &holes, 2).map_err(|_| Geometry("triangulation failed"))?;
        if indices.is_empty() {
            return Err(Geometry("degenerate face"));
        }
        for t in indices.as_chunks::<3>().0 {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| base + i as u32);
            let p = m.vertices[a as usize];
            let orient = (m.vertices[b as usize] - p)
                .cross(m.vertices[c as usize] - p)
                .dot(n);
            if orient.abs() > EPS * EPS {
                m.triangles
                    .push(if orient > 0. { [a, b, c] } else { [a, c, b] })
            }
        }
    }
    m.edges.extend(
        edges
            .into_values()
            // A horizontal wall edge bordering only a hidden contact
            // is the joint across the top/bottom of the two wall caps.
            .filter(|e| {
                !(m.category == ElementCategory::Wall
                    && e.normal_b.is_none()
                    && e.normal_a.is_some_and(|n| n.z.abs() > 1. - EPS)
                    && (e.a.z - e.b.z).abs() < EPS)
            })
            .filter(|e| !matches!((e.normal_a,e.normal_b),(Some(a),Some(b)) if a.dot(b)>1.-1e-10)),
    );
    Ok(())
}

fn oriented(points: &[Vec2d], ccw: bool) -> Vec<Vec2d> {
    let mut p = points.to_vec();
    if p.len() > 1 && p[0].distance(p[p.len() - 1]) < EPS {
        p.pop();
    }
    if (signed_area_2d(&p) > 0.) != ccw {
        p.reverse();
    }
    p
}

/// Extrude an oriented, possibly perforated, cross-section by a constant vector.
fn prism(m: &mut BodyMesh, rings: &[Vec<Vec2d>], map: impl Fn(Vec2d) -> Vec3d, delta: Vec3d) {
    let mut base: Vec<Vec<_>> = rings
        .iter()
        .map(|p| p.iter().copied().map(&map).collect())
        .collect();
    if base.is_empty() || normal(&base[0]) == Vec3d::ZERO {
        return;
    }
    if normal(&base[0]).dot(delta) < 0. {
        for r in &mut base {
            r.reverse();
        }
    }
    let cap = |r: &Vec<Vec3d>| r.iter().map(|p| *p + delta).collect::<Vec<_>>();
    face(m, cap(&base[0]));
    m.faces.last_mut().unwrap().holes = base[1..].iter().map(cap).collect();
    for ring in &base {
        for (a, b) in pairs(ring) {
            quad(m, a, b, b + delta, a + delta)
        }
    }
    for r in &mut base {
        r.reverse();
    }
    face(m, base.remove(0));
    m.faces.last_mut().unwrap().holes = base;
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct BlondelCheck {
    pub riser_mm: f64,
    pub tread_mm: f64,
    pub two_r_plus_t_mm: f64,
    pub comfortable: bool,
}
pub fn blondel_check(stair: &BimElement) -> Option<BlondelCheck> {
    let BimElement::Stair {
        start,
        end,
        total_rise_mm,
        riser_count,
        ..
    } = stair
    else {
        return None;
    };
    if *riser_count == 0 {
        return None;
    }
    let n = f64::from(*riser_count);
    let (r, t) = (total_rise_mm / n, start.distance(*end) / n);
    Some(BlondelCheck {
        riser_mm: r,
        tread_mm: t,
        two_r_plus_t_mm: 2. * r + t,
        comfortable: (590.0..=650.0).contains(&(2. * r + t)),
    })
}

// Cancel paired half-edges, then trace each connected planar boundary.
fn merge_loops(rings: &[Vec<Vec3d>]) -> Result<Vec<Vec<Vec3d>>, KernelError> {
    let mut edges: Vec<(Vec3d, Vec3d)> = vec![];
    for (a, b) in rings.iter().flat_map(|ring| pairs(ring)) {
        if a.distance(b) < EPS {
            continue;
        }
        if let Some(i) = edges
            .iter()
            .position(|(c, d)| a.distance(*d) < EPS && b.distance(*c) < EPS)
        {
            edges.swap_remove(i);
        } else {
            edges.push((a, b));
        }
    }
    let mut result = vec![];
    while let Some((start, mut end)) = edges.pop() {
        let mut ring = vec![start];
        while end.distance(start) > EPS {
            ring.push(end);
            let i = edges
                .iter()
                .position(|(a, _)| a.distance(end) < EPS)
                .ok_or(Geometry("open planar boundary"))?;
            end = edges.swap_remove(i).1;
        }
        simplify_loop(&mut ring);
        if ring.len() >= 3 {
            result.push(ring);
        }
    }
    Ok(result)
}

fn simplify_loop(r: &mut Vec<Vec3d>) {
    let mut i = 0;
    while r.len() >= 3 && i < r.len() {
        let prev = r[(i + r.len() - 1) % r.len()];
        let next = r[(i + 1) % r.len()];
        let (a, b) = (r[i] - prev, next - r[i]);
        if a.length() < EPS
            || b.length() < EPS
            || a.cross(b).length() < EPS * a.length().max(b.length())
        {
            r.remove(i);
            i = i.saturating_sub(1);
        } else {
            i += 1
        }
    }
}

fn roof(
    m: &mut BodyMesh,
    p: &[Vec2d],
    base: f64,
    t: f64,
    kind: RoofKind,
) -> Result<(), KernelError> {
    let (pitch, over, x, gable) = match kind {
        RoofKind::Flat => (0., 0., true, false),
        RoofKind::Shed {
            pitch_deg,
            overhang_mm,
        } => (pitch_deg, overhang_mm, true, false),
        RoofKind::Gable {
            pitch_deg,
            ridge_along_x,
            overhang_mm,
        } => (pitch_deg, overhang_mm, ridge_along_x, true),
    };
    if pitch.abs() >= 90. || p.len() < 3 {
        return Err(Geometry("invalid roof profile"));
    }
    let slope = pitch.to_radians().tan();
    let outline = offset_polygon_2d(&oriented(p, true), over)?;
    let axis = if x { Vec2d::Y } else { Vec2d::X };
    let (lo, hi) = outline
        .iter()
        .map(|q| q.dot(axis))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), s| {
            (a.min(s), b.max(s))
        });
    let mid = (lo + hi) * 0.5;
    let bottom = |q: Vec2d| q.extend(base);
    if !gable {
        prism(
            m,
            &[outline],
            |q| q.extend(base + slope * (q.dot(axis) - lo)),
            Vec3d::Z * t,
        );
    } else {
        // Split the top along the ridge. End walls have a rectangular fascia
        // and a triangular gable, with no internal diaphragm under the ridge.
        let eave = |q: Vec2d| q.extend(base + t);
        let top =
            |q: Vec2d| q.extend(base + t + slope * ((hi - lo) * 0.5 - (q.dot(axis) - mid).abs()));
        let mut rim = vec![];
        for (a, b) in pairs(&outline) {
            rim.push(a);
            let (s, r) = (a.dot(axis) - mid, b.dot(axis) - mid);
            if s * r < 0. {
                rim.push(a.lerp(b, s / (s - r)));
            }
            quad(m, bottom(a), bottom(b), eave(b), eave(a));
        }
        // Triangulate the footprint first, then split each triangle so that
        // concave footprints can have disconnected roof slopes.
        let xy: Vec<_> = outline.iter().flat_map(|p| p.to_array()).collect();
        let mut slopes = [vec![], vec![]];
        for tri in earcutr::earcut(&xy, &[], 2)
            .map_err(|_| Geometry("invalid roof"))?
            .as_chunks::<3>()
            .0
        {
            let poly = oriented(&tri.iter().map(|&i| outline[i]).collect::<Vec<_>>(), true);
            for (pieces, sign) in slopes.iter_mut().zip([-1., 1.]) {
                let clipped = walls::clip(&poly, axis * mid, axis * sign);
                pieces.push(clipped.into_iter().map(top).collect());
            }
        }
        for pieces in slopes {
            for boundary in merge_loops(&pieces)? {
                face(m, boundary);
            }
        }
        for (a, b) in pairs(&rim) {
            let mut side = vec![eave(a), eave(b), top(b), top(a)];
            side.dedup_by(|a, b| a.distance(*b) < EPS);
            if side[0].distance(*side.last().unwrap()) < EPS {
                side.pop();
            }
            face(m, side);
        }
        face(m, outline.into_iter().rev().map(bottom).collect());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DocumentTessellator;
impl Tessellator for DocumentTessellator {
    fn tessellate_document(&self, doc: &Document) -> Vec<BodyMesh> {
        self.try_tessellate_document(doc).unwrap_or_else(|_| {
            doc.elements
                .values()
                .filter_map(|e| tessellate_element(doc, e).ok())
                .flatten()
                .collect()
        })
    }
}
impl DocumentTessellator {
    pub fn try_tessellate_document(&self, doc: &Document) -> Result<Vec<BodyMesh>, KernelError> {
        let mut bodies = vec![];
        for e in doc.elements.values() {
            bodies.extend(tessellate_element(doc, e)?);
        }
        Ok(bodies)
    }
}

pub fn tessellate_element(doc: &Document, e: &BimElement) -> Result<Vec<BodyMesh>, KernelError> {
    let mut m = empty(e, [213, 207, 192, 255]);
    match e {
        BimElement::DirectSolid { mesh, .. } => return Ok(vec![mesh.clone()]),
        BimElement::NurbsSurface {
            id, name, surface, ..
        } => {
            return Ok(vec![NurbsSurface3d::new(surface.clone())?.to_body_mesh(
                *id,
                name,
                [184, 137, 91, 255],
                24,
                16,
            )?]);
        }
        BimElement::Room { .. } | BimElement::Opening { .. } => return Ok(vec![]),
        BimElement::Wall { .. } => return walls::build(doc, e),
        BimElement::Slab {
            story_id,
            outer_loop,
            holes,
            offset_mm,
            thickness_mm,
            ..
        } => {
            m.color_rgba = [180, 177, 167, 255];
            let z = doc.story_elevation(*story_id) + offset_mm - thickness_mm;
            let mut rings = vec![oriented(outer_loop, true)];
            rings.extend(holes.iter().map(|h| oriented(h, false)));
            prism(&mut m, &rings, |q| q.extend(z), Vec3d::Z * *thickness_mm);
        }
        BimElement::Column {
            story_id,
            center,
            width_mm,
            depth_mm,
            height_mm,
            circular,
            ..
        } => {
            let z = doc.story_elevation(*story_id);
            let (w, d) = (*width_mm, *depth_mm);
            m.color_rgba = [154, 105, 68, 255];
            if !circular {
                let half = Vec2d::new(w, d) * 0.5;
                return Ok(vec![BodyMesh::from_box(
                    e.id(),
                    e.name(),
                    e.category(),
                    m.color_rgba,
                    (*center - half).extend(z),
                    (*center + half).extend(z + height_mm),
                )]);
            }
            let ring = (0..24)
                .map(|i| {
                    *center
                        + Vec2d::from_angle(f64::from(i) * std::f64::consts::TAU / 24.)
                            * Vec2d::new(w, d)
                            * 0.5
                })
                .collect();
            prism(&mut m, &[ring], |p| p.extend(z), Vec3d::Z * *height_mm);
            rebuild(&mut m)?;
            for (n, p) in m.normals.iter_mut().zip(&m.vertices) {
                if n.z.abs() < EPS {
                    *n = ((p.truncate() - *center) / Vec2d::new(w * w, d * d))
                        .normalize()
                        .extend(0.)
                }
            }
            // Keep the facet normals on vertical silhouette candidates.
            return Ok(vec![m]);
        }
        BimElement::Roof {
            footprint,
            thickness_mm,
            base_elevation_mm,
            roof_kind,
            ..
        } => {
            m.color_rgba = [76, 82, 81, 255];
            roof(
                &mut m,
                footprint,
                *base_elevation_mm,
                *thickness_mm,
                *roof_kind,
            )?;
        }
        BimElement::Stair {
            story_id,
            start,
            end,
            width_mm,
            total_rise_mm,
            riser_count,
            slab_thickness_mm,
            ..
        } => {
            let b = blondel_check(e).ok_or(Geometry("empty stair"))?;
            let u = (*end - *start).normalize();
            let side = u.perp() * *width_mm;
            let z = doc.story_elevation(*story_id);
            let mut profile = vec![];
            for i in 0..*riser_count {
                let i = f64::from(i);
                profile.push(Vec2d::new(i * b.tread_mm, i * b.riser_mm));
                profile.push(Vec2d::new(i * b.tread_mm, (i + 1.) * b.riser_mm));
            }
            let run = start.distance(*end);
            profile.extend([
                Vec2d::new(run, *total_rise_mm),
                Vec2d::new(run, total_rise_mm - slab_thickness_mm),
                Vec2d::new(0., -slab_thickness_mm),
            ]);
            prism(
                &mut m,
                &[profile],
                |p| (*start - side * 0.5 + u * p.x).extend(z + p.y),
                side.extend(0.),
            );
        }
    }
    rebuild(&mut m)?;
    Ok(vec![m])
}

#[cfg(test)]
mod tests;
