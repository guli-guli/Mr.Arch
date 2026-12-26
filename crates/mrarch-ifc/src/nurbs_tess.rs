//! Self-contained rational Cox-de Boor NURBS surface tessellator (used when
//! exporting `BimElement::NurbsSurface` without pre-computed `BodyMesh`es),
//! closed-shell topology validator, and planar polygon ear-clipping triangulator
//! (used when reconstructing `DirectSolid` `BodyMesh`es from `IFCFACETEDBREP` / `IFCPOLYGONALFACESET`).

use mrarch_core::units::signed_area_2d;
use mrarch_core::{
    BodyMesh, EdgeKind, ElementCategory, ElementId, FacePolygon, FeatureEdge, NurbsSurfaceData,
    Vec2d, Vec3d,
};
use std::collections::BTreeMap;

/// Evaluates Cox-de Boor B-spline basis functions `N_{0..n-1, p}(t)` on `knots` (`len == n + p + 1`).
fn cox_de_boor_basis(n: usize, degree: usize, knots: &[f64], t_raw: f64) -> Vec<f64> {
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
            let denom1 = knots[i + d] - knots[i];
            let term1 = if denom1.abs() > 1e-12 {
                ((t - knots[i]) / denom1) * b[i]
            } else {
                0.0
            };
            let term2 = if i + 1 < n {
                let denom2 = knots[i + d + 1] - knots[i + 1];
                if denom2.abs() > 1e-12 {
                    ((knots[i + d + 1] - t) / denom2) * b[i + 1]
                } else {
                    0.0
                }
            } else {
                0.0
            };
            next[i] = term1 + term2;
        }
        b = next;
    }
    b
}

/// Evaluates a rational tensor-product `NurbsSurfaceData` at `(u, v)`.
pub fn eval_nurbs_surface_point(surface: &NurbsSurfaceData, u: f64, v: f64) -> Vec3d {
    let nu = surface.control_grid.len();
    let nv = surface.control_grid.first().map_or(0, Vec::len);
    let bu = cox_de_boor_basis(nu, surface.degree_u, &surface.knots_u, u);
    let bv = cox_de_boor_basis(nv, surface.degree_v, &surface.knots_v, v);

    let mut weighted_sum = Vec3d::ZERO;
    let mut w_total = 0.0;
    for (i, &ui) in bu.iter().enumerate() {
        if ui.abs() <= 1e-15 {
            continue;
        }
        for (j, &vj) in bv.iter().enumerate() {
            if vj.abs() <= 1e-15 {
                continue;
            }
            let w = ui * vj * surface.weight_grid[i][j];
            weighted_sum += surface.control_grid[i][j] * w;
            w_total += w;
        }
    }

    if w_total.abs() > 1e-15 {
        weighted_sum / w_total
    } else {
        surface
            .control_grid
            .first()
            .and_then(|r| r.first())
            .copied()
            .unwrap_or(Vec3d::ZERO)
    }
}

fn eval_surface_normal_at(
    surface: &NurbsSurfaceData,
    u: f64,
    v: f64,
    u_min: f64,
    u_max: f64,
    v_min: f64,
    v_max: f64,
) -> Option<Vec3d> {
    let du_h = (u_max - u_min) * 1e-5;
    let dv_h = (v_max - v_min) * 1e-5;
    let try_at = |uu: f64, vv: f64| -> Option<Vec3d> {
        let u0 = (uu - du_h).max(u_min);
        let u1 = (uu + du_h).min(u_max);
        let v0 = (vv - dv_h).max(v_min);
        let v1 = (vv + dv_h).min(v_max);
        let du =
            eval_nurbs_surface_point(surface, u1, vv) - eval_nurbs_surface_point(surface, u0, vv);
        let dv =
            eval_nurbs_surface_point(surface, uu, v1) - eval_nurbs_surface_point(surface, uu, v0);
        du.cross(dv).try_normalize()
    };

    if let Some(n) = try_at(u, v) {
        return Some(n);
    }
    // Nudge inward from collapsed poles or degenerate boundary corners
    let u_nudge = if (u - u_min).abs() <= du_h * 2.0 {
        u + (u_max - u_min) * 1e-3
    } else if (u_max - u).abs() <= du_h * 2.0 {
        u - (u_max - u_min) * 1e-3
    } else {
        u
    };
    let v_nudge = if (v - v_min).abs() <= dv_h * 2.0 {
        v + (v_max - v_min) * 1e-3
    } else if (v_max - v).abs() <= dv_h * 2.0 {
        v - (v_max - v_min) * 1e-3
    } else {
        v
    };
    try_at(u, v_nudge)
        .or_else(|| try_at(u_nudge, v))
        .or_else(|| try_at(u_nudge, v_nudge))
}

