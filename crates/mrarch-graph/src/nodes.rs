use super::*;
use std::f64::consts::TAU;
use NodeKind::*;
use PortValue as V;

struct Args(Inputs);
impl Args {
    fn num(&self, k: &str, default: f64) -> Result<f64> {
        match self.0.get(k) {
            Some(V::Number(x)) if x.is_finite() => Ok(*x),
            Some(V::Int(i)) => Ok(*i as f64),
            None => Ok(default),
            _ => Err(GraphError::Input(k.into())),
        }
    }
    fn count(&self, k: &str, default: usize) -> Result<usize> {
        let x = self.num(k, default as f64)?;
        if x.fract() != 0. || !(0.0..=MAX_ROWS as f64).contains(&x) {
            return Err(GraphError::Input(k.into()));
        }
        Ok(x as usize)
    }
    fn point(&self, k: &str, default: Vec2d) -> Result<Vec2d> {
        match self.0.get(k) {
            Some(V::Vec2(p)) if p.is_finite() => Ok(*p),
            None => Ok(default),
            _ => Err(GraphError::Input(k.into())),
        }
    }
    fn flag(&self, k: &str, default: bool) -> Result<bool> {
        match self.0.get(k) {
            Some(V::Bool(p)) => Ok(*p),
            None => Ok(default),
            _ => Err(GraphError::Input(k.into())),
        }
    }
    fn text(&self, k: &str, default: &str) -> Result<String> {
        match self.0.get(k) {
            Some(V::Text(p)) => Ok(p.clone()),
            None => Ok(default.into()),
            _ => Err(GraphError::Input(k.into())),
        }
    }
    fn curve(&self) -> Result<&[Vec2d]> {
        match self.0.get("curve") {
            Some(V::Polyline(p)) if p.len() >= 3 && p.iter().all(|p| p.is_finite()) => Ok(p),
            _ => Err(GraphError::Input("curve".into())),
        }
    }
}

