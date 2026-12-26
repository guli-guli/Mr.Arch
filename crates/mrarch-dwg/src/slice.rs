use super::*;
use std::collections::{BTreeMap, BTreeSet};
const EPS: f64 = 1e-5;
type Segment = (Vec2d, Vec2d);
type Key = (i64, i64);

fn layer(category: ElementCategory, class: LineClass) -> &'static str {
    match category {
        ElementCategory::Wall | ElementCategory::DirectSolid if class == LineClass::Cut => {
            "A-WALL-CUT"
        }
        ElementCategory::Slab => "A-SLAB",
        ElementCategory::Column => "A-COLS",
        ElementCategory::Roof | ElementCategory::NurbsSurface => "A-ROOF",
        ElementCategory::Stair => "A-STAIR",
        ElementCategory::Glazing => "A-OPEN-WIND",
        ElementCategory::DoorLeaf => "A-OPEN-DOOR",
        _ => "A-WALL-PROJ",
    }
}
type Tri = [Vec3d; 3];
fn intersection(t: Tri, cut: &mut Vec<Segment>, flat: &mut Vec<Segment>) {
    let mut points = vec![];
    let coplanar = t.iter().all(|p| p.z.abs() <= EPS);
    for i in 0..3 {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        if coplanar {
            flat.push((a.truncate(), b.truncate()));
            continue;
        }
        if a.z.abs() <= EPS {
            points.push(a.truncate())
        }
        if (a.z > EPS && b.z < -EPS) || (b.z > EPS && a.z < -EPS) {
            points.push(a.lerp(b, a.z / (a.z - b.z)).truncate())
        }
    }
    if points.len() == 2 && points[0].distance(points[1]) > EPS {
        cut.push((points[0], points[1]))
    }
}
/// Interval where an affine function is nonnegative.
fn clip(range: &mut (f64, f64), a: f64, b: f64) -> bool {
    if a < 0. && b < 0. {
        return false;
    }
    if a < 0. {
        range.0 = range.0.max(a / (a - b))
    }
    if b < 0. {
        range.1 = range.1.min(a / (a - b))
    }
    range.1 > range.0
}
fn subtract(ranges: &mut Vec<(f64, f64)>, (s, t): (f64, f64)) {
    let mut result = vec![];
    for &(a, b) in ranges.iter() {
        if a < s {
            result.push((a, b.min(s)))
        }
        if b > t {
            result.push((a.max(t), b))
        }
    }
    *ranges = result
}
/// Clip the projected edge against every foreground triangle in screen XY
/// and in depth. A plane crossing is an interval boundary, never a midpoint guess.
fn visible(a: Vec3d, b: Vec3d, triangles: &[Tri], floor: f64) -> Vec<Segment> {
    let mut span = (0., 1.);
    if a.truncate().distance(b.truncate()) < EPS
        || !clip(&mut span, -a.z, -b.z)
        || !clip(&mut span, a.z - floor, b.z - floor)
    {
        return vec![];
    }
    let mut parts = vec![span];
    let lo = a.min(b);
    let hi = a.max(b);
    for &[p, q, r] in triangles {
        if parts.is_empty() {
            break;
        }
        let max = p.max(q).max(r);
        let min = p.min(q).min(r);
        if max.x < lo.x
            || max.y < lo.y
            || min.x > hi.x
            || min.y > hi.y
            || max.z <= lo.z + EPS
            || min.z > EPS
        {
            continue;
        }
        let n = (q - p).cross(r - p);
        if n.z.abs() < EPS * EPS {
            continue;
        }
        let mut hidden = span;
        let inside = [(p, q), (q, r), (r, p)].into_iter().all(|(s, t)| {
            let d = (t - s).truncate().perp() * n.z.signum();
            clip(
                &mut hidden,
                (a - s).truncate().dot(d) + 1e-8,
                (b - s).truncate().dot(d) + 1e-8,
            )
        });
        let da = (p - a).dot(n) / n.z;
        let db = (p - b).dot(n) / n.z;
        if inside
            && clip(&mut hidden, da - EPS, db - EPS)
            && clip(&mut hidden, -a.z - da + EPS, -b.z - db + EPS)
        {
            subtract(&mut parts, hidden)
        }
    }
    parts
        .into_iter()
        .map(|(s, t)| (a.lerp(b, s).truncate(), a.lerp(b, t).truncate()))
        .collect()
}