/// Tessellates a `NurbsSurfaceData` into a `BodyMesh` matching `mrarch-kernel`'s
/// `[0, +thickness]` soffit-origin convention and skipping closed periodic seams.
pub fn tessellate_nurbs_surface(
    element_id: ElementId,
    name: &str,
    surface: &NurbsSurfaceData,
) -> Option<BodyMesh> {
    if !surface.is_valid_shape() || !surface.thickness_mm.is_finite() || surface.thickness_mm < 0.0
    {
        return None;
    }
    let nu = surface.control_grid.len();
    let nv = surface.control_grid[0].len();
    let u_min = surface.knots_u[surface.degree_u];
    let u_max = surface.knots_u[nu];
    let v_min = surface.knots_v[surface.degree_v];
    let v_max = surface.knots_v[nv];
    if u_max <= u_min || v_max <= v_min {
        return None;
    }

    let steps_u = (nu * 4).clamp(12, 32);
    let steps_v = (nv * 4).clamp(8, 24);
    let cols = steps_v + 1;

    let mut mid_pts = Vec::with_capacity((steps_u + 1) * cols);
    let mut grid_normals = Vec::with_capacity((steps_u + 1) * cols);
    for iu in 0..=steps_u {
        let u = u_min + (u_max - u_min) * (iu as f64 / steps_u as f64);
        for iv in 0..=steps_v {
            let v = v_min + (v_max - v_min) * (iv as f64 / steps_v as f64);
            mid_pts.push(eval_nurbs_surface_point(surface, u, v));
            grid_normals.push(eval_surface_normal_at(
                surface, u, v, u_min, u_max, v_min, v_max,
            ));
        }
    }

    let idx = |iu: usize, iv: usize| -> usize { iu * cols + iv };

    let mut resolved_normals = vec![Vec3d::Z; mid_pts.len()];
    for iu in 0..=steps_u {
        for iv in 0..=steps_v {
            let k = idx(iu, iv);
            if let Some(n) = grid_normals[k] {
                resolved_normals[k] = n;
            } else {
                let p_u0 = mid_pts[idx(iu.saturating_sub(1), iv)];
                let p_u1 = mid_pts[idx((iu + 1).min(steps_u), iv)];
                let p_v0 = mid_pts[idx(iu, iv.saturating_sub(1))];
                let p_v1 = mid_pts[idx(iu, (iv + 1).min(steps_v))];
                let fallback = (p_u1 - p_u0).cross(p_v1 - p_v0).normalize_or_zero();
                resolved_normals[k] = if fallback == Vec3d::ZERO {
                    Vec3d::Z
                } else {
                    fallback
                };
            }
        }
    }

    let seam_joined_u =
        (0..=steps_v).all(|iv| mid_pts[idx(0, iv)].distance(mid_pts[idx(steps_u, iv)]) < 1e-4);
    let seam_joined_v =
        (0..=steps_u).all(|iu| mid_pts[idx(iu, 0)].distance(mid_pts[idx(iu, steps_v)]) < 1e-4);

    if seam_joined_u {
        for iv in 0..=steps_v {
            let k0 = idx(0, iv);
            let k1 = idx(steps_u, iv);
            mid_pts[k1] = mid_pts[k0];
            if resolved_normals[k0].dot(resolved_normals[k1]) > 0.999 {
                let avg = (resolved_normals[k0] + resolved_normals[k1]).normalize_or_zero();
                if avg != Vec3d::ZERO {
                    resolved_normals[k0] = avg;
                    resolved_normals[k1] = avg;
                }
            }
        }
    }
    if seam_joined_v {
        for iu in 0..=steps_u {
            let k0 = idx(iu, 0);
            let k1 = idx(iu, steps_v);
            mid_pts[k1] = mid_pts[k0];
            if resolved_normals[k0].dot(resolved_normals[k1]) > 0.999 {
                let avg = (resolved_normals[k0] + resolved_normals[k1]).normalize_or_zero();
                if avg != Vec3d::ZERO {
                    resolved_normals[k0] = avg;
                    resolved_normals[k1] = avg;
                }
            }
        }
    }

    let mut vertices = Vec::new();
    let mut normals = Vec::new();
    let mut triangles = Vec::new();
    let thick = surface.thickness_mm;

    if thick > 1e-3 {
        // Match `mrarch-kernel`: design surface is the soffit (`+0`), top skin is `+thick * n`.
        let top_count = mid_pts.len();
        for k in 0..top_count {
            vertices.push(mid_pts[k] + resolved_normals[k] * thick);
            normals.push(resolved_normals[k]);
        }
        for k in 0..top_count {
            vertices.push(mid_pts[k]);
            normals.push(-resolved_normals[k]);
        }
        let bot_base = top_count as u32;

        let mut push_non_degenerate_tri = |i0: u32, i1: u32, i2: u32| {
            let p0 = vertices[i0 as usize];
            let p1 = vertices[i1 as usize];
            let p2 = vertices[i2 as usize];
            if (p1 - p0).cross(p2 - p0).length_squared() > 1e-12 {
                triangles.push([i0, i1, i2]);
            }
        };

        for iu in 0..steps_u {
            for iv in 0..steps_v {
                let a = idx(iu, iv) as u32;
                let b = idx(iu + 1, iv) as u32;
                let c = idx(iu + 1, iv + 1) as u32;
                let d = idx(iu, iv + 1) as u32;
                // Top shell (+n outward)
                push_non_degenerate_tri(a, b, c);
                push_non_degenerate_tri(a, c, d);
                // Bottom soffit shell (-n outward)
                push_non_degenerate_tri(bot_base + a, bot_base + c, bot_base + b);
                push_non_degenerate_tri(bot_base + a, bot_base + d, bot_base + c);
            }
        }

        // Stitch only genuinely open perimeter borders (never closed periodic seams!)
        let mut stitch_quad = |t0: u32, t1: u32| {
            let b0 = bot_base + t0;
            let b1 = bot_base + t1;
            push_non_degenerate_tri(t0, b0, b1);
            push_non_degenerate_tri(t0, b1, t1);
        };
        if !seam_joined_v {
            for iu in 0..steps_u {
                stitch_quad(idx(iu, 0) as u32, idx(iu + 1, 0) as u32);
                stitch_quad(idx(iu + 1, steps_v) as u32, idx(iu, steps_v) as u32);
            }
        }
        if !seam_joined_u {
            for iv in 0..steps_v {
                stitch_quad(idx(steps_u, iv) as u32, idx(steps_u, iv + 1) as u32);
                stitch_quad(idx(0, iv + 1) as u32, idx(0, iv) as u32);
            }
        }

        Some(BodyMesh {
            name: name.to_string(),
            element_id,
            category: ElementCategory::NurbsSurface,
            color_rgba: [226, 220, 208, 255],
            vertices,
            normals,
            triangles,
            faces: Vec::new(),
            edges: Vec::new(),
            is_closed_solid: true,
        })
    } else {
        vertices = mid_pts;
        normals = resolved_normals;
        for iu in 0..steps_u {
            for iv in 0..steps_v {
                let a = idx(iu, iv) as u32;
                let b = idx(iu + 1, iv) as u32;
                let c = idx(iu + 1, iv + 1) as u32;
                let d = idx(iu, iv + 1) as u32;
                if (vertices[b as usize] - vertices[a as usize])
                    .cross(vertices[c as usize] - vertices[a as usize])
                    .length_squared()
                    > 1e-12
                {
                    triangles.push([a, b, c]);
                }
                if (vertices[c as usize] - vertices[a as usize])
                    .cross(vertices[d as usize] - vertices[a as usize])
                    .length_squared()
                    > 1e-12
                {
                    triangles.push([a, c, d]);
                }
            }
        }
        Some(BodyMesh {
            name: name.to_string(),
            element_id,
            category: ElementCategory::NurbsSurface,
            color_rgba: [226, 220, 208, 255],
            vertices,
            normals,
            triangles,
            faces: Vec::new(),
            edges: Vec::new(),
            is_closed_solid: false,
        })
    }
}

