//! Solve joins per active height band. Each band is a collection of disjoint
//! convex cells. Only differences between consecutive bands need horizontal caps.
use super::*;
type Cell = Vec<Vec2d>;

pub(super) fn clip(poly: &[Vec2d], o: Vec2d, n: Vec2d) -> Cell {
    let mut result = vec![];
    for (a, b) in pairs(poly) {
        let (s, t) = ((a - o).dot(n), (b - o).dot(n));
        if s >= -EPS {
            result.push(a)
        }
        if (s > EPS && t < -EPS) || (s < -EPS && t > EPS) {
            result.push(a.lerp(b, s / (s - t)))
        }
    }
    if polygon_area_2d(&result) < EPS {
        result.clear()
    }
    result
}
fn subtract(mut cells: Vec<Cell>, masks: &[Cell]) -> Vec<Cell> {
    for mask in masks {
        let mut next = vec![];
        for mut cell in cells {
            if pairs(mask).any(|(a, b)| cell.iter().all(|p| (b - a).perp_dot(*p - a) <= EPS)) {
                next.push(cell);
                continue;
            }
            for (a, b) in pairs(mask) {
                let n = (b - a).perp().normalize_or_zero();
                let outside = clip(&cell, a, -n);
                if !outside.is_empty() {
                    next.push(outside)
                }
                cell = clip(&cell, a, n);
                if cell.is_empty() {
                    break;
                }
            }
        }
        cells = next;
    }
    cells
}