pub(super) fn evaluate(id: u64, kind: NodeKind, mode: LacingMode, mut inputs: Inputs) -> Result<V> {
    // Aggregate ports consume the collection itself. All other ports lace.
    let mut aggregate = Inputs::new();
    for k in ["holes", "points"] {
        if let Some(v) = inputs.remove(k) {
            aggregate.insert(k.into(), v);
        }
    }
    let list = inputs.values().any(|v| matches!(v, V::List(_)));
    let keys: Vec<_> = inputs.keys().cloned().collect();
    let rows = lace_inputs(&inputs.into_values().collect::<Vec<_>>(), mode)?;
    let mut out = vec![];
    for row in rows {
        let args = Args(
            keys.iter()
                .cloned()
                .zip(row)
                .chain(aggregate.clone())
                .collect(),
        );
        let value = compute(kind, args)?;
        match value {
            V::List(items) => out.extend(items),
            v => out.push(v),
        }
        if out.len() > MAX_ROWS {
            return Err(GraphError::RowLimit);
        }
    }
    for (i, v) in out.iter_mut().enumerate() {
        let key = id
            .checked_mul(MAX_ROWS as u64)
            .and_then(|x| x.checked_add(i as u64))
            .ok_or(GraphError::RowLimit)?;
        match v {
            V::Element(e) => assign_id(e, key),
            V::Mesh(m) => m.element_id = key,
            _ => {}
        }
    }
    if !list
        && out.len() == 1
        && !matches!(
            kind,
            Grid2D
                | LinearArray
                | PolarArray
                | ColumnGridNode
                | OpeningArrayNode
                | StoryRepeaterNode
        )
    {
        Ok(out.remove(0))
    } else {
        Ok(V::List(out))
    }
}
fn compute(kind: NodeKind, a: Args) -> Result<V> {
    let origin = a.point("origin", Vec2d::ZERO)?;
    let name = a.text("name", &format!("{kind:?}"))?;
    let story_id = a.count("story", 1)? as u32;
    let height_mm = a.num("height", 3200.)?;
    let thickness_mm = a.num("thickness", 200.)?;
    let width_mm = a.num("width", 300.)?;
    let material = a.text(
        "material",
        if kind == ColumnGridNode {
            "Timber"
        } else {
            "Stone"
        },
    )?;
    let count = a.count("count", 1)?;
    Ok(match kind {
        NumberSlider => V::Number(a.num("value", 0.)?),
        Point2D => V::Vec2(Vec2d::new(a.num("x", 0.)?, a.num("y", 0.)?)),
        Rect2D => V::Polyline(Document::rect_loop(
            origin.x,
            origin.y,
            width_mm,
            a.num("depth", 300.)?,
        )),
        Polygon2D => {
            if let Some(V::List(items)) = a.0.get("points") {
                V::Polyline(
                    items
                        .iter()
                        .map(|v| {
                            if let V::Vec2(p) = v {
                                Ok(*p)
                            } else {
                                Err(GraphError::Input("points".into()))
                            }
                        })
                        .collect::<Result<_>>()?,
                )
            } else {
                let n = a.count("sides", 6)?;
                if n < 3 {
                    return Err(GraphError::Input("sides".into()));
                }
                let r = a.num("radius", 1000.)?;
                V::Polyline(
                    (0..n)
                        .map(|i| origin + r * Vec2d::from_angle(TAU * i as f64 / n as f64))
                        .collect(),
                )
            }
        }
        Grid2D | ColumnGridNode => {
            let nx = a.count("nx", 1)?;
            let ny = a.count("ny", 1)?;
            if nx.saturating_mul(ny) > MAX_ROWS {
                return Err(GraphError::RowLimit);
            }
            let dx = a.num("dx", 3000.)?;
            let dy = a.num("dy", 3000.)?;
            let depth_mm = a.num("depth", width_mm)?;
            let circular = a.flag("circular", true)?;
            let mut items = vec![];
            for j in 0..ny {
                for i in 0..nx {
                    let center = origin + Vec2d::new(i as f64 * dx, j as f64 * dy);
                    items.push(if kind == Grid2D {
                        V::Vec2(center)
                    } else {
                        V::Element(BimElement::Column {
                            id: 0,
                            name: format!("{name} {}-{}", i + 1, j + 1),
                            story_id,
                            layer: "Columns".into(),
                            center,
                            width_mm,
                            depth_mm,
                            height_mm,
                            circular,
                            material: material.clone(),
                        })
                    });
                }
            }
            V::List(items)
        }
        LinearArray | PolarArray => {
            let step = a.point("step", Vec2d::new(1000., 0.))?;
            let center = a.point("center", Vec2d::ZERO)?;
            let angle = a.num("angle_deg", 360. / count.max(1) as f64)?.to_radians();
            V::List(
                (0..count)
                    .map(|i| {
                        V::Vec2(if kind == LinearArray {
                            origin + step * i as f64
                        } else {
                            center + Vec2d::from_angle(angle * i as f64).rotate(origin - center)
                        })
                    })
                    .collect(),
            )
        }
        OffsetCurve => {
            let pts = a.curve()?;
            let n = pts.len();
            let distance = a.num("delta", 0.)? * mrarch_core::units::signed_area_2d(pts).signum();
            let mut result = vec![];
            for i in 0..n {
                let u = (pts[i] - pts[(i + n - 1) % n]).normalize();
                let v = (pts[(i + 1) % n] - pts[i]).normalize();
                let m = (u + v).perp() / (1. + u.dot(v));
                if !m.is_finite() {
                    return Err(GraphError::Input("invalid offset edge".into()));
                }
                result.push(pts[i] - distance * m.clamp_length_max(2.5))
            }
            V::Polyline(result)
        }
        WallNode => V::Element(BimElement::Wall {
            id: 0,
            name,
            story_id,
            layer: "Walls".into(),
            start: a.point("start", origin)?,
            end: a.point("end", origin + Vec2d::X * 6000.)?,
            thickness_mm,
            height_mm,
            base_offset_mm: a.num("base", 0.)?,
            justification: WallJustification::Center,
            exterior_side_left: a.flag("exterior_left", false)?,
            material,
        }),
        OpeningArrayNode => {
            let Some(V::Element(BimElement::Wall { id, start, end, .. })) = a.0.get("host") else {
                return Err(GraphError::Input("host".into()));
            };
            let opening_kind = match a.text("kind", "Window")?.as_str() {
                "Door" => OpeningKind::Door,
                "Window" => OpeningKind::Window,
                "Archway" => OpeningKind::Archway,
                _ => return Err(GraphError::Input("kind".into())),
            };
            let spacing = a.num("spacing", start.distance(*end) / count.max(1) as f64)?;
            let first = a.num("first", spacing * 0.5)?;
            let sill_height_mm = a.num(
                "sill",
                if opening_kind == OpeningKind::Window {
                    800.
                } else {
                    0.
                },
            )?;
            let height_mm = a.num(
                "height",
                if opening_kind == OpeningKind::Window {
                    1500.
                } else {
                    2300.
                },
            )?;
            let swing_positive = a.flag("swing_positive", true)?;
            V::List(
                (0..count)
                    .map(|i| {
                        V::Element(BimElement::Opening {
                            id: 0,
                            name: format!("{name} {}", i + 1),
                            host_wall_id: *id,
                            opening_kind,
                            offset_along_mm: first + spacing * i as f64,
                            width_mm,
                            height_mm,
                            sill_height_mm,
                            swing_positive,
                        })
                    })
                    .collect(),
            )
        }
        SlabNode => {
            let mut holes = vec![];
            match a.0.get("holes") {
                Some(V::Polyline(p)) => holes.push(p.clone()),
                Some(V::List(items)) => {
                    for v in items {
                        if let V::Polyline(p) = v {
                            holes.push(p.clone())
                        } else {
                            return Err(GraphError::Input("holes".into()));
                        }
                    }
                }
                None => {}
                _ => return Err(GraphError::Input("holes".into())),
            }
            V::Element(BimElement::Slab {
                id: 0,
                name,
                story_id,
                layer: "Slabs".into(),
                outer_loop: a.curve()?.to_vec(),
                holes,
                thickness_mm,
                offset_mm: a.num("offset", 0.)?,
                material,
            })
        }
        RoofNode => {
            let pitch_deg = a.num("pitch_deg", 18.)?;
            let overhang_mm = a.num("overhang", 900.)?;
            let roof_kind = match a.text("kind", "Gable")?.as_str() {
                "Flat" => RoofKind::Flat,
                "Gable" => RoofKind::Gable {
                    pitch_deg,
                    overhang_mm,
                    ridge_along_x: a.flag("ridge_along_x", true)?,
                },
                "Shed" => RoofKind::Shed {
                    pitch_deg,
                    overhang_mm,
                },
                _ => return Err(GraphError::Input("kind".into())),
            };
            V::Element(BimElement::Roof {
                id: 0,
                name,
                story_id,
                layer: "Roofs".into(),
                footprint: a.curve()?.to_vec(),
                thickness_mm,
                base_elevation_mm: a.num("base", 3200.)?,
                roof_kind,
                material,
            })
        }
        RoomNode => V::Element(BimElement::Room {
            id: 0,
            name,
            story_id,
            category: a.text("category", "Room")?,
            boundary: a.curve()?.to_vec(),
        }),
        ExtrudeSolidNode => V::Mesh(extrude(name, a.curve()?, a.num("base", 0.)?, height_mm)?),
        StoryRepeaterNode => {
            let Some(V::Element(e)) = a.0.get("element") else {
                return Err(GraphError::Input("element".into()));
            };
            let mut items = vec![];
            for i in 0..count {
                let mut item = e.clone();
                let story = match &mut item {
                    BimElement::Slab { story_id, .. }
                    | BimElement::Column { story_id, .. }
                    | BimElement::Stair { story_id, .. }
                    | BimElement::Wall { story_id, .. }
                    | BimElement::Room { story_id, .. } => story_id,
                    BimElement::Roof { story_id, .. } => story_id,
                    _ => return Err(GraphError::Input("expected story-based element".into())),
                };
                let first = if a.0.contains_key("story") {
                    story_id
                } else {
                    story.checked_add(1).ok_or(GraphError::RowLimit)?
                };
                let target = first
                    .checked_add(i as u32)
                    .filter(|s| *s < u32::MAX)
                    .ok_or(GraphError::RowLimit)?;
                let levels = f64::from(target) - f64::from(*story);
                *story = target;
                if let BimElement::Roof {
                    base_elevation_mm, ..
                } = &mut item
                {
                    *base_elevation_mm += levels * a.num("spacing", 3300.)?;
                }
                items.push(V::Element(item))
            }
            V::List(items)
        }
        AreaMeasureNode => V::Number(polygon_area_2d(a.curve()?) * 1e-6),
    })
}