#[derive(Default)]
struct Weld {
    points: Vec<Vec2d>,
    buckets: BTreeMap<Key, Vec<usize>>,
}
impl Weld {
    fn id(&mut self, p: Vec2d) -> usize {
        let x = (p.x / EPS).floor() as i64;
        let y = (p.y / EPS).floor() as i64;
        for i in x.saturating_sub(1)..=x.saturating_add(1) {
            for j in y.saturating_sub(1)..=y.saturating_add(1) {
                for &id in self.buckets.get(&(i, j)).into_iter().flatten() {
                    if self.points[id].distance(p) <= EPS {
                        return id;
                    }
                }
            }
        }
        let id = self.points.len();
        self.points.push(p);
        self.buckets.entry((x, y)).or_default().push(id);
        id
    }
}
fn simplify(pts: &mut Vec<Vec2d>, closed: bool) {
    let mut i = if closed { 0 } else { 1 };
    while pts.len() > 2 && i < pts.len() - usize::from(!closed) {
        let n = pts.len();
        let u = pts[i] - pts[(i + n - 1) % n];
        let v = pts[(i + 1) % n] - pts[i];
        if u.dot(v) >= 0. && u.perp_dot(v).abs() < EPS * (u + v).length() {
            pts.remove(i);
        } else {
            i += 1
        }
    }
}
pub(super) fn stitch(lines: Vec<Segment>, flat: Vec<Segment>) -> Vec<(Vec<Vec2d>, bool)> {
    let mut w = Weld::default();
    let mut edges = BTreeSet::new();
    for (is_flat, segments) in [(true, flat), (false, lines)] {
        for (a, b) in segments {
            if !a.is_finite() || !b.is_finite() {
                continue;
            }
            let (i, j) = (w.id(a), w.id(b));
            if i == j {
                continue;
            }
            let key = (i.min(j), i.max(j));
            // Coplanar triangulation diagonals occur twice. On-plane sides of
            // transverse faces own their interval once regardless of multiplicity.
            if !is_flat || !edges.remove(&key) {
                edges.insert(key);
            }
        }
    }
    let mut adj = vec![BTreeSet::new(); w.points.len()];
    for (i, j) in edges {
        adj[i].insert(j);
        adj[j].insert(i);
    }
    let mut result = vec![];
    for endpoints in [true, false] {
        for start in 0..adj.len() {
            if endpoints && adj[start].len() == 2 {
                continue;
            }
            while !adj[start].is_empty() {
                let mut points = vec![w.points[start]];
                let mut cur = start;
                while let Some(next) = adj[cur].pop_first() {
                    adj[next].remove(&cur);
                    cur = next;
                    if cur == start {
                        break;
                    }
                    points.push(w.points[cur]);
                    if adj[cur].len() != 1 {
                        break;
                    }
                }
                simplify(&mut points, cur == start);
                result.push((points, cur == start));
            }
        }
    }
    result
}
pub(super) fn remove_coincident((a, b): Segment, seen: &[Segment]) -> Vec<Segment> {
    let len = a.distance(b);
    if len <= EPS {
        return vec![];
    }
    let d = (b - a) / len;
    let mut ranges = vec![(0., len)];
    for &(p, q) in seen {
        if (p - a).perp_dot(d).abs() > EPS || (q - a).perp_dot(d).abs() > EPS {
            continue;
        }
        let (s, t) = ((p - a).dot(d), (q - a).dot(d));
        if s.min(t) < len && s.max(t) > 0. {
            subtract(&mut ranges, (s.min(t), s.max(t)));
        }
    }
    ranges
        .into_iter()
        .map(|(s, t)| (a + d * s, a + d * t))
        .collect()
}

