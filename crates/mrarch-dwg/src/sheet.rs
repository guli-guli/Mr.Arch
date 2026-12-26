//! A3 paper space. All primitives share one bottom-left origin and millimeter
//! coordinates, including dimensions, plotting weights and text heights.
use super::*;
use crate::slice::{slice, CutMode};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetOptions {
    pub sheet_number: String,
    pub project_name: String,
    pub author: String,
    pub scale_label: String,
    pub cut_z_mm: f64,
    pub section_y_mm: f64,
}
impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            sheet_number: "A-101".into(),
            project_name: String::new(),
            author: String::new(),
            scale_label: "1:100".into(),
            cut_z_mm: 1500.,
            section_y_mm: 3600.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sheet2D {
    pub width_mm: f64,
    pub height_mm: f64,
    pub drawing: PlanDrawing2D,
    /// Model millimeters per paper millimeter for the three orthographic views.
    pub scale_denominator: f64,
}

const DIM: &str = "A-ANNO-DIMS";
const GRID: &str = "A-GRID";
const NOTE: &str = "A-NOTE";
const FRAME: &str = "A-FRAME";
const TITLE: &str = "A-TITLE";
const MARK: &str = "A-MARK";
const BUBBLE: &str = "A-BUBBLE";
const ISO: &str = "A-ISO";
type P = Vec2d;

