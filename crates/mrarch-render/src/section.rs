//! Section-plane clipping, `internal_contact` face filtering, oriented cut segment
//! extraction (`n_cut × n_face`), closed Poché loop stitching & `earcutr` triangulation,
//! and clipped shadow-caster geometry.

use mrarch_core::{
    BBox3d, BodyMesh, EdgeKind, ElementCategory, ElementId, FacePolygon, FeatureEdge, Plane3d,
    SectionPlane, Vec2d, Vec3d,
};

#[derive(Debug, Clone)]
pub struct ClippedTriangle {
    pub v: [Vec3d; 3],
    pub normal: Vec3d,
    pub category: ElementCategory,
    pub color_rgba: [u8; 4],
    pub element_id: ElementId,
    pub is_cap: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ClippedEdge {
    pub a: Vec3d,
    pub b: Vec3d,
    pub kind: EdgeKind,
    pub normal_a: Option<Vec3d>,
    pub normal_b: Option<Vec3d>,
}

#[derive(Debug, Clone)]
pub struct PocheLoop {
    pub points: Vec<Vec3d>,
    pub normal: Vec3d,
    pub category: ElementCategory,
    pub element_id: ElementId,
}

/// Complete post-section renderable geometry shared by PNG, SVG, and live GPU renderers.
#[derive(Debug, Clone, Default)]
pub struct ClippedScene {
    pub triangles: Vec<ClippedTriangle>,
    pub poche_triangles: Vec<ClippedTriangle>,
    pub poche_loops: Vec<PocheLoop>,
    pub shadow_triangles: Vec<[Vec3d; 3]>,
    pub edges: Vec<ClippedEdge>,
    pub bbox: Option<BBox3d>,
    pub ground_z: f64,
}

/// Builds an orthonormal basis `(u, v)` on a plane with unit normal `n` such that `u × v = n`.
pub fn plane_basis(n: Vec3d) -> (Vec3d, Vec3d) {
    let n = n.normalize_or(Vec3d::Z);
    let helper = if n.z.abs() < 0.9 { Vec3d::Z } else { Vec3d::X };
    let u = helper.cross(n).normalize();
    let v = n.cross(u).normalize();
    (u, v)
}

/// Clips all `BodyMesh`es against an optional active `SectionPlane`:
/// - Respects `FacePolygon.internal_contact` (internal wall miter contact faces are skipped)
/// - Keeps `(p - origin) · normal <= 0`
/// - Extracts oriented cut segments (`n_cut × n_face`), stitches closed loops, triangulates Poché caps via `earcutr`
/// - Clips ground shadow casters by the same section plane so Z-Cut Plan views are never buried under roof shadows
pub fn clip_bodies_for_render(bodies: &[BodyMesh], section: &SectionPlane) -> ClippedScene {
    let mut scene = ClippedScene::default();
    let active_plane: Option<Plane3d> = if section.enabled {
        section.as_plane3d().ok()
    } else {
        None
    };

    let mut min_z = f64::INFINITY;
    let mut all_bbox: Option<BBox3d> = None;

    for body in bodies {
        let raw_tris = extract_render_triangles(body);
        let mut body_cut_segments: Vec<(Vec3d, Vec3d)> = Vec::new();

        for (v0, v1, v2, face_n) in raw_tris {
            if let Some(plane) = active_plane {
                let (kept, cut_seg) = clip_triangle_against_plane([v0, v1, v2], face_n, &plane);
                for tri in kept {
                    expand_scene_bounds(&mut all_bbox, &mut min_z, &tri);
                    if body.category != ElementCategory::Glazing {
                        scene.shadow_triangles.push(tri);
                    }
                    scene.triangles.push(ClippedTriangle {
                        v: tri,
                        normal: face_n,
                        category: body.category,
                        color_rgba: body.color_rgba,
                        element_id: body.element_id,
                        is_cap: false,
                    });
                }
                if let Some(seg) = cut_seg {
                    body_cut_segments.push(seg);
                }
            } else {
                let tri = [v0, v1, v2];
                expand_scene_bounds(&mut all_bbox, &mut min_z, &tri);
                if body.category != ElementCategory::Glazing {
                    scene.shadow_triangles.push(tri);
                }
                scene.triangles.push(ClippedTriangle {
                    v: tri,
                    normal: face_n,
                    category: body.category,
                    color_rgba: body.color_rgba,
                    element_id: body.element_id,
                    is_cap: false,
                });
            }
        }

        // Clip feature edges against section plane
        for edge in &body.edges {
            let clipped = if let Some(plane) = active_plane {
                clip_edge_against_plane(edge, &plane)
            } else {
                Some((edge.a, edge.b))
            };
            if let Some((a, b)) = clipped {
                if (b - a).length_squared() > 1e-4 {
                    scene.edges.push(ClippedEdge {
                        a,
                        b,
                        kind: edge.kind,
                        normal_a: edge.normal_a,
                        normal_b: edge.normal_b,
                    });
                }
            }
        }

        // Stitch oriented cut segments into watertight Poché caps & crisp SectionCut outlines
        if let Some(plane) = active_plane {
            if !body_cut_segments.is_empty() {
                let (closed_loops, open_chains) = stitch_oriented_segments(&body_cut_segments);

                // Emit crisp SectionCut edges for every closed loop and open chain
                for lp in &closed_loops {
                    for i in 0..lp.len() {
                        let a = lp[i];
                        let b = lp[(i + 1) % lp.len()];
                        if (b - a).length_squared() > 1e-4 {
                            scene.edges.push(ClippedEdge {
                                a,
                                b,
                                kind: EdgeKind::SectionCut,
                                normal_a: Some(plane.normal),
                                normal_b: None,
                            });
                        }
                    }
                    scene.poche_loops.push(PocheLoop {
                        points: lp.clone(),
                        normal: plane.normal,
                        category: body.category,
                        element_id: body.element_id,
                    });
                }
                for chain in &open_chains {
                    for pair in chain.windows(2) {
                        if (pair[1] - pair[0]).length_squared() > 1e-4 {
                            scene.edges.push(ClippedEdge {
                                a: pair[0],
                                b: pair[1],
                                kind: EdgeKind::SectionCut,
                                normal_a: Some(plane.normal),
                                normal_b: None,
                            });
                        }
                    }
                }

                // Triangulate closed loops into watertight Poché cap triangles (skip thin glass)
                if body.is_closed_solid
                    && body.category != ElementCategory::Glazing
                    && !closed_loops.is_empty()
                {
                    let cap_tris = triangulate_poche_loops(&closed_loops, &plane);
                    let poche_rgba = [
                        section.poche_rgb[0],
                        section.poche_rgb[1],
                        section.poche_rgb[2],
                        255,
                    ];
                    for tri in cap_tris {
                        expand_scene_bounds(&mut all_bbox, &mut min_z, &tri);
                        scene.poche_triangles.push(ClippedTriangle {
                            v: tri,
                            normal: plane.normal,
                            category: body.category,
                            color_rgba: poche_rgba,
                            element_id: body.element_id,
                            is_cap: true,
                        });
                    }
                }
            }
        }
    }

    scene.bbox = all_bbox;
    scene.ground_z = if min_z.is_finite() { min_z } else { 0.0 };
    scene
}

fn expand_scene_bounds(bbox: &mut Option<BBox3d>, min_z: &mut f64, tri: &[Vec3d; 3]) {
    for &p in tri {
        if p.z < *min_z {
            *min_z = p.z;
        }
        match bbox {
            Some(b) => b.expand_point(p),
            None => *bbox = Some(BBox3d { min: p, max: p }),
        }
    }
}

/// Extracts outward-wound triangles for a `BodyMesh`, skipping any `FacePolygon`
/// flagged with `internal_contact == true`.
fn extract_render_triangles(body: &BodyMesh) -> Vec<(Vec3d, Vec3d, Vec3d, Vec3d)> {
    if !body.faces.is_empty() {
        let mut out = Vec::with_capacity(body.triangles.len().max(body.faces.len() * 2));
        for face in &body.faces {
            if face.internal_contact || face.outer_loop.len() < 3 {
                continue;
            }
            triangulate_face_polygon(face, &mut out);
        }
        return out;
    }

    let mut out = Vec::with_capacity(body.triangles.len());
    for &[i0, i1, i2] in &body.triangles {
        let (Some(&v0), Some(&v1), Some(&v2)) = (
            body.vertices.get(i0 as usize),
            body.vertices.get(i1 as usize),
            body.vertices.get(i2 as usize),
        ) else {
            continue;
        };
        let cross = (v1 - v0).cross(v2 - v0);
        let len = cross.length();
        if len < 1e-6 {
            continue;
        }
        let n = cross / len;
        out.push((v0, v1, v2, n));
    }
    out
}

/// Triangulates a planar `FacePolygon` (with optional holes) via `earcutr`, ensuring
/// triangle winding matches `face.normal`.
fn triangulate_face_polygon(face: &FacePolygon, out: &mut Vec<(Vec3d, Vec3d, Vec3d, Vec3d)>) {
    let n = face.normal.normalize_or(Vec3d::Z);
    if face.holes.is_empty() && face.outer_loop.len() == 3 {
        let (a, b, c) = (face.outer_loop[0], face.outer_loop[1], face.outer_loop[2]);
        let tri_n = (b - a).cross(c - a);
        if tri_n.length_squared() > 1e-6 {
            if tri_n.dot(n) >= 0.0 {
                out.push((a, b, c, n));
            } else {
                out.push((a, c, b, n));
            }
        }
        return;
    }

    let origin = face.outer_loop[0];
    let (u, v) = plane_basis(n);

    let mut pts3d: Vec<Vec3d> = Vec::new();
    let mut coords: Vec<f64> = Vec::new();
    let mut hole_indices: Vec<usize> = Vec::new();

    for &p in &face.outer_loop {
        let rel = p - origin;
        pts3d.push(p);
        coords.push(rel.dot(u));
        coords.push(rel.dot(v));
    }

    for hole in &face.holes {
        if hole.len() < 3 {
            continue;
        }
        hole_indices.push(pts3d.len());
        for &p in hole {
            let rel = p - origin;
            pts3d.push(p);
            coords.push(rel.dot(u));
            coords.push(rel.dot(v));
        }
    }

    let Ok(indices) = earcutr::earcut(&coords, &hole_indices, 2) else {
        return;
    };

    for chunk in indices.as_chunks::<3>().0 {
        let a = pts3d[chunk[0]];
        let b = pts3d[chunk[1]];
        let c = pts3d[chunk[2]];
        let tri_n = (b - a).cross(c - a);
        if tri_n.length_squared() <= 1e-6 {
            continue;
        }
        if tri_n.dot(n) >= 0.0 {
            out.push((a, b, c, n));
        } else {
            out.push((a, c, b, n));
        }
    }
}

/// Clips a single triangle against `plane` (kept half-space: `signed_distance <= 0`).
/// Returns `(kept_triangles, optional_oriented_cut_segment)` where the cut segment `(a -> b)`
/// is oriented along `n_cut × n_face`.
fn clip_triangle_against_plane(
    tri: [Vec3d; 3],
    face_n: Vec3d,
    plane: &Plane3d,
) -> (Vec<[Vec3d; 3]>, Option<(Vec3d, Vec3d)>) {
    const EPS: f64 = 1e-5;
    let d = [
        plane.signed_distance(tri[0]),
        plane.signed_distance(tri[1]),
        plane.signed_distance(tri[2]),
    ];

    let inside = [d[0] <= EPS, d[1] <= EPS, d[2] <= EPS];
    let in_count = inside.iter().filter(|&&b| b).count();

    if in_count == 3 {
        return (vec![tri], None);
    }
    if in_count == 0 {
        return (Vec::new(), None);
    }

    // Standard Sutherland-Hodgman clip of triangle against d <= 0
    let mut poly: Vec<Vec3d> = Vec::with_capacity(4);
    let mut crossings: Vec<Vec3d> = Vec::with_capacity(2);

    for i in 0..3 {
        let j = (i + 1) % 3;
        let a = tri[i];
        let b = tri[j];
        let da = d[i];
        let db = d[j];
        let a_in = inside[i];
        let b_in = inside[j];

        if a_in {
            poly.push(a);
            if !b_in {
                let t = (da / (da - db)).clamp(0.0, 1.0);
                let p = a.lerp(b, t);
                poly.push(p);
                crossings.push(p);
            }
        } else if b_in {
            let t = (da / (da - db)).clamp(0.0, 1.0);
            let p = a.lerp(b, t);
            poly.push(p);
            crossings.push(p);
        }
    }

    let mut kept = Vec::new();
    if poly.len() >= 3 {
        for i in 1..(poly.len() - 1) {
            let a = poly[0];
            let b = poly[i];
            let c = poly[i + 1];
            if (b - a).cross(c - a).length_squared() > 1e-6 {
                kept.push([a, b, c]);
            }
        }
    }

    // Extract oriented cut segment aligned with `n_cut × n_face`
    let cut_seg = if crossings.len() == 2 {
        let p0 = crossings[0];
        let p1 = crossings[1];
        if (p1 - p0).length_squared() > 1e-4 {
            let desired_dir = plane.normal.cross(face_n);
            if desired_dir.length_squared() > 1e-10 {
                if (p1 - p0).dot(desired_dir) >= 0.0 {
                    Some((p0, p1))
                } else {
                    Some((p1, p0))
                }
            } else {
                Some((p0, p1))
            }
        } else {
            None
        }
    } else {
        None
    };

    (kept, cut_seg)
}

fn clip_edge_against_plane(edge: &FeatureEdge, plane: &Plane3d) -> Option<(Vec3d, Vec3d)> {
    const EPS: f64 = 1e-4;
    let da = plane.signed_distance(edge.a);
    let db = plane.signed_distance(edge.b);
    if da > EPS && db > EPS {
        return None;
    }
    if da <= EPS && db <= EPS {
        return Some((edge.a, edge.b));
    }
    let t = (da / (da - db)).clamp(0.0, 1.0);
    let p = edge.a.lerp(edge.b, t);
    if da <= EPS {
        Some((edge.a, p))
    } else {
        Some((p, edge.b))
    }
}

/// Stitches oriented cut segments `(a -> b)` into closed loops and residual open chains.
fn stitch_oriented_segments(segments: &[(Vec3d, Vec3d)]) -> (Vec<Vec<Vec3d>>, Vec<Vec<Vec3d>>) {
    let mut remaining: Vec<(Vec3d, Vec3d)> = segments
        .iter()
        .copied()
        .filter(|(a, b)| (*b - *a).length_squared() > 1e-4)
        .collect();
    let mut closed_loops = Vec::new();
    let mut open_chains = Vec::new();

    const TIGHT_TOL: f64 = 0.05; // 0.05 mm
    const LOOSE_TOL: f64 = 1.0; // 1.0 mm fallback for minor numeric gaps

    while let Some((start, end)) = remaining.pop() {
        let mut chain = vec![start, end];

        loop {
            let cur_end = *chain.last().unwrap();
            // Check if chain already closes back to start
            if chain.len() >= 3 && (cur_end - chain[0]).length() <= TIGHT_TOL {
                break;
            }
            // Find next segment starting at cur_end
            let next_idx = find_matching_segment(&remaining, cur_end, TIGHT_TOL)
                .or_else(|| find_matching_segment(&remaining, cur_end, LOOSE_TOL));
            if let Some((idx, flip)) = next_idx {
                let (sa, sb) = remaining.swap_remove(idx);
                let next_pt = if flip { sa } else { sb };
                if (next_pt - cur_end).length() > 1e-3 {
                    chain.push(next_pt);
                }
            } else {
                break;
            }
        }

        // Check closure
        if chain.len() >= 3 {
            let first = chain[0];
            let last = *chain.last().unwrap();
            if (last - first).length() <= LOOSE_TOL {
                if (last - first).length() <= LOOSE_TOL {
                    chain.pop();
                }
                let simplified = simplify_closed_loop(&chain);
                if simplified.len() >= 3 {
                    closed_loops.push(simplified);
                    continue;
                }
            }
        }
        if chain.len() >= 2 {
            open_chains.push(chain);
        }
    }

    (closed_loops, open_chains)
}

fn find_matching_segment(
    remaining: &[(Vec3d, Vec3d)],
    point: Vec3d,
    tol: f64,
) -> Option<(usize, bool)> {
    let mut best_directed: Option<(usize, f64)> = None;
    for (i, &(a, _)) in remaining.iter().enumerate() {
        let d = (a - point).length();
        if d <= tol && best_directed.is_none_or(|(_, bd)| d < bd) {
            best_directed = Some((i, d));
        }
    }
    if let Some((idx, _)) = best_directed {
        return Some((idx, false));
    }
    // Fallback: match reversed endpoint if an open shell had inconsistent winding
    let mut best_rev: Option<(usize, f64)> = None;
    for (i, &(_, b)) in remaining.iter().enumerate() {
        let d = (b - point).length();
        if d <= tol && best_rev.is_none_or(|(_, bd)| d < bd) {
            best_rev = Some((i, d));
        }
    }
    best_rev.map(|(idx, _)| (idx, true))
}

fn simplify_closed_loop(pts: &[Vec3d]) -> Vec<Vec3d> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len());
    let n = pts.len();
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let d1 = curr - prev;
        let d2 = next - curr;
        if d1.length_squared() < 1e-4 || d2.length_squared() < 1e-4 {
            continue;
        }
        let cross_len = d1.normalize().cross(d2.normalize()).length();
        if cross_len > 1e-4 {
            out.push(curr);
        }
    }
    if out.len() >= 3 {
        out
    } else {
        pts.to_vec()
    }
}