/// A section exposes solid material even where no original triangle lies
/// on the cutting plane. Use parity per body to retain courtyard holes.
fn outside_caps((a, b): Segment, caps: &[Vec<Segment>]) -> Vec<Segment> {
    let length = a.distance(b);
    if length <= EPS {
        return vec![];
    }
    let d = (b - a) / length;
    let mut remaining = vec![(0., length)];
    for cap in caps {
        let mut crossings = vec![];
        for &(p, q) in cap {
            let (u, v) = (d.perp_dot(p - a), d.perp_dot(q - a));
            if (u > 0.) != (v > 0.) {
                crossings.push((p.lerp(q, u / (u - v)) - a).dot(d));
            }
        }
        crossings.sort_by(f64::total_cmp);
        for &[s, t] in crossings.as_chunks::<2>().0 {
            if s < length && t > 0. {
                subtract(&mut remaining, (s, t))
            }
        }
        if remaining.is_empty() {
            break;
        }
    }
    remaining
        .into_iter()
        .map(|(s, t)| (a + d * s, a + d * t))
        .collect()
}

// Smooth surfaces have no feature edge at a view-dependent silhouette.
// Find front/back transitions on the indexed skins before hidden-line clipping.
fn surface_silhouettes(m: &BodyMesh, n: Vec3d) -> Vec<FeatureEdge> {
    let mut edges = vec![];
    if m.category != ElementCategory::NurbsSurface {
        return edges;
    }
    let mut adjacent = BTreeMap::new();
    for &[i, j, k] in &m.triangles {
        let [Some(&a), Some(&b), Some(&c)] = [i, j, k].map(|q| m.vertices.get(q as usize)) else {
            continue;
        };
        let front = (b - a).cross(c - a).dot(n) > 0.;
        for (x, y) in [(i, j), (j, k), (k, i)] {
            if let Some(other) = adjacent.insert((x.min(y), x.max(y)), front) {
                if front != other {
                    edges.push(FeatureEdge {
                        a: m.vertices[x as usize],
                        b: m.vertices[y as usize],
                        kind: EdgeKind::Boundary,
                        normal_a: None,
                        normal_b: None,
                    });
                }
            }
        }
    }
    edges
}
pub(super) enum CutMode {
    Strokes,
    FillLoops,
}