/// Checks whether a set of oriented polygon loops (outer faces plus opposite-wound inner void loops)
/// forms a consistently oriented, watertight 2-manifold closed shell.
pub fn is_shell_topologically_closed(
    outer_face_count: usize,
    oriented_loops: &[Vec<usize>],
) -> bool {
    if outer_face_count < 4 || oriented_loops.len() < 4 {
        return false;
    }
    let mut directed_edges: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for ring in oriented_loops {
        if ring.len() < 3 {
            return false;
        }
        for i in 0..ring.len() {
            let u = ring[i];
            let v = ring[(i + 1) % ring.len()];
            if u == v {
                return false;
            }
            *directed_edges.entry((u, v)).or_insert(0) += 1;
        }
    }
    !directed_edges.is_empty()
        && directed_edges
            .iter()
            .all(|(&(u, v), &cnt)| cnt == 1 && directed_edges.get(&(v, u)).copied() == Some(1))
}

/// Computes unit Newell polygon normal for a 3D vertex ring.
pub fn polygon_normal_3d(pts: &[Vec3d]) -> Vec3d {
    polygon_newell_unnormalized(pts).normalize_or_zero()
}

/// Computes unnormalized Newell area vector (`|v| == 2 * area`).
pub fn polygon_newell_unnormalized(pts: &[Vec3d]) -> Vec3d {
    if pts.len() < 3 {
        return Vec3d::ZERO;
    }
    let o = pts[0];
    let mut sum = Vec3d::ZERO;
    for i in 0..pts.len() {
        let a = pts[i] - o;
        let b = pts[(i + 1) % pts.len()] - o;
        sum += a.cross(b);
    }
    sum
}