/// Projects closed 3D loops onto `plane`, classifies outer vs hole loops by signed area,
/// and triangulates each outer loop + its interior holes via `earcutr`.
fn triangulate_poche_loops(loops: &[Vec<Vec3d>], plane: &Plane3d) -> Vec<[Vec3d; 3]> {
    let (u, v) = plane_basis(plane.normal);
    let mut loops_2d: Vec<(Vec<Vec2d>, Vec<Vec3d>, f64)> = Vec::new();

    for lp in loops {
        if lp.len() < 3 {
            continue;
        }
        let p2: Vec<Vec2d> = lp
            .iter()
            .map(|&p| {
                let rel = p - plane.origin;
                Vec2d::new(rel.dot(u), rel.dot(v))
            })
            .collect();
        let area = signed_area_2d_local(&p2);
        if area.abs() < 1e-2 {
            continue;
        }
        loops_2d.push((p2, lp.clone(), area));
    }

    if loops_2d.is_empty() {
        return Vec::new();
    }

    // Separate outer (CCW, area > 0) and hole (CW, area < 0) loops.
    // If all loops have negative area (e.g., inverted winding), flip them to outer loops.
    let has_positive = loops_2d.iter().any(|(_, _, a)| *a > 0.0);
    let mut outers: Vec<usize> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();

    for (idx, (_, _, area)) in loops_2d.iter_mut().enumerate() {
        if !has_positive {
            *area = -*area;
            outers.push(idx);
        } else if *area > 0.0 {
            outers.push(idx);
        } else {
            holes.push(idx);
        }
    }

    // Assign each hole to the smallest-area outer loop containing its first vertex
    let mut outer_holes: Vec<Vec<usize>> = vec![Vec::new(); outers.len()];
    for hi in holes {
        let probe = loops_2d[hi].0[0];
        let mut best_outer: Option<(usize, f64)> = None;
        for (oi_pos, &oi) in outers.iter().enumerate() {
            if point_in_polygon_2d(probe, &loops_2d[oi].0) {
                let area = loops_2d[oi].2.abs();
                if best_outer.is_none_or(|(_, ba)| area < ba) {
                    best_outer = Some((oi_pos, area));
                }
            }
        }
        if let Some((oi_pos, _)) = best_outer {
            outer_holes[oi_pos].push(hi);
        } else {
            // Standalone loop with reversed winding: render as outer
            outers.push(hi);
            outer_holes.push(Vec::new());
        }
    }

    let mut tris = Vec::new();
    for (oi_pos, &oi) in outers.iter().enumerate() {
        let mut pts3d: Vec<Vec3d> = Vec::new();
        let mut coords: Vec<f64> = Vec::new();
        let mut hole_indices: Vec<usize> = Vec::new();

        for (p2, p3) in loops_2d[oi].0.iter().zip(loops_2d[oi].1.iter()) {
            pts3d.push(*p3);
            coords.push(p2.x);
            coords.push(p2.y);
        }

        for &hi in &outer_holes[oi_pos] {
            hole_indices.push(pts3d.len());
            for (p2, p3) in loops_2d[hi].0.iter().zip(loops_2d[hi].1.iter()) {
                pts3d.push(*p3);
                coords.push(p2.x);
                coords.push(p2.y);
            }
        }

        let Ok(indices) = earcutr::earcut(&coords, &hole_indices, 2) else {
            continue;
        };

        for chunk in indices.as_chunks::<3>().0 {
            let a = pts3d[chunk[0]];
            let b = pts3d[chunk[1]];
            let c = pts3d[chunk[2]];
            let tri_n = (b - a).cross(c - a);
            if tri_n.length_squared() <= 1e-6 {
                continue;
            }
            if tri_n.dot(plane.normal) >= 0.0 {
                tris.push([a, b, c]);
            } else {
                tris.push([a, c, b]);
            }
        }
    }

    tris
}

fn signed_area_2d_local(pts: &[Vec2d]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let o = pts[0];
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i] - o;
        let b = pts[(i + 1) % pts.len()] - o;
        sum += a.x * b.y - b.x * a.y;
    }
    0.5 * sum
}

fn point_in_polygon_2d(p: Vec2d, poly: &[Vec2d]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let pi = poly[i];
        let pj = poly[j];
        let intersect = ((pi.y > p.y) != (pj.y > p.y))
            && (p.x < (pj.x - pi.x) * (p.y - pi.y) / (pj.y - pi.y + 1e-18) + pi.x);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}