pub(super) fn slice(
    doc: &Document,
    bodies: &[BodyMesh],
    plane: &Plane3d,
    plan: bool,
    mode: CutMode,
) -> PlanDrawing2D {
    let n = plane.normal.try_normalize().unwrap_or(Vec3d::Z);
    let story = doc
        .stories
        .values()
        .filter(|s| plan && s.elevation_mm <= plane.origin.z)
        .max_by(|a, b| a.elevation_mm.total_cmp(&b.elevation_mm));
    let u = if plan {
        Vec3d::X
    } else {
        Vec3d::Z.cross(n).try_normalize().unwrap_or(Vec3d::X)
    };
    let v = n.cross(u);
    let view = |p: Vec3d| Vec3d::new(p.dot(u), p.dot(v), (p - plane.origin).dot(n));
    let mut drawing = PlanDrawing2D::default();
    let mut triangles = vec![];
    let mut seen = vec![];
    let mut bounds = vec![];
    let mut projected = vec![];
    let mut caps = vec![];
    for m in bodies {
        if m.category == ElementCategory::Room {
            continue;
        }
        // Keep the active floor slab down to its own soffit, while clipping
        // walls, stairs and other projections at the finished floor.
        let floor = story.map_or(f64::NEG_INFINITY, |s| {
            let offset = match doc.elements.get(&m.element_id) {
                Some(BimElement::Slab {
                    story_id,
                    offset_mm,
                    thickness_mm,
                    ..
                }) if *story_id == s.id => (offset_mm - thickness_mm).min(0.),
                _ => 0.,
            };
            s.elevation_mm + offset - plane.origin.z
        });
        if plan
            && m.category != ElementCategory::Slab
            && floor < -EPS
            && m.vertices
                .iter()
                .all(|p| p.z - plane.origin.z <= floor + EPS)
        {
            continue;
        }
        let mut cut = vec![];
        let mut flat = vec![];
        let mut contacts = vec![];
        for f in m.faces.iter().filter(|f| f.internal_contact) {
            let mut hits = vec![];
            for (a, b) in f.outer_loop.iter().zip(f.outer_loop.iter().cycle().skip(1)) {
                let (a, b) = (view(*a), view(*b));
                let hit = if a.z.abs() <= EPS {
                    a.truncate()
                } else if (a.z > EPS && b.z < -EPS) || (b.z > EPS && a.z < -EPS) {
                    a.lerp(b, a.z / (a.z - b.z)).truncate()
                } else {
                    continue;
                };
                if !hits.iter().any(|p: &Vec2d| p.distance(hit) <= EPS) {
                    hits.push(hit);
                }
            }
            // Split vertices can occur in either order along the contact.
            if let Some((a, b)) = hits
                .iter()
                .enumerate()
                .flat_map(|(i, &a)| hits[i + 1..].iter().map(move |&b| (a, b)))
                .max_by(|(a, b), (c, d)| a.distance_squared(*b).total_cmp(&c.distance_squared(*d)))
            {
                contacts.push((a, b));
            }
        }
        for &indices in &m.triangles {
            let [Some(a), Some(b), Some(c)] =
                indices.map(|i| m.vertices.get(i as usize).copied().map(view))
            else {
                continue;
            };
            let tri = [a, b, c];
            if tri.iter().all(|p| p.z > EPS) || tri.iter().all(|p| p.z < floor - EPS) {
                continue;
            }
            triangles.push(tri);
            intersection(tri, &mut cut, &mut flat);
        }
        if plan
            && matches!(
                m.category,
                ElementCategory::DoorLeaf | ElementCategory::Glazing
            )
            && !cut.is_empty()
            && doc.elements.contains_key(&m.element_id)
        {
            continue;
        }
        projected.push((m, floor));
        let mut lines = vec![];
        let mut cap = vec![];
        for (p, closed) in stitch(cut, flat) {
            for (&a, &b) in p
                .iter()
                .zip(p.iter().cycle().skip(1))
                .take(p.len() - usize::from(!closed))
            {
                if closed && m.is_closed_solid {
                    cap.push((a, b));
                }
                for seg in remove_coincident((a, b), &contacts) {
                    // Sheet fills need every exposed side, even along a flush
                    // slab/wall contact. Deduplicate their strokes after stitching.
                    if matches!(mode, CutMode::FillLoops) {
                        lines.push(seg);
                    } else {
                        lines.extend(remove_coincident(seg, &seen));
                    }
                }
            }
        }
        if !cap.is_empty() {
            caps.push(cap)
        }
        seen.extend(&lines);
        for (points, closed) in stitch(lines, vec![]) {
            bounds.extend(&points);
            drawing.polylines.push(Polyline2D {
                points,
                closed,
                layer: layer(m.category, LineClass::Cut).into(),
                class: LineClass::Cut,
                element_id: m.element_id,
            });
        }
    }
    let mut centers = vec![];
    if plan {
        centers = symbols(&mut drawing, doc, plane.origin.z);
        // Opening symbols take precedence over coincident physical sills.
        seen.extend(drawing.lines.iter().map(|l| (l.a, l.b)));
    }
    for (m, floor) in projected {
        let mut segments = vec![];
        let outline = surface_silhouettes(m, n);
        for e in m.edges.iter().chain(&outline) {
            // Smooth skin edges are silhouette candidates only. The indexed
            // pass above already supplies the front/back transitions.
            if m.category == ElementCategory::NurbsSurface
                && e.kind == EdgeKind::SharpCrease
                && matches!((e.normal_a, e.normal_b), (Some(a), Some(b))
                    if a.dot(b) > 0.85 && (a.dot(n) > 0.) == (b.dot(n) > 0.))
            {
                continue;
            }
            if m.category == ElementCategory::Column && (e.b.z - e.a.z).abs() > EPS {
                if let (Some(a), Some(b)) = (e.normal_a, e.normal_b) {
                    let smooth = a.dot(b) > 0.94
                        || matches!(
                            doc.elements.get(&m.element_id),
                            Some(BimElement::Column { circular: true, .. })
                        );
                    if smooth && a.dot(n) * b.dot(n) > 0. {
                        continue;
                    }
                }
            }
            for s in visible(view(e.a), view(e.b), &triangles, floor) {
                for segment in outside_caps(s, &caps) {
                    let parts = remove_coincident(segment, &seen);
                    seen.extend(&parts);
                    segments.extend(parts);
                }
            }
        }
        for (points, closed) in stitch(segments, vec![]) {
            bounds.extend(&points);
            drawing.polylines.push(Polyline2D {
                points,
                closed,
                layer: layer(m.category, LineClass::Projection).into(),
                class: LineClass::Projection,
                element_id: m.element_id,
            });
        }
    }
    if plan {
        dimensions(&mut drawing, &centers, &bounds);
    }
    drawing
}