pub(super) fn weight(layer: &str, class: LineClass) -> f64 {
    match (layer, class) {
        (_, LineClass::Cut) => 0.38,
        (GRID, _) => 0.1,
        (DIM, _) => 0.13,
        (FRAME, _) => 0.25,
        (MARK, _) => 0.3,
        (ISO, _) => 0.13,
        (_, LineClass::Symbol) => 0.22,
        _ => 0.18,
    }
}
fn polygon(d: &mut PlanDrawing2D, points: Vec<P>, layer: &str, filled: bool) {
    d.polylines.push(Polyline2D {
        points,
        closed: true,
        element_id: 0,
        layer: layer.into(),
        class: if filled {
            LineClass::Cut
        } else {
            LineClass::Annotation
        },
    })
}
fn rect(d: &mut PlanDrawing2D, x: f64, y: f64, w: f64, h: f64, layer: &str) {
    polygon(d, Document::rect_loop(x, y, w, h), layer, false);
}
fn label(d: &mut PlanDrawing2D, p: P, s: impl Into<String>, h: f64, layer: &str) {
    d.text(p, s.into(), h, 0., layer);
}
fn bounds(pts: impl Iterator<Item = P>) -> (P, P) {
    pts.fold(
        (P::splat(f64::INFINITY), P::splat(f64::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(p), hi.max(p)),
    )
}
#[derive(Clone, Copy)]
enum Viewport {
    Plan,
    Section,
    Elevation,
    Iso,
}

#[derive(Clone, Copy)]
struct View {
    offset: P,
    scale: f64,
}
impl View {
    fn new(center: P, model: P, scale: f64) -> Self {
        Self {
            offset: center - model / scale,
            scale,
        }
    }
    fn map(self, p: P) -> P {
        self.offset + p / self.scale
    }
    fn place(self, d: &mut PlanDrawing2D, src: PlanDrawing2D, viewport: Viewport) {
        // Joined walls omit internal contacts. Reconnect their exposed runs
        // in paper space so corner cuts receive the same poche as straight runs.
        let mut runs = vec![];
        for mut path in src.polylines {
            for p in &mut path.points {
                *p = self.map(*p)
            }
            if matches!(viewport, Viewport::Iso) {
                path.layer = ISO.into()
            }
            if path.layer == "A-WALL-CUT" && !path.closed {
                runs.extend(path.points.windows(2).map(|w| (w[0], w[1])));
            } else {
                d.polylines.push(path)
            }
        }
        for (points, closed) in crate::slice::stitch(runs, vec![]) {
            d.polylines.push(Polyline2D {
                points,
                closed,
                class: LineClass::Cut,
                element_id: ElementId::MAX - viewport as u64,
                layer: "A-WALL-CUT".into(),
            })
        }
        for mut l in src
            .lines
            .into_iter()
            .filter(|l| l.class == LineClass::Symbol)
        {
            l.a = self.map(l.a);
            l.b = self.map(l.b);
            d.lines.push(l)
        }
        for mut a in src.arcs {
            a.center = self.map(a.center);
            a.radius /= self.scale;
            d.arcs.push(a)
        }
        for t in src.texts.into_iter().filter(|t| t.layer == "A-ANNO-ROOM") {
            label(d, self.map(t.position), t.text, 2.25, &t.layer)
        }
    }
}
fn axes(doc: &Document, z: f64) -> [Vec<f64>; 2] {
    let mut xs = vec![];
    let mut ys = vec![];
    let mut endpoints = vec![];
    for e in doc.elements.values() {
        match e {
            BimElement::Column {
                center,
                story_id,
                height_mm,
                ..
            } => {
                let base = doc.story_elevation(*story_id);
                if (base..=base + height_mm).contains(&z) {
                    xs.push(center.x);
                    ys.push(center.y)
                }
            }
            BimElement::Wall {
                start,
                end,
                story_id,
                height_mm,
                base_offset_mm,
                ..
            } => {
                let base = doc.story_elevation(*story_id) + base_offset_mm;
                if !(base..=base + height_mm).contains(&z) {
                    continue;
                }
                if (start.x - end.x).abs() < 1e-5 {
                    xs.push(start.x)
                }
                if (start.y - end.y).abs() < 1e-5 {
                    ys.push(start.y)
                }
                endpoints.extend([*start, *end]);
            }
            _ => {}
        }
    }
    if xs.is_empty() {
        xs.extend(endpoints.iter().map(|p| p.x))
    }
    if ys.is_empty() {
        ys.extend(endpoints.iter().map(|p| p.y))
    }
    for marks in [&mut xs, &mut ys] {
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|a, b| (*a - *b).abs() < 0.1);
    }
    [xs, ys]
}
fn letter(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}
// Marks are (paper position, model value). Extension and tick sizes are
// always in paper units, even for nonstandard architectural scales.
fn chain(d: &mut PlanDrawing2D, marks: &[(f64, f64)], vertical: bool, edge: f64) {
    if marks.len() < 2 {
        return;
    }
    let xy = |x, y| if vertical { P::new(y, x) } else { P::new(x, y) };
    for (i, &(x, _)) in marks.iter().enumerate() {
        let outer = i == 0 || i + 1 == marks.len();
        d.line(
            xy(x, edge - 1.),
            xy(x, edge - if outer { 14. } else { 8. }),
            DIM,
        );
        for offset in if outer { &[6., 12.][..] } else { &[6.][..] } {
            let p = xy(x, edge - offset);
            d.line(p - P::splat(0.8), p + P::splat(0.8), DIM);
        }
    }
    let mut interval = |a: (f64, f64), b: (f64, f64), offset: f64| {
        let y = edge - offset;
        d.line(xy(a.0, y), xy(b.0, y), DIM);
        let p = xy((a.0 + b.0) * 0.5, y + if vertical { -1. } else { 1. });
        let text = format!("{:.0}", (b.1 - a.1).abs());
        let h = ((b.0 - a.0).abs() / (text.len() as f64 * 0.68)).clamp(1.1, 2.);
        d.text(p, text, h, if vertical { 90. } else { 0. }, DIM)
    };
    for w in marks.windows(2) {
        interval(w[0], w[1], 6.)
    }
    interval(marks[0], marks[marks.len() - 1], 12.);
}
fn grid(d: &mut PlanDrawing2D, view: View, lo: P, hi: P, axes: [Vec<f64>; 2]) {
    for (index, values) in axes.iter().enumerate() {
        let xy = |x, y| {
            if index == 0 {
                P::new(x, y)
            } else {
                P::new(y, x)
            }
        };
        let start = lo[1 - index];
        let end = hi[1 - index];
        let mut marks = vec![];
        let mut prev = [f64::NEG_INFINITY; 3];
        for (i, &val) in values.iter().enumerate() {
            let x = view.offset[index] + val / view.scale;
            marks.push((x, val));
            let row = prev.iter().position(|&p| x - p >= 5.6).unwrap_or_else(|| {
                prev.iter()
                    .enumerate()
                    .min_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap()
                    .0
            });
            let stagger = [0., 5., 10.][row];
            let label_x = x.max(prev[row] + 5.6);
            prev[row] = label_x;
            let center = xy(label_x, end + 5. + stagger);
            d.line(xy(x, start - 1.), xy(x, end + 2.6 + stagger), GRID);
            if label_x != x {
                d.line(
                    xy(x, end + 2.6 + stagger),
                    xy(label_x, end + 2.6 + stagger),
                    GRID,
                );
            }
            d.circles.push(Circle2D {
                center,
                radius: 2.4,
                layer: BUBBLE.into(),
            });
            label(
                d,
                center - P::Y * 0.72,
                if index == 0 {
                    (i + 1).to_string()
                } else {
                    letter(i)
                },
                2.,
                BUBBLE,
            );
        }
        if marks.len() < 2 {
            marks = [lo[index], hi[index]]
                .map(|x| (x, (x - view.offset[index]) * view.scale))
                .to_vec()
        }
        chain(d, &marks, index == 1, start)
    }
}
fn section_line(d: &mut PlanDrawing2D, lo: P, hi: P, y: f64) {
    if y < lo.y - 0.1 || y > hi.y + 0.1 {
        return;
    }
    let right = d
        .circles
        .iter()
        .filter(|c| c.layer == BUBBLE && c.center.x > hi.x)
        .map(|c| c.center.x + 5.5)
        .fold(hi.x + 10.5, f64::max);
    for (x, end) in [(lo.x - 3., lo.x + 4.), (right, hi.x - 4.)] {
        let p = P::new(x, y);
        d.line(p, P::new(end, y), MARK);
        d.line(p, p + P::Y * 3., MARK);
        polygon(
            d,
            vec![p + P::Y * 4., p + P::new(-0.7, 2.4), p + P::new(0.7, 2.4)],
            MARK,
            true,
        );
        label(d, p - P::Y * 3., "A", 2.5, MARK)
    }
    d.line(P::new(lo.x + 4., y), P::new(hi.x - 4., y), "A-SECTION");
}
fn levels(d: &mut PlanDrawing2D, doc: &Document, section: View, x0: f64, x1: f64, ridge: f64) {
    let mut heights = vec![0., ridge];
    for s in doc.stories.values() {
        heights.extend([s.elevation_mm, s.elevation_mm + s.height_mm]);
    }
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() < 0.1);
    let mut marks = vec![];
    let mut prev = 0_f64;
    for z in heights {
        let y = section.map(P::Y * z).y;
        if !(182.0..=274.).contains(&y) {
            continue;
        }
        marks.push((y, z));
        let p = P::new(x1 + 2., y);
        let text_y = (y + 1.2).max(prev + 4.);
        prev = text_y;
        d.line(p - P::X * 3., p + P::X * 22., DIM);
        polygon(
            d,
            vec![p, p + P::new(-1.5, 2.), p + P::new(1.5, 2.)],
            MARK,
            true,
        );
        let level = if z == 0. {
            "±0.000".into()
        } else {
            format!("{:+.3}", z / 1000.)
        };
        let text = if (z - ridge).abs() < 0.1 && ridge > 0. {
            format!("Ridge {level}")
        } else {
            level
        };
        label(d, P::new(x1 + 14., text_y), text, 2.15, MARK);
    }
    chain(d, &marks, true, x0);
}
fn schedule(d: &mut PlanDrawing2D, doc: &Document, bodies: &[BodyMesh]) {
    let s = generate_bim_schedule(doc);
    let shell_volume: f64 = bodies
        .iter()
        .filter(|m| m.category == ElementCategory::NurbsSurface && m.is_closed_solid)
        .map(BodyMesh::volume_mm3)
        .fold(0., |a, b| a + b);
    rect(d, 216., 153., 188., 19., FRAME);
    d.line(P::new(216., 165.), P::new(404., 165.), DIM);
    label(d, P::new(310., 167.3), "BIM QUANTITY TAKEOFF", 2.7, TITLE);
    for (i, (name, value)) in [
        ("Floor area", format!("{:.2} m²", s.gross_floor_area_m2)),
        ("Net walls", format!("{:.2} m²", s.net_wall_area_m2)),
        ("Glazing", format!("{:.2} m²", s.glazing_area_m2)),
        (
            "Columns",
            format!(
                "{} pcs",
                s.element_counts.get("Column").copied().unwrap_or_default()
            ),
        ),
        ("Shell volume", format!("{:.2} m³", shell_volume * 1e-9)),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 216. + 37.6 * i as f64;
        if i > 0 {
            d.line(P::new(x, 153.), P::new(x, 165.), DIM)
        }
        label(d, P::new(x + 18.8, 161.), name, 2., NOTE);
        label(d, P::new(x + 18.8, 155.4), value, 2.8, TITLE);
    }
}
pub(super) fn label_units(text: &str) -> f64 {
    text.chars()
        .map(|c| if c.is_ascii() { 0.62 } else { 1. })
        .sum()
}
fn fitted(d: &mut PlanDrawing2D, x: f64, y: f64, text: &str, height: f64, width: f64) {
    let len = label_units(text);
    label(
        d,
        P::new(x, y),
        text,
        height.min(width / len.max(1.)),
        TITLE,
    );
}
fn title_block(
    d: &mut PlanDrawing2D,
    doc: &Document,
    o: &SheetOptions,
    scale: f64,
    scale_label: &str,
) {
    rect(d, 7., 7., 406., 283., FRAME);
    for x in [89., 190., 262., 303., 350., 375.] {
        d.line(P::new(x, 7.), P::new(x, 34.), FRAME)
    }
    d.line(P::new(7., 34.), P::new(413., 34.), FRAME);
    label(
        d,
        P::new(48., 23.),
        "Mist Architect · 岚·建筑设计",
        4.1,
        TITLE,
    );
    label(
        d,
        P::new(48., 13.),
        "GENERAL ARRANGEMENT   /   A3",
        2.4,
        NOTE,
    );
    for (x, s) in [
        (139.5, "PROJECT"),
        (226., "DRAWN BY"),
        (326.5, "SCALE"),
        (362.5, "REV"),
        (394., "SHEET"),
    ] {
        label(d, P::new(x, 26.), s, 2., NOTE)
    }
    let project = if o.project_name.is_empty() {
        &doc.metadata.project_name
    } else {
        &o.project_name
    };
    let author = if o.author.is_empty() {
        &doc.metadata.author
    } else {
        &o.author
    };
    fitted(d, 139.5, 14., project, 4.4, 94.);
    fitted(d, 226., 14., author, 3.1, 67.);
    fitted(d, 326.5, 14., scale_label, 3.7, 43.);
    label(
        d,
        P::new(362.5, 14.),
        format!("{:02}", doc.revision),
        3.7,
        TITLE,
    );
    fitted(d, 394., 14., &o.sheet_number, 5.6, 33.);
    // North and metric graphic scale. Choose a 1-2-5 step at the actual scale.
    let n = P::new(269., 24.);
    label(d, n + P::Y * 3., "N", 2.8, TITLE);
    polygon(
        d,
        vec![n, n - P::Y * 12., n + P::new(-3., -14.)],
        MARK,
        true,
    );
    polygon(
        d,
        vec![n, n - P::Y * 12., n + P::new(3., -14.)],
        MARK,
        false,
    );
    let unit = 10f64.powf((scale * 6.).log10().floor());
    let step = [5., 2., 1.]
        .into_iter()
        .find(|x| x * unit <= scale * 6.)
        .unwrap_or(1.)
        * unit;
    let w = step / scale;
    let x = 288. - 2. * w;
    for i in 0..4 {
        polygon(
            d,
            Document::rect_loop(x + i as f64 * w, 17., w, 2.),
            MARK,
            i % 2 == 0,
        );
    }
    label(d, P::new(x, 21.), "0", 1.9, NOTE);
    label(
        d,
        P::new(x + 4. * w, 21.),
        format!("{} m", step * 0.004),
        1.9,
        NOTE,
    );
    label(d, P::new(288., 12.), "GRAPHIC SCALE", 1.9, NOTE);
}