struct Cut<'a> {
    el: &'a BimElement,
    lo: f64,
    hi: f64,
    sill: f64,
    head: f64,
}
struct Run<'a> {
    el: &'a BimElement,
    a: Vec2d,
    b: Vec2d,
    u: Vec2d,
    len: f64,
    q: [f64; 2],
    z: f64,
    top: f64,
    cuts: Vec<Cut<'a>>,
}
impl<'a> Run<'a> {
    fn new(doc: &'a Document, e: &'a BimElement) -> Option<Self> {
        let BimElement::Wall {
            start,
            end,
            thickness_mm: t,
            height_mm,
            story_id,
            base_offset_mm,
            justification,
            ..
        } = e
        else {
            return None;
        };
        // Justification denotes the side occupied relative to the authored line.
        let q = match justification {
            WallJustification::Left => [0., *t],
            WallJustification::Right => [-t, 0.],
            WallJustification::Center => [-t * 0.5, t * 0.5],
        };
        let z = doc.story_elevation(*story_id) + base_offset_mm;
        let len = start.distance(*end);
        let mut cuts = vec![];
        for el in doc.elements.values() {
            if let BimElement::Opening {
                host_wall_id,
                offset_along_mm,
                width_mm,
                sill_height_mm,
                height_mm: h,
                ..
            } = el
            {
                if *host_wall_id == e.id() {
                    let lo = (offset_along_mm - width_mm * 0.5).max(0.);
                    let hi = (offset_along_mm + width_mm * 0.5).min(len);
                    let sill = z + sill_height_mm;
                    let head = (sill + h).min(z + height_mm);
                    if hi > lo + EPS && head > sill + EPS {
                        cuts.push(Cut {
                            el,
                            lo,
                            hi,
                            sill,
                            head,
                        })
                    }
                }
            }
        }
        cuts.sort_by(|a, b| a.lo.total_cmp(&b.lo));
        Some(Self {
            el: e,
            a: *start,
            b: *end,
            u: (*end - *start).normalize_or_zero(),
            len,
            q,
            z,
            top: z + height_mm,
            cuts,
        })
    }
    fn point(&self, s: f64, q: f64) -> Vec2d {
        self.a + self.u * s + self.u.perp() * q
    }
    fn station(&self, p: Vec2d) -> f64 {
        (p - self.a).dot(self.u)
    }
    fn incident(&self, p: Vec2d) -> bool {
        (p - self.a).dot(self.u.perp()).abs() < EPS
            && (-EPS..=self.len + EPS).contains(&self.station(p))
    }
    fn filled(&self, p: Vec2d, z: f64) -> bool {
        self.z < z
            && z < self.top
            && !self
                .cuts
                .iter()
                .any(|c| c.sill < z && z < c.head && (c.lo..=c.hi).contains(&self.station(p)))
    }
    fn ends(&self, end: bool) -> [Vec2d; 2] {
        self.q
            .map(|q| self.point(if end { self.len } else { 0. }, q))
    }
    fn footprint(&self) -> Cell {
        let [a, b] = self.ends(false);
        let [c, d] = self.ends(true);
        vec![a, c, d, b]
    }
    fn cells(&self, walls: &[Run], z: f64) -> Vec<Cell> {
        if z <= self.z || z >= self.top {
            return vec![];
        }
        let mut ends = [self.ends(false), self.ends(true)];
        let mut masks = vec![];
        let mut butt_planes = vec![];
        for (i, p) in [self.a, self.b].into_iter().enumerate() {
            if !self.filled(p, z) {
                continue;
            }
            let dir = if i == 0 { self.u } else { -self.u };
            let mut incident: Vec<_> = walls
                .iter()
                .filter(|w| w.incident(p) && w.filled(p, z))
                .collect();
            // Through walls and opposing rays form the host. At a multi-way
            // junction, partition the union in a geometry-defined order.
            let ray = |w: &Run| if p.distance(w.b) < EPS { -w.u } else { w.u };
            let through = |w: &Run| p.distance(w.a) >= EPS && p.distance(w.b) >= EPS;
            if incident.len() > 2 {
                let directions: Vec<_> = incident.iter().map(|w| ray(w)).collect();
                let priority = |w: &Run| {
                    if through(w) {
                        0
                    } else if directions.iter().any(|d| d.dot(ray(w)) < -1. + 1e-12) {
                        1
                    } else {
                        2
                    }
                };
                incident.sort_by(|a, b| {
                    priority(a)
                        .cmp(&priority(b))
                        .then_with(|| ray(a).to_angle().total_cmp(&ray(b).to_angle()))
                        .then_with(|| b.len.total_cmp(&a.len))
                        .then_with(|| a.q[0].total_cmp(&b.q[0]))
                        .then_with(|| a.q[1].total_cmp(&b.q[1]))
                });
                for w in incident {
                    if w.el.id() == self.el.id() {
                        break;
                    }
                    masks.push(w.footprint());
                }
                continue;
            }
            if let Some(w) = incident.into_iter().find(|w| w.el.id() != self.el.id()) {
                let at_start = p.distance(w.a) < EPS;
                let at_end = p.distance(w.b) < EPS;
                let outgoing = if at_end { -w.u } else { w.u };
                let cross = dir.perp_dot(outgoing);
                if cross.abs() < EPS {
                    continue;
                }
                let hit = |origin: Vec2d, q: f64| {
                    origin + dir * ((w.point(0., q) - origin).perp_dot(outgoing) / cross)
                };
                if at_start || at_end {
                    // Pair opposite sides in the two outgoing frames. Test both
                    // wings symmetrically, so both walls choose the same fallback.
                    let mut q = w.q;
                    if (i == 0) == at_start {
                        q.reverse()
                    }
                    let points = [hit(ends[i][0], q[0]), hit(ends[i][1], q[1])];
                    // Measure the limit from the offset centerline intersection.
                    let center = points[0].midpoint(points[1]);
                    let scale = (self.q[1] - self.q[0]).max(w.q[1] - w.q[0]) * 0.5;
                    let fits = points.iter().all(|r| {
                        let v = *r - p;
                        r.distance(center) <= 2.5 * scale
                            && v.length() <= 5. * scale
                            && v.dot(dir) < self.len * 0.5 - EPS
                            && v.dot(outgoing) < w.len * 0.5 - EPS
                    });
                    if fits {
                        ends[i] = points;
                    } else if dir.to_angle().total_cmp(&outgoing.to_angle()).is_gt() {
                        // Clip the branch against the near supporting plane even
                        // if its far end extends beyond the host.
                        if dir.dot(outgoing) > EPS {
                            let side = dir.dot(w.u.perp()).signum();
                            let q = w.q[usize::from(side > 0.)];
                            butt_planes.push((w.point(0., q), w.u.perp() * side));
                        } else {
                            masks.push(w.footprint());
                        }
                    }
                } else {
                    let q = w.q[usize::from(dir.dot(w.u.perp()) > 0.)];
                    let pts = ends[i].map(|a| hit(a, q));
                    if pts.iter().all(|a| {
                        (*a - p).dot(dir).abs() < self.len * 0.5
                            && (0.0..=w.len).contains(&w.station(*a))
                    }) {
                        ends[i] = pts;
                    } else {
                        masks.push(w.footprint());
                    }
                }
            }
        }
        let [[a, b], [c, d]] = ends;
        let mut footprint = vec![a, c, d, b];
        for (o, n) in butt_planes {
            footprint = clip(&footprint, o, n);
        }
        if footprint.is_empty() {
            return vec![];
        }
        let mut cells = subtract(vec![footprint], &masks);
        for cut in self.cuts.iter().filter(|c| z > c.sill && z < c.head) {
            cells = cells
                .into_iter()
                .flat_map(|p| {
                    [
                        clip(&p, self.point(cut.lo, 0.), -self.u),
                        clip(&p, self.point(cut.hi, 0.), self.u),
                    ]
                })
                .filter(|p| !p.is_empty())
                .collect();
        }
        cells
    }
}