pub fn slice_horizontal_plan(doc: &Document, bodies: &[BodyMesh], cut_z_mm: f64) -> PlanDrawing2D {
    slice(
        doc,
        bodies,
        &Plane3d::horizontal_at(cut_z_mm),
        true,
        CutMode::Strokes,
    )
}
pub fn slice_vertical_section(
    doc: &Document,
    bodies: &[BodyMesh],
    plane: &Plane3d,
) -> PlanDrawing2D {
    slice(doc, bodies, plane, false, CutMode::Strokes)
}

/// Choose a point strictly inside the widest horizontal interval of a
/// vertex-free band. Even-odd pairing avoids the void of a U-shaped room.
fn room_anchor(boundary: &[Vec2d]) -> Option<Vec2d> {
    let mut ys: Vec<_> = boundary.iter().map(|p| p.y).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let mut best = None;
    let mut score = 0.;
    for band in ys.windows(2) {
        let y = (band[0] + band[1]) * 0.5;
        let mut xs: Vec<_> = boundary
            .iter()
            .zip(boundary.iter().cycle().skip(1))
            .filter(|(a, b)| (a.y > y) != (b.y > y))
            .map(|(a, b)| a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y))
            .collect();
        xs.sort_by(f64::total_cmp);
        for &[a, b] in xs.as_chunks::<2>().0 {
            let area = (b - a) * (band[1] - band[0]);
            if area > score {
                score = area;
                best = Some(Vec2d::new((a + b) * 0.5, y));
            }
        }
    }
    best
}