// Ear clipping for simple, potentially concave graph curves. No kernel
// dependency is needed to return a complete editable preview mesh.
fn extrude(name: String, p: &[Vec2d], z: f64, h: f64) -> Result<BodyMesh> {
    if h <= 0. || polygon_area_2d(p) < 1e-8 {
        return Err(GraphError::Input("extrusion".into()));
    }
    let mut ring = p.to_vec();
    if mrarch_core::units::signed_area_2d(p) < 0. {
        ring.reverse()
    }
    let n = ring.len();
    let mut indices: Vec<_> = (0..n).collect();
    let mut triangles = vec![];
    while indices.len() > 2 {
        let len = indices.len();
        let mut found = false;
        for i in 0..len {
            let [a, b, c] = [
                indices[(i + len - 1) % len],
                indices[i],
                indices[(i + 1) % len],
            ];
            let edges = [(a, b), (b, c), (c, a)];
            if (ring[b] - ring[a]).perp_dot(ring[c] - ring[a]) <= 0. {
                continue;
            }
            if indices.iter().any(|&j| {
                ![a, b, c].contains(&j)
                    && edges
                        .iter()
                        .all(|&(s, t)| (ring[t] - ring[s]).perp_dot(ring[j] - ring[s]) >= 0.)
            }) {
                continue;
            }
            triangles.push([a, b, c].map(|j| j as u32));
            triangles.push([c, b, a].map(|j| (2 * n - j - 1) as u32));
            indices.remove(i);
            found = true;
            break;
        }
        if !found {
            return Err(GraphError::Input("non-simple extrusion".into()));
        }
    }
    let category = ElementCategory::DirectSolid;
    let mut m = BodyMesh {
        name,
        element_id: 0,
        category,
        color_rgba: [208, 200, 178, 255],
        vertices: vec![],
        normals: vec![],
        triangles,
        faces: vec![],
        edges: vec![],
        is_closed_solid: true,
    };
    let mut add = |points: Vec<Vec3d>, normal: Vec3d| {
        m.vertices.extend(&points);
        m.normals.extend(std::iter::repeat_n(normal, points.len()));
        m.faces.push(FacePolygon {
            id: m.faces.len(),
            outer_loop: points,
            holes: vec![],
            normal,
            category,
            internal_contact: false,
        });
    };
    add(ring.iter().map(|p| p.extend(z + h)).collect(), Vec3d::Z);
    add(
        ring.iter().rev().map(|p| p.extend(z)).collect(),
        Vec3d::NEG_Z,
    );
    let side = |i: usize| -(ring[(i + 1) % n] - ring[i]).perp().normalize().extend(0.);
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let [p, q, r, s] = [a.extend(z), b.extend(z), b.extend(z + h), a.extend(z + h)];
        let j = (2 * n + i * 4) as u32;
        m.triangles.extend([[j, j + 1, j + 2], [j, j + 2, j + 3]]);
        add(vec![p, q, r, s], side(i));
        for (a, b, other) in [
            (p, q, Vec3d::NEG_Z),
            (s, r, Vec3d::Z),
            (p, s, side((i + n - 1) % n)),
        ] {
            m.edges.push(FeatureEdge {
                a,
                b,
                kind: EdgeKind::SharpCrease,
                normal_a: Some(side(i)),
                normal_b: Some(other),
            });
        }
    }
    Ok(m)
}