struct Corner {
    point: Vec2d,
    z: f64,
    top: f64,
    owner: ElementId,
    normal: Vec3d,
}
fn vertical(
    m: &mut BodyMesh,
    cells: &[Vec<Cell>],
    walls: &[Run],
    z: f64,
    top: f64,
    corners: &mut Vec<Corner>,
) {
    // Split the host at all branch endpoints before classifying contacts.
    for (current, set) in cells.iter().enumerate() {
        for (index, poly) in set.iter().enumerate() {
            for (a, b) in pairs(poly) {
                let u = (b - a).normalize_or_zero();
                let mut marks = vec![0., a.distance(b)];
                let mut spans = vec![];
                for (owner, set) in cells.iter().enumerate() {
                    for (k, other) in set.iter().enumerate() {
                        if owner == current && index == k {
                            continue;
                        }
                        for (c, d) in pairs(other) {
                            if (c - a).perp_dot(u).abs() > EPS || (d - a).perp_dot(u).abs() > EPS {
                                continue;
                            }
                            let lo = (d - a).dot(u).max(0.);
                            let hi = (c - a).dot(u).min(a.distance(b));
                            if hi - lo > EPS {
                                marks.extend([lo, hi]);
                                spans.push((lo, hi, owner));
                            }
                        }
                    }
                }
                marks.sort_by(f64::total_cmp);
                for win in marks.windows(2) {
                    let (s, t) = (win[0], win[1]);
                    if t - s < EPS {
                        continue;
                    }
                    let contact = spans
                        .iter()
                        .find(|(l, h, _)| *l <= s + EPS && *h >= t - EPS);
                    if matches!(contact, Some((_, _, owner)) if *owner == current) {
                        continue;
                    }
                    let (x, y) = (a + u * s, a + u * t);
                    if current != 0 {
                        if contact.is_none() {
                            for point in [x, y] {
                                corners.push(Corner {
                                    point,
                                    z,
                                    top,
                                    owner: walls[current].el.id(),
                                    normal: (-u.perp()).extend(0.),
                                });
                            }
                        }
                        continue;
                    }
                    quad(m, x.extend(z), y.extend(z), y.extend(top), x.extend(top));
                    if contact.is_some() {
                        m.faces.last_mut().unwrap().internal_contact = true
                    }
                }
            }
        }
    }
}
pub(super) fn build(doc: &Document, e: &BimElement) -> Result<Vec<BodyMesh>, KernelError> {
    let BimElement::Wall { story_id, .. } = e else {
        unreachable!()
    };
    let mut walls = vec![Run::new(doc, e).unwrap()];
    for other in doc.elements.values() {
        if !matches!(other,BimElement::Wall{story_id:s,..} if s==story_id) || other.id() == e.id() {
            continue;
        }
        let BimElement::Wall { start, end, .. } = other else {
            unreachable!()
        };
        let a = &walls[0];
        let axis = *end - *start;
        let touches = |p: Vec2d| {
            let t = ((p - *start).dot(axis) / axis.length_squared()).clamp(0., 1.);
            start.lerp(*end, t).distance(p) < EPS
        };
        if a.incident(*start) || a.incident(*end) || touches(a.a) || touches(a.b) {
            walls.push(Run::new(doc, other).unwrap());
        }
    }
    let w = &walls[0];
    let mut levels = vec![w.z, w.top];
    for other in &walls {
        levels.extend([other.z, other.top]);
        for c in &other.cuts {
            levels.extend([c.sill, c.head]);
        }
    }
    levels.retain(|z| *z >= w.z && *z <= w.top);
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| (*a - *b).abs() < EPS);
    let mut m = empty(e, [230, 225, 212, 255]);
    let mut prev = vec![];
    let mut corners = vec![];
    for (idx, &z) in levels.iter().enumerate() {
        let top = levels.get(idx + 1).copied().unwrap_or(z);
        let mut cells: Vec<_> = walls
            .iter()
            .map(|r| r.cells(&walls, (top + z) * 0.5))
            .collect();
        if top > z {
            vertical(&mut m, &cells, &walls, z, top, &mut corners)
        }
        let current = std::mem::take(&mut cells[0]);
        for p in subtract(prev.clone(), &current) {
            face(&mut m, p.into_iter().map(|p| p.extend(z)).collect())
        }
        for p in subtract(current.clone(), &prev) {
            face(&mut m, p.into_iter().rev().map(|p| p.extend(z)).collect())
        }
        prev = current;
    }
    rebuild(&mut m)?;
    // Each physical corner is emitted once with both exterior normals. Flat
    // continuations of split walls have no crease.
    m.edges.retain_mut(|edge| {
        if edge.normal_b.is_some() {
            return true;
        }
        if (edge.a.z - edge.b.z).abs() < EPS {
            // A surviving horizontal boundary belongs to an exposed facade
            // meeting a neighboring cap. Winding distinguishes top from soffit.
            let tangent = (edge.b - edge.a).normalize();
            edge.normal_b = edge
                .normal_a
                .map(|n| Vec3d::Z * n.cross(tangent).z.signum());
            edge.kind = EdgeKind::SharpCrease;
            return true;
        }
        let mid = edge.a.midpoint(edge.b);
        let Some(mate) = corners
            .iter()
            .find(|c| c.z < mid.z && mid.z < c.top && c.point.distance(mid.truncate()) < EPS)
        else {
            return true;
        };
        if mate.owner < e.id()
            || edge
                .normal_a
                .is_some_and(|a| a.dot(mate.normal) > 1. - 1e-10)
        {
            return false;
        }
        edge.normal_b = Some(mate.normal);
        edge.kind = EdgeKind::SharpCrease;
        true
    });
    let mut bodies = vec![m];
    for c in &w.cuts {
        let BimElement::Opening { opening_kind, .. } = c.el else {
            unreachable!()
        };
        let (category, t, color) = match opening_kind {
            OpeningKind::Archway => continue,
            OpeningKind::Window => (ElementCategory::Glazing, 8.0_f64, [122, 176, 191, 108]),
            OpeningKind::Door => (ElementCategory::DoorLeaf, 40.0_f64, [151, 95, 58, 255]),
        };
        let mut pane = empty(c.el, color);
        pane.category = category;
        let center = (w.q[0] + w.q[1]) * 0.5;
        let half = t.min((w.q[1] - w.q[0]) * 0.7) * 0.5;
        let ring = Document::rect_loop(c.lo, center - half, c.hi - c.lo, 2. * half);
        prism(
            &mut pane,
            &[ring],
            |p| w.point(p.x, p.y).extend(c.sill),
            Vec3d::Z * (c.head - c.sill),
        );
        rebuild(&mut pane)?;
        bodies.push(pane);
    }
    Ok(bodies)
}