fn symbols(d: &mut PlanDrawing2D, doc: &Document, z: f64) -> Vec<Vec2d> {
    let mut centers = vec![];
    for e in doc.elements.values() {
        match e {
            BimElement::Opening {
                host_wall_id,
                opening_kind,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                swing_positive,
                ..
            } => {
                let Some(BimElement::Wall {
                    story_id,
                    start,
                    end,
                    justification,
                    base_offset_mm,
                    thickness_mm,
                    ..
                }) = doc.elements.get(host_wall_id)
                else {
                    continue;
                };
                let base = doc.story_elevation(*story_id) + base_offset_mm + sill_height_mm;
                if z < base - EPS || z > base + height_mm + EPS {
                    continue;
                }
                let u = (*end - *start).normalize_or_zero();
                let n = u.perp();
                let half = thickness_mm * 0.5;
                let shift = match justification {
                    WallJustification::Left => half,
                    WallJustification::Right => -half,
                    _ => 0.,
                };
                let a = *start + u * (offset_along_mm - width_mm * 0.5) + n * shift;
                let b = a + u * *width_mm;
                match opening_kind {
                    OpeningKind::Door => {
                        let angle = u.y.atan2(u.x).to_degrees();
                        let sign = if *swing_positive { 1. } else { -1. };
                        let start_deg =
                            (if *swing_positive { angle } else { angle - 90. }).rem_euclid(360.);
                        d.line(a, a + n * sign * *width_mm, "A-OPEN-DOOR");
                        d.arcs.push(Arc2D {
                            center: a,
                            radius: *width_mm,
                            start_deg,
                            end_deg: (start_deg + 90.).rem_euclid(360.),
                            layer: "A-OPEN-DOOR".into(),
                        });
                    }
                    OpeningKind::Window => {
                        for q in [-half, 0., half] {
                            d.line(a + n * q, b + n * q, "A-OPEN-WIND")
                        }
                    }
                    OpeningKind::Archway => {}
                }
            }
            BimElement::Room {
                name,
                story_id,
                boundary,
                ..
            } if !boundary.is_empty() => {
                let Some(story) = doc.stories.get(story_id) else {
                    continue;
                };
                if z >= story.elevation_mm && z < story.elevation_mm + story.height_mm {
                    let Some(p) = room_anchor(boundary) else {
                        continue;
                    };
                    d.text(
                        p,
                        format!("{name}  {:.2} m²", polygon_area_2d(boundary) * 1e-6),
                        220.,
                        0.,
                        "A-ANNO-ROOM",
                    )
                }
            }
            BimElement::Column {
                story_id,
                center,
                height_mm,
                ..
            } => {
                let base = doc.story_elevation(*story_id);
                if (base..=base + height_mm).contains(&z) {
                    centers.push(*center)
                }
            }
            _ => {}
        }
    }
    centers
}
fn dimensions(d: &mut PlanDrawing2D, centers: &[Vec2d], bounds: &[Vec2d]) {
    if bounds.is_empty() {
        return;
    }
    for (axis, side, angle) in [(Vec2d::X, Vec2d::Y, 0.), (Vec2d::Y, Vec2d::X, 90.)] {
        let extent = |u| {
            bounds
                .iter()
                .map(|p| p.dot(u))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), s| {
                    (a.min(s), b.max(s))
                })
        };
        let (lo, hi) = extent(axis);
        let (start, end) = extent(side);
        let mut marks: Vec<_> = centers.iter().map(|p| p.dot(axis)).collect();
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|a, b| (*a - *b).abs() < EPS);
        for (i, &s) in marks.iter().enumerate() {
            let center = axis * s + side * (end + 600.);
            d.line(
                axis * s + side * (start - 240.),
                center - side * 160.,
                "A-GRID",
            );
            d.circles.push(Circle2D {
                center,
                radius: 160.,
                layer: "A-GRID".into(),
            });
            let label = if angle == 0. {
                (i + 1).to_string()
            } else {
                format!("Y{}", i + 1)
            };
            d.text(center, label, 140., 0., "A-GRID");
        }
        marks.extend([lo, hi]);
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|a, b| (*a - *b).abs() < EPS);
        for s in &marks {
            let p = axis * *s + side * (start - 700.);
            d.line(p - side * 80., p + side * 360., "A-ANNO-DIMS");
            d.line(p - Vec2d::splat(60.), p + Vec2d::splat(60.), "A-ANNO-DIMS");
        }
        for ab in marks.windows(2) {
            let a = axis * ab[0] + side * (start - 700.);
            let b = axis * ab[1] + side * (start - 700.);
            d.line(a, b, "A-ANNO-DIMS");
            d.text(
                a.midpoint(b) + side * 100.,
                format!("{:.0}", ab[1] - ab[0]),
                140.,
                angle,
                "A-ANNO-DIMS",
            )
        }
    }
}