/// Fit plan, section and elevation at a common scale. If a requested scale
/// would clip the model, use a smaller scale and update the plotted label.
pub fn compose_architectural_sheet(
    doc: &Document,
    bodies: &[BodyMesh],
    opts: &SheetOptions,
) -> Sheet2D {
    let mut d = PlanDrawing2D::default();
    let bb = bodies
        .iter()
        .filter_map(BodyMesh::bbox)
        .reduce(|a, b| a.union(&b))
        .or_else(|| doc.estimate_scene_bbox())
        .unwrap_or(BBox3d {
            min: Vec3d::ZERO,
            max: Vec3d::new(10000., 6000., 3300.),
        });
    let cut_z = if opts.cut_z_mm > bb.min.z + 10. && opts.cut_z_mm < bb.max.z - 10. {
        opts.cut_z_mm
    } else {
        bb.min.z + bb.size().z * 0.45
    };
    let section_y = if opts.section_y_mm > bb.min.y + 50. && opts.section_y_mm < bb.max.y - 50. {
        opts.section_y_mm
    } else {
        bb.center().y
    };
    let mut plan = slice(
        doc,
        bodies,
        &Plane3d::horizontal_at(cut_z),
        true,
        CutMode::FillLoops,
    );
    let (mut low, mut high) = (bb.min.truncate(), bb.max.truncate());
    for l in plan.lines.iter().filter(|l| l.class == LineClass::Symbol) {
        low = low.min(l.a).min(l.b);
        high = high.max(l.a).max(l.b);
    }
    for t in plan.texts.iter().filter(|t| t.layer == "A-ANNO-ROOM") {
        low = low.min(t.position);
        high = high.max(t.position);
    }
    let size = high - low;
    let requested = opts
        .scale_label
        .split_once(':')
        .and_then(|(_, s)| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.);
    // Reserve the third bubble row plus the section marker inside
    // the 210 mm divider, and clear the plan title at y = 282 mm.
    let fit = (size.x / 151.)
        .max(size.y / 88.)
        .max(bb.size().z / 82.)
        .max(1.);
    let scale = requested.filter(|&v| v >= fit).unwrap_or_else(|| {
        [50., 75., 100., 125., 150., 200., 250., 500., 1000.]
            .into_iter()
            .find(|&v| v >= fit)
            .unwrap_or(fit.ceil())
    });
    let scale_label =
        if requested == Some(scale) || requested.is_none() && !opts.scale_label.is_empty() {
            opts.scale_label.clone()
        } else {
            format!("1:{scale}")
        };
    let pv = View::new(P::new(112., 219.), low.midpoint(high), scale);
    let (lo, hi) = (pv.map(low), pv.map(high));
    grid(&mut d, pv, lo, hi, axes(doc, cut_z));
    let cut_y = pv.map(P::Y * section_y).y;
    for t in &mut plan.texts {
        if (pv.map(t.position).y - cut_y).abs() < 2.5 {
            t.position.y += 3.5 * scale
        }
    }
    pv.place(&mut d, plan, Viewport::Plan);
    section_line(&mut d, lo, hi, cut_y);
    let middle = P::new(bb.center().x, bb.center().z);
    let sv = View::new(P::new(305., 227.), middle, scale);
    let sec = slice(
        doc,
        bodies,
        &Plane3d::vertical_y_at(section_y),
        false,
        CutMode::FillLoops,
    );
    sv.place(&mut d, sec, Viewport::Section);
    levels(
        &mut d,
        doc,
        sv,
        sv.map(P::X * bb.min.x).x,
        sv.map(P::X * bb.max.x).x,
        bb.max.z,
    );
    let front = slice_vertical_section(doc, bodies, &Plane3d::vertical_y_at(bb.min.y - 100.));
    let ev = View::new(P::new(109., 85.), middle, scale);
    ev.place(&mut d, front, Viewport::Elevation);
    let ground = ev.map(P::ZERO).y;
    if (39.0..=129.).contains(&ground) {
        d.line(P::new(21., ground), P::new(197., ground), MARK)
    }
    // The section engine's orthonormal view basis and depth clipping also
    // give a hidden-line isometric view when the plane is outside the model.
    let n = Vec3d::new(1., -1., 1.).normalize();
    let plane = Plane3d {
        origin: bb.center() + n * (1. + bb.diagonal()),
        normal: n,
    };
    let iso = slice_vertical_section(doc, bodies, &plane);
    let (a, b) = bounds(iso.polylines.iter().flat_map(|l| l.points.iter().copied()));
    if a.is_finite() && b.is_finite() {
        let size = b - a;
        View::new(
            P::new(311., 85.),
            a.midpoint(b),
            (size.x / 180.).max(size.y / 92.).max(1.),
        )
        .place(&mut d, iso, Viewport::Iso);
    }
    schedule(&mut d, doc, bodies);
    title_block(&mut d, doc, opts, scale, &scale_label);
    d.line(P::new(210., 34.), P::new(210., 290.), FRAME);
    d.line(P::new(7., 146.), P::new(413., 146.), FRAME);
    for (i, (x, y, title)) in [
        (109., 282., format!("Floor Plan ({:+.3}m)", cut_z / 1000.)),
        (311., 282., "Section A-A".into()),
        (109., 138., "South Elevation".into()),
        (311., 138., "Isometric 3D Technical View   /   NTS".into()),
    ]
    .into_iter()
    .enumerate()
    {
        label(
            &mut d,
            P::new(x, y),
            format!("{:02}    /    {title}", i + 1),
            3.25,
            TITLE,
        );
    }
    Sheet2D {
        width_mm: 420.,
        height_mm: 297.,
        drawing: d,
        scale_denominator: scale,
    }
}

