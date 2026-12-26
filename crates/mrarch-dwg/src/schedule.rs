use super::*;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomArea {
    pub element_id: ElementId,
    pub name: String,
    pub area_m2: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StairCheck {
    pub element_id: ElementId,
    pub two_r_plus_t_mm: f64,
    pub comfortable: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BimSchedule {
    pub gross_floor_area_m2: f64,
    pub net_room_area_m2: f64,
    pub gross_wall_area_m2: f64,
    pub net_wall_area_m2: f64,
    pub glazing_area_m2: f64,
    /// Window glazing divided by gross facade area, in [0,1] for valid models.
    pub wwr: f64,
    /// Gross-area-weighted ratios by nearest cardinal exterior normal (+Y north).
    #[serde(default)]
    pub wwr_by_direction: BTreeMap<String, f64>,
    pub element_counts: BTreeMap<String, usize>,
    pub rooms: Vec<RoomArea>,
    pub stair_checks: Vec<StairCheck>,
}
impl BimSchedule {
    pub fn to_ifc_lite_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({"schema":"IFC-Lite","units":{"area":"m²","length":"mm"},"quantities":self})).unwrap()
    }
    pub fn to_csv(&self) -> String {
        let mut s = String::from("metric,element_id,name,value,unit,comfortable\n");
        for (name, value, unit) in [
            ("Gross Floor Area", self.gross_floor_area_m2, "m²"),
            ("Net Room Area", self.net_room_area_m2, "m²"),
            ("Gross Wall Area", self.gross_wall_area_m2, "m²"),
            ("Net Wall Area", self.net_wall_area_m2, "m²"),
            ("Glazing Area", self.glazing_area_m2, "m²"),
            ("WWR", self.wwr, "ratio"),
        ] {
            writeln!(s, "{name},,,{value:.6},{unit},").unwrap();
        }
        for (direction, ratio) in &self.wwr_by_direction {
            writeln!(s, "WWR {direction},,,{ratio:.6},ratio,").unwrap();
        }
        for (kind, count) in &self.element_counts {
            writeln!(s, "Count,,{kind},{count},elements,").unwrap();
        }
        for r in &self.rooms {
            writeln!(
                s,
                "Room,{},\"{}\",{:.6},m²,",
                r.element_id,
                r.name.replace('"', "\"\""),
                r.area_m2
            )
            .unwrap();
        }
        for b in &self.stair_checks {
            writeln!(
                s,
                "Blondel 2R+T,{},,{:.3},mm,{}",
                b.element_id, b.two_r_plus_t_mm, b.comfortable
            )
            .unwrap();
        }
        s
    }
}

/// Union the valid rectangles, so overlapping openings cannot deduct a web twice.
fn area(cuts: &[[f64; 4]]) -> f64 {
    let mut xs: Vec<_> = cuts.iter().flat_map(|c| [c[0], c[1]]).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut area = 0.;
    for w in xs.windows(2) {
        let mut spans: Vec<_> = cuts
            .iter()
            .filter(|c| c[0] < w[1] && c[1] > w[0])
            .map(|c| (c[2], c[3]))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut hi = 0.0_f64;
        for (a, b) in spans {
            area += (b - hi.max(a)).max(0.) * (w[1] - w[0]);
            hi = hi.max(b)
        }
    }
    area * 1e-6
}
pub fn generate_bim_schedule(doc: &Document) -> BimSchedule {
    let mut s = BimSchedule {
        gross_floor_area_m2: doc.gross_floor_area_m2(),
        ..Default::default()
    };
    let mut cuts = BTreeMap::new();
    let mut facades: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    let mut directions = BTreeMap::new();
    for (&id, e) in &doc.elements {
        *s.element_counts
            .entry(format!("{:?}", e.category()))
            .or_default() += 1;
        match e {
            BimElement::Wall {
                start,
                end,
                height_mm,
                exterior_side_left,
                ..
            } => {
                let normal = (*end - *start).perp() * if *exterior_side_left { 1. } else { -1. };
                let direction = if normal.x.abs() > normal.y.abs() {
                    if normal.x > 0. {
                        "E"
                    } else {
                        "W"
                    }
                } else if normal.y > 0. {
                    "N"
                } else {
                    "S"
                };
                directions.insert(id, direction);
                let gross = start.distance(*end) * height_mm * 1e-6;
                facades.entry(direction).or_default().0 += gross;
                s.gross_wall_area_m2 += gross;
            }
            BimElement::Room { name, boundary, .. } => {
                let area_m2 = polygon_area_2d(boundary) * 1e-6;
                s.net_room_area_m2 += area_m2;
                s.rooms.push(RoomArea {
                    element_id: id,
                    name: name.clone(),
                    area_m2,
                })
            }
            BimElement::Opening {
                host_wall_id,
                opening_kind,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => {
                let Some(BimElement::Wall {
                    start,
                    end,
                    height_mm: h,
                    ..
                }) = doc.elements.get(host_wall_id)
                else {
                    continue;
                };
                let rect = [
                    (offset_along_mm - width_mm * 0.5).max(0.),
                    (offset_along_mm + width_mm * 0.5).min(start.distance(*end)),
                    sill_height_mm.max(0.),
                    (sill_height_mm + height_mm).min(*h),
                ];
                if rect[1] > rect[0] && rect[3] > rect[2] {
                    cuts.entry((*host_wall_id, false))
                        .or_insert_with(Vec::new)
                        .push(rect);
                    if *opening_kind == OpeningKind::Window {
                        cuts.entry((*host_wall_id, true))
                            .or_insert_with(Vec::new)
                            .push(rect);
                    }
                }
            }
            BimElement::Stair {
                start,
                end,
                total_rise_mm,
                riser_count,
                ..
            } if *riser_count > 0 => {
                let value = (start.distance(*end) + 2. * total_rise_mm) / f64::from(*riser_count);
                s.stair_checks.push(StairCheck {
                    element_id: id,
                    two_r_plus_t_mm: value,
                    comfortable: (590.0..=650.0).contains(&value),
                })
            }
            _ => {}
        }
    }
    s.net_wall_area_m2 = s.gross_wall_area_m2;
    for ((host, windows), rects) in cuts {
        if windows {
            let glazing = area(&rects);
            facades.entry(directions[&host]).or_default().1 += glazing;
            s.glazing_area_m2 += glazing
        } else {
            s.net_wall_area_m2 -= area(&rects)
        }
    }
    for (direction, (gross, glazed)) in facades {
        if gross > 0. {
            s.wwr_by_direction.insert(direction.into(), glazed / gross);
        }
    }
    s.net_wall_area_m2 = s.net_wall_area_m2.max(0.);
    if s.gross_wall_area_m2 > 0. {
        s.wwr = s.glazing_area_m2 / s.gross_wall_area_m2
    }
    s
}