fn point_in_tri_2d(p: Vec2d, a: Vec2d, b: Vec2d, c: Vec2d) -> bool {
    let c1 = (b - a).perp_dot(p - a);
    let c2 = (c - b).perp_dot(p - b);
    let c3 = (a - c).perp_dot(p - c);
    c1 >= -1e-9 && c2 >= -1e-9 && c3 >= -1e-9
}

/// Ear-clipping 2D polygon triangulator supporting optional inner hole loops via bridge edges.
fn ear_clip_2d(outer_in: &[Vec2d], holes_in: &[Vec<Vec2d>]) -> Vec<[usize; 3]> {
    if outer_in.len() < 3 {
        return Vec::new();
    }
    // Build combined vertex table (`outer` followed by each `hole`)
    let mut all_pts: Vec<Vec2d> = outer_in.to_vec();
    let mut ring: Vec<usize> = (0..outer_in.len()).collect();
    if signed_area_2d(outer_in) < 0.0 {
        ring.reverse();
    }

    // Splice holes sorted by rightmost X coordinate
    let mut hole_records: Vec<(f64, usize, Vec<usize>)> = Vec::new();
    for hole in holes_in {
        if hole.len() < 3 {
            continue;
        }
        let base = all_pts.len();
        all_pts.extend_from_slice(hole);
        let mut h_idx: Vec<usize> = (base..base + hole.len()).collect();
        if signed_area_2d(hole) > 0.0 {
            h_idx.reverse(); // holes must be CW
        }
        let mut best_pos = 0;
        let mut max_x = f64::NEG_INFINITY;
        for (pos, &vi) in h_idx.iter().enumerate() {
            if all_pts[vi].x > max_x {
                max_x = all_pts[vi].x;
                best_pos = pos;
            }
        }
        hole_records.push((max_x, best_pos, h_idx));
    }
    hole_records.sort_by(|a, b| b.0.total_cmp(&a.0));

    for (_, best_pos, h_idx) in hole_records {
        let hx = all_pts[h_idx[best_pos]];
        // Pick nearest outer ring vertex to the right (or closest overall fallback)
        let mut bridge_ring_pos = 0;
        let mut best_dist = f64::INFINITY;
        for (rp, &vi) in ring.iter().enumerate() {
            let p = all_pts[vi];
            let d = p.distance(hx) + if p.x >= hx.x - 1e-6 { 0.0 } else { 1e9 };
            if d < best_dist {
                best_dist = d;
                bridge_ring_pos = rp;
            }
        }
        let outer_bridge_vi = ring[bridge_ring_pos];
        let mut spliced = Vec::with_capacity(ring.len() + h_idx.len() + 2);
        spliced.extend_from_slice(&ring[..=bridge_ring_pos]);
        for k in 0..h_idx.len() {
            spliced.push(h_idx[(best_pos + k) % h_idx.len()]);
        }
        spliced.push(h_idx[best_pos]);
        spliced.push(outer_bridge_vi);
        spliced.extend_from_slice(&ring[bridge_ring_pos + 1..]);
        ring = spliced;
    }

    let mut tris = Vec::with_capacity(ring.len().saturating_sub(2));
    let mut guard = ring.len() * ring.len() + 16;
    while ring.len() > 3 && guard > 0 {
        guard -= 1;
        let m = ring.len();
        let mut clipped = false;
        for i in 0..m {
            let prev = ring[(i + m - 1) % m];
            let curr = ring[i];
            let next = ring[(i + 1) % m];
            let a = all_pts[prev];
            let b = all_pts[curr];
            let c = all_pts[next];
            if (b - a).perp_dot(c - a) <= 1e-9 {
                continue;
            }
            let any_inside = ring.iter().any(|&other| {
                other != prev
                    && other != curr
                    && other != next
                    && all_pts[other].distance(a) > 1e-7
                    && all_pts[other].distance(b) > 1e-7
                    && all_pts[other].distance(c) > 1e-7
                    && point_in_tri_2d(all_pts[other], a, b, c)
            });
            if !any_inside {
                tris.push([prev, curr, next]);
                ring.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Fallback fan for near-collinear degenerate faces
            for i in 1..(ring.len() - 1) {
                tris.push([ring[0], ring[i], ring[i + 1]]);
            }
            return tris;
        }
    }
    if ring.len() == 3 {
        tris.push([ring[0], ring[1], ring[2]]);
    }
    tris
}

/// Builds a complete `BodyMesh` (with triangulated vertex/normal buffers and classified
/// `FeatureEdge`s) from world-space `FacePolygon` loops.
pub fn build_body_mesh_from_faces(
    element_id: ElementId,
    name: String,
    category: ElementCategory,
    faces: Vec<FacePolygon>,
    claimed_closed: bool,
) -> BodyMesh {
    let mut vertices = Vec::new();
    let mut normals = Vec::new();
    let mut triangles = Vec::new();
    let key_pt = |p: Vec3d| -> [i64; 3] {
        [
            (p.x * 1_000.0).round() as i64,
            (p.y * 1_000.0).round() as i64,
            (p.z * 1_000.0).round() as i64,
        ]
    };
    let mut edge_map: BTreeMap<([i64; 3], [i64; 3]), FeatureEdge> = BTreeMap::new();
    let mut vert_weld: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut next_weld_id = 1usize;
    let mut weld_pt = |p: Vec3d| -> usize {
        let k = key_pt(p);
        *vert_weld.entry(k).or_insert_with(|| {
            let id = next_weld_id;
            next_weld_id += 1;
            id
        })
    };
    let mut valid_outer_faces = 0usize;
    let mut topology_loops: Vec<Vec<usize>> = Vec::new();

    for face in &faces {
        if face.internal_contact || face.outer_loop.len() < 3 {
            continue;
        }
        let n = if face.normal.length_squared() > 1e-9 {
            face.normal.normalize()
        } else {
            let computed = polygon_normal_3d(&face.outer_loop);
            if computed == Vec3d::ZERO {
                continue;
            }
            computed
        };

        let mut outer_welded: Vec<usize> = face.outer_loop.iter().map(|&p| weld_pt(p)).collect();
        outer_welded.dedup();
        while outer_welded.len() >= 2 && outer_welded.first() == outer_welded.last() {
            outer_welded.pop();
        }
        if outer_welded.len() >= 3 {
            valid_outer_faces += 1;
            topology_loops.push(outer_welded);
        }

        let origin = face.outer_loop[0];
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);

        let base = vertices.len() as u32;
        let mut outer_2d = Vec::with_capacity(face.outer_loop.len());
        for &p in &face.outer_loop {
            vertices.push(p);
            normals.push(n);
            let d = p - origin;
            outer_2d.push(Vec2d::new(d.dot(u), d.dot(v)));
        }

        let mut holes_2d = Vec::with_capacity(face.holes.len());
        for hole in &face.holes {
            let mut h_welded: Vec<usize> = hole.iter().map(|&p| weld_pt(p)).collect();
            h_welded.dedup();
            while h_welded.len() >= 2 && h_welded.first() == h_welded.last() {
                h_welded.pop();
            }
            if h_welded.len() >= 3 {
                let hole_n = polygon_normal_3d(hole);
                if hole_n.dot(n) > 0.0 {
                    h_welded.reverse();
                }
                topology_loops.push(h_welded);
            }

            let mut h2 = Vec::with_capacity(hole.len());
            for &p in hole {
                vertices.push(p);
                normals.push(n);
                let d = p - origin;
                h2.push(Vec2d::new(d.dot(u), d.dot(v)));
            }
            holes_2d.push(h2);
        }

        for [i0, i1, i2] in ear_clip_2d(&outer_2d, &holes_2d) {
            let (a, b, c) = (base + i0 as u32, base + i1 as u32, base + i2 as u32);
            let pa = vertices[a as usize];
            let orient = (vertices[b as usize] - pa)
                .cross(vertices[c as usize] - pa)
                .dot(n);
            if orient >= 0.0 {
                triangles.push([a, b, c]);
            } else {
                triangles.push([a, c, b]);
            }
        }

        for ring in std::iter::once(&face.outer_loop).chain(face.holes.iter()) {
            for k in 0..ring.len() {
                let pa = ring[k];
                let pb = ring[(k + 1) % ring.len()];
                if pa.distance(pb) < 1e-6 {
                    continue;
                }
                let ka = key_pt(pa);
                let kb = key_pt(pb);
                let key = (ka.min(kb), ka.max(kb));
                let entry = edge_map.entry(key).or_insert(FeatureEdge {
                    a: pa,
                    b: pb,
                    kind: EdgeKind::Boundary,
                    normal_a: None,
                    normal_b: None,
                });
                if entry.normal_a.is_none() {
                    entry.normal_a = Some(n);
                } else {
                    entry.normal_b = Some(n);
                    entry.kind = EdgeKind::SharpCrease;
                }
            }
        }
    }

    let edges = edge_map
        .into_values()
        .filter(|e| {
            !matches!(
                (e.normal_a, e.normal_b),
                (Some(na), Some(nb)) if na.dot(nb) > 1.0 - 1e-8
            )
        })
        .collect();

    let is_closed_solid =
        claimed_closed && is_shell_topologically_closed(valid_outer_faces, &topology_loops);

    BodyMesh {
        name,
        element_id,
        category,
        color_rgba: [215, 210, 200, 255],
        vertices,
        normals,
        triangles,
        faces,
        edges,
        is_closed_solid,
    }
}