pub fn export_sheet_dxf_r2000(sheet: &Sheet2D) -> String {
    crate::dxf::write_drawing(&sheet.drawing, Some((sheet.width_mm, sheet.height_mm)))
}

pub(super) fn dash(layer: &str) -> &'static str {
    match layer {
        GRID => "5 1 0.6 1",
        "A-SECTION" => "10 2 1 2",
        _ => "",
    }
}
fn escaped(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{fffe}' | '\u{ffff}'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
pub(super) fn ring(l: &Polyline2D) -> &[P] {
    let p = l.points.as_slice();
    if p.len() > 2 && p.first() == p.last() {
        &p[..p.len() - 1]
    } else {
        p
    }
}

fn encloses(outer: &[P], p: P) -> bool {
    let mut inside = false;
    for (&a, &b) in outer.iter().zip(outer.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

// Each hatch has one external boundary and its immediate holes. Containment
// also separates disconnected cuts of one element in different sheet views.
pub(super) fn cut_groups(d: &PlanDrawing2D) -> Vec<Vec<&Polyline2D>> {
    let mut groups = std::collections::BTreeMap::new();
    for (i, l) in d.polylines.iter().enumerate() {
        if l.closed
            && l.class == LineClass::Cut
            && ring(l).len() >= 3
            && l.points.iter().all(|p| p.is_finite())
        {
            let key = (&l.layer, l.element_id, if l.layer == MARK { i } else { 0 });
            groups.entry(key).or_insert_with(Vec::new).push(l);
        }
    }
    let mut result: Vec<Vec<&Polyline2D>> = vec![];
    for mut loops in groups.into_values() {
        loops.sort_by(|a, b| polygon_area_2d(ring(b)).total_cmp(&polygon_area_2d(ring(a))));
        let mut owners: Vec<Option<usize>> = Vec::new();
        for (i, &path) in loops.iter().enumerate() {
            let parent = (0..i)
                .rev()
                .find(|&j| encloses(ring(loops[j]), path.points[0]));
            if let Some(group) = parent.and_then(|j| owners[j]) {
                result[group].push(path);
                owners.push(None);
            } else {
                owners.push(Some(result.len()));
                result.push(vec![path]);
            }
        }
    }
    result
}

// Fill paths stay intact. Only the stroke pass removes shared intervals,
// retaining original polylines whenever no interval has been clipped.
pub(super) fn strokes(d: &PlanDrawing2D) -> Vec<std::borrow::Cow<'_, Polyline2D>> {
    use std::borrow::Cow;
    let mut seen = vec![];
    let mut out = vec![];
    for l in &d.polylines {
        if l.points.len() < 2 || !l.points.iter().all(|p| p.is_finite()) {
            continue;
        }
        if l.class != LineClass::Cut || l.layer == MARK {
            out.push(Cow::Borrowed(l));
            continue;
        }
        let mut parts = vec![];
        let mut clipped = false;
        for (&a, &b) in l
            .points
            .iter()
            .zip(l.points.iter().cycle().skip(1))
            .take(l.points.len() - usize::from(!l.closed))
        {
            if a == b {
                continue;
            }
            let visible = crate::slice::remove_coincident((a, b), &seen);
            clipped |= visible.len() != 1
                || visible[0].0.distance(a) > 1e-8
                || visible[0].1.distance(b) > 1e-8;
            parts.extend(visible);
        }
        seen.extend(&parts);
        if clipped {
            for (points, closed) in crate::slice::stitch(parts, vec![]) {
                out.push(Cow::Owned(Polyline2D {
                    points,
                    closed,
                    layer: l.layer.clone(),
                    class: l.class,
                    element_id: l.element_id,
                }));
            }
        } else {
            out.push(Cow::Borrowed(l));
        }
    }
    out
}

pub(super) fn valid_circle(center: P, radius: f64) -> bool {
    center.is_finite()
        && radius.is_finite()
        && radius > 0.
        && (center.abs() + P::splat(2. * radius)).is_finite()
}
pub(super) fn sweep(a: &Arc2D) -> Option<f64> {
    let raw = a.end_deg - a.start_deg;
    if !valid_circle(a.center, a.radius) || !raw.is_finite() || raw.abs() <= 1e-9 {
        return None;
    }
    Some(if raw.abs() >= 360. - 1e-9 {
        360.
    } else {
        raw.rem_euclid(360.)
    })
}
pub(super) fn valid_text(t: &Text2D) -> bool {
    t.position.is_finite() && t.height.is_finite() && t.height > 0. && t.rotation_deg.is_finite()
}
pub fn export_sheet_svg(sheet: &Sheet2D) -> String {
    let (w, h) = (sheet.width_mm, sheet.height_mm);
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}mm" height="{h}mm" viewBox="0 0 {w} {h}"><g transform="translate(0 {h}) scale(1 -1)" fill="none" stroke="#22272b" stroke-linejoin="round">"##
    );
    let d = &sheet.drawing;
    for l in &d.lines {
        if !l.a.is_finite() || !l.b.is_finite() {
            continue;
        }
        let dash = dash(&l.layer);
        let attr = if dash.is_empty() {
            String::new()
        } else {
            format!(" stroke-dasharray=\"{dash}\"")
        };
        writeln!(
            s,
            r#"<line x1="{:.4}" y1="{:.4}" x2="{:.4}" y2="{:.4}" stroke-width="{}"{attr}/>"#,
            l.a.x,
            l.a.y,
            l.b.x,
            l.b.y,
            weight(&l.layer, l.class)
        )
        .unwrap()
    }
    for group in cut_groups(d) {
        s.push_str(r##"<path fill="#22272b" fill-rule="evenodd" stroke="none" d=""##);
        for l in group {
            s.push('M');
            for p in &l.points {
                write!(s, "{:.4},{:.4} ", p.x, p.y).unwrap()
            }
            s.push('Z');
        }
        s.push_str("\"/>\n");
    }
    for l in strokes(d) {
        let tag = if l.closed { "polygon" } else { "polyline" };
        write!(
            s,
            "<{tag} stroke-width=\"{}\" points=\"",
            weight(&l.layer, l.class)
        )
        .unwrap();
        for p in &l.points {
            write!(s, "{:.4},{:.4} ", p.x, p.y).unwrap()
        }
        s.push_str("\"/>\n");
    }
    for c in &d.circles {
        if !valid_circle(c.center, c.radius) {
            continue;
        }
        writeln!(
            s,
            r#"<circle cx="{:.4}" cy="{:.4}" r="{}" stroke-width="0.2" fill="white"/>"#,
            c.center.x, c.center.y, c.radius
        )
        .unwrap()
    }
    for a in &d.arcs {
        let Some(sweep) = sweep(a) else { continue };
        if sweep == 360. {
            writeln!(
                s,
                r#"<circle cx="{:.4}" cy="{:.4}" r="{}" stroke-width="0.22"/>"#,
                a.center.x, a.center.y, a.radius
            )
            .unwrap();
            continue;
        }
        let pt = |deg: f64| a.center + P::from_angle(deg.to_radians()) * a.radius;
        let (p, q) = (pt(a.start_deg), pt(a.end_deg));
        let big = u8::from(sweep > 180.);
        writeln!(
            s,
            r#"<path d="M {:.4} {:.4} A {:.4} {:.4} 0 {big} 1 {:.4} {:.4}" stroke-width="0.22"/>"#,
            p.x, p.y, a.radius, a.radius, q.x, q.y
        )
        .unwrap()
    }
    s.push_str(
        r##"</g><g font-family="Helvetica,Arial,sans-serif" text-anchor="middle" fill="#22272b">"##,
    );
    for t in &d.texts {
        if !valid_text(t) {
            continue;
        }
        let bold = if t.layer == TITLE { 700 } else { 400 };
        writeln!(s,r#"<text transform="translate({:.4} {:.4}) rotate({})" font-weight="{bold}" font-size="{:.4}">{}</text>"#,t.position.x,h-t.position.y,-t.rotation_deg,t.height,escaped(&t.text)).unwrap()
    }
    s.push_str("</g></svg>\n");
    s
}
