use super::*;
use std::fmt::Write;

const LAYERS: [(&str, f64, i32); 12] = [
    ("0", 0.25, 7),
    ("A-WALL-CUT", 0.50, 7),
    ("A-WALL-PROJ", 0.18, 8),
    ("A-OPEN-DOOR", 0.25, 32),
    ("A-OPEN-WIND", 0.25, 4),
    ("A-COLS", 0.35, 7),
    ("A-SLAB", 0.25, 8),
    ("A-ROOF", 0.30, 9),
    ("A-STAIR", 0.20, 7),
    ("A-GRID", 0.13, 1),
    ("A-ANNO-DIMS", 0.18, 3),
    ("A-ANNO-ROOM", 0.13, 7),
];
const SHEET_LAYERS: [(&str, f64, i32); 7] = [
    ("A-SECTION", 0.18, 7),
    ("A-MARK", 0.30, 7),
    ("A-BUBBLE", 0.20, 7),
    ("A-NOTE", 0.18, 7),
    ("A-ISO", 0.13, 7),
    ("A-FRAME", 0.25, 7),
    ("A-TITLE", 0.25, 7),
];
fn escape(s: &str) -> String {
    let mut text = String::new();
    for c in s.encode_utf16() {
        if !(32..=126).contains(&c) || c == 92 || c == 37 {
            if c < 32 {
                text.push(' ')
            } else {
                write!(text, "\\U+{c:04X}").unwrap()
            }
        } else {
            text.push(c as u8 as char)
        }
    }
    text
}
struct Dxf {
    out: String,
    next: u64,
    paper: bool,
}
impl Dxf {
    fn pair(&mut self, k: i32, v: impl std::fmt::Display) {
        writeln!(self.out, "{k}\n{v}").unwrap()
    }
    fn point(&mut self, k: i32, p: Vec2d) {
        self.pair(k, p.x);
        self.pair(k + 10, p.y);
        self.pair(k + 20, 0)
    }
    fn record(&mut self, kind: &str, owner: u64) -> u64 {
        let handle = self.next;
        self.next += 1;
        self.pair(0, kind);
        self.pair(5, format_args!("{handle:X}"));
        self.pair(330, format_args!("{owner:X}"));
        handle
    }
    fn section(&mut self, name: &str) {
        self.pair(0, "SECTION");
        self.pair(2, name)
    }
    fn table(&mut self, name: &str, size: usize) -> u64 {
        // TABLE names precede the handle in the R2000 group sequence.
        let id = self.next;
        self.next += 1;
        self.pair(0, "TABLE");
        self.pair(2, name);
        self.pair(5, format_args!("{id:X}"));
        self.pair(330, 0);
        self.pair(100, "AcDbSymbolTable");
        self.pair(70, size);
        id
    }
    fn symbol(&mut self, kind: &str, owner: u64, class: &str, name: &str) -> u64 {
        // Reserve the conventional model/paper handles and the low
        // control-object range synthesized by LibreDWG.
        let id = match name {
            "*Model_Space" | "*Paper_Space" => {
                let id = if name == "*Model_Space" { 0x1f } else { 0x1b };
                self.pair(0, kind);
                self.pair(5, format_args!("{id:X}"));
                self.pair(330, format_args!("{owner:X}"));
                id
            }
            _ => self.record(kind, owner),
        };
        self.pair(100, "AcDbSymbolTableRecord");
        self.pair(100, class);
        self.pair(2, name);
        self.pair(70, 0);
        id
    }
    fn entity(&mut self, kind: &str, owner: u64, layer: &str, class: &str) {
        self.record(kind, owner);
        self.pair(100, "AcDbEntity");
        self.pair(
            8,
            if LAYERS.iter().any(|(name, ..)| *name == layer)
                || self.paper && SHEET_LAYERS.iter().any(|(name, ..)| *name == layer)
            {
                layer
            } else {
                "0"
            },
        );
        self.pair(100, class);
    }
    fn line(&mut self, owner: u64, layer: &str, a: Vec2d, b: Vec2d) {
        self.entity("LINE", owner, layer, "AcDbLine");
        self.point(10, a);
        self.point(11, b)
    }
}
/// R2000 ASCII. Model space is world-aligned at elevation zero, in millimeters.
/// The returned string is LF-delimited, including a final newline after EOF.
pub fn export_dxf_r2000(drawing: &PlanDrawing2D) -> String {
    write_drawing(drawing, None)
}
pub(super) fn write_drawing(drawing: &PlanDrawing2D, paper: Option<(f64, f64)>) -> String {
    let mut w = Dxf {
        out: String::new(),
        next: 0x31,
        paper: paper.is_some(),
    };
    w.section("CLASSES");
    w.pair(0, "ENDSEC");
    w.section("TABLES");
    let table = w.table("LTYPE", 4);
    for name in ["BYBLOCK", "BYLAYER", "CONTINUOUS", "DASHED"] {
        w.symbol("LTYPE", table, "AcDbLinetypeTableRecord", name);
        w.pair(3, name);
        w.pair(72, 65);
        if name == "DASHED" {
            if paper.is_some() {
                w.pair(73, 4);
                w.pair(40, 7.6);
                for dash in [5., -1., 0.6, -1.] {
                    w.pair(49, dash);
                    w.pair(74, 0)
                }
                continue;
            }
            w.pair(73, 2);
            w.pair(40, 300.);
            for dash in [200., -100.] {
                w.pair(49, dash);
                w.pair(74, 0);
            }
        } else {
            w.pair(73, 0);
            w.pair(40, 0);
        }
    }
    w.pair(0, "ENDTAB");
    let extra = if paper.is_some() {
        &SHEET_LAYERS[..]
    } else {
        &[]
    };
    let table = w.table("LAYER", LAYERS.len() + extra.len());
    for &(layer, weight, color) in LAYERS.iter().chain(extra) {
        w.symbol("LAYER", table, "AcDbLayerTableRecord", layer);
        w.pair(62, color);
        w.pair(
            6,
            if layer == "A-GRID" || layer == "A-SECTION" {
                "DASHED"
            } else {
                "CONTINUOUS"
            },
        );
        w.pair(290, 1);
        w.pair(370, snap_mm_to_dxf_370(weight));
    }
    w.pair(0, "ENDTAB");
    let table = w.table("STYLE", 2);
    for (name, font) in [
        ("Standard", "txt.shx"),
        ("MRARCH_CJK", "NotoSansSC-Regular.ttf"),
    ] {
        w.symbol("STYLE", table, "AcDbTextStyleTableRecord", name);
        w.pair(40, 0);
        w.pair(41, 1);
        w.pair(50, 0);
        w.pair(71, 0);
        w.pair(42, 2.5);
        w.pair(3, font);
        w.pair(4, "");
        if name == "MRARCH_CJK" {
            w.pair(1001, "ACAD");
            w.pair(1000, "Noto Sans SC");
            w.pair(1071, 0);
        }
    }
    w.pair(0, "ENDTAB");
    let table = w.table("APPID", 1);
    w.symbol("APPID", table, "AcDbRegAppTableRecord", "ACAD");
    w.pair(0, "ENDTAB");
    let table = w.table("BLOCK_RECORD", 2);
    let blocks = ["*Model_Space", "*Paper_Space"].map(|name| {
        (
            w.symbol("BLOCK_RECORD", table, "AcDbBlockTableRecord", name),
            name,
        )
    });
    let model = blocks[0].0;
    w.pair(0, "ENDTAB");
    w.pair(0, "ENDSEC");
    w.section("BLOCKS");
    for (owner, name) in blocks {
        w.entity("BLOCK", owner, "0", "AcDbBlockBegin");
        w.pair(2, name);
        w.pair(70, 0);
        w.point(10, Vec2d::ZERO);
        w.pair(3, name);
        w.pair(1, "");
        w.entity("ENDBLK", owner, "0", "AcDbBlockEnd");
    }
    w.pair(0, "ENDSEC");
    w.section("ENTITIES");
    let mut extents: Option<(Vec2d, Vec2d)> = None;
    let mut add =
        |p: Vec2d| extents = Some(extents.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
    if paper.is_some() {
        for group in sheet::cut_groups(drawing) {
            w.entity("HATCH", model, &group[0].layer, "AcDbHatch");
            w.point(10, Vec2d::ZERO);
            w.pair(210, 0);
            w.pair(220, 0);
            w.pair(230, 1);
            w.pair(2, "SOLID");
            w.pair(70, 1);
            w.pair(71, 0);
            w.pair(91, group.len());
            for (i, line) in group.into_iter().enumerate() {
                let p = sheet::ring(line);
                w.pair(92, if i == 0 { 3 } else { 2 });
                w.pair(72, 0);
                w.pair(73, 1);
                w.pair(93, p.len());
                for v in p {
                    w.pair(10, v.x);
                    w.pair(20, v.y)
                }
                w.pair(97, 0);
            }
            w.pair(75, 0);
            w.pair(76, 1);
            w.pair(98, 0);
        }
    }
    let strokes = if paper.is_some() {
        sheet::strokes(drawing)
    } else {
        drawing
            .polylines
            .iter()
            .map(std::borrow::Cow::Borrowed)
            .collect()
    };
    for line in strokes {
        let p = sheet::ring(&line);
        if p.len() < 2 || p.iter().any(|p| !p.is_finite()) {
            continue;
        }
        for &v in p {
            add(v)
        }
        if p.len() == 2 {
            w.line(model, &line.layer, p[0], p[1]);
            continue;
        }
        w.entity("LWPOLYLINE", model, &line.layer, "AcDbPolyline");
        w.pair(90, p.len());
        w.pair(70, i32::from(line.closed));
        for v in p {
            w.pair(10, v.x);
            w.pair(20, v.y)
        }
    }
    for l in &drawing.lines {
        if l.a.is_finite() && l.b.is_finite() {
            w.line(model, &l.layer, l.a, l.b);
            add(l.a);
            add(l.b);
        }
    }
    for a in &drawing.arcs {
        let Some(sweep) = sheet::sweep(a) else {
            continue;
        };
        w.entity(
            if sweep == 360. { "CIRCLE" } else { "ARC" },
            model,
            &a.layer,
            "AcDbCircle",
        );
        w.point(10, a.center);
        w.pair(40, a.radius);
        if sweep != 360. {
            w.pair(100, "AcDbArc");
            w.pair(50, a.start_deg);
            w.pair(51, a.end_deg);
        }
        add(a.center - Vec2d::splat(a.radius));
        add(a.center + Vec2d::splat(a.radius));
    }
    for c in &drawing.circles {
        if !sheet::valid_circle(c.center, c.radius) {
            continue;
        }
        w.entity("CIRCLE", model, &c.layer, "AcDbCircle");
        w.point(10, c.center);
        w.pair(40, c.radius);
        add(c.center - Vec2d::splat(c.radius));
        add(c.center + Vec2d::splat(c.radius));
    }
    for t in &drawing.texts {
        if !sheet::valid_text(t) {
            continue;
        }
        w.entity("TEXT", model, &t.layer, "AcDbText");
        w.point(10, t.position);
        w.pair(40, t.height);
        w.pair(1, escape(&t.text));
        w.pair(50, t.rotation_deg);
        w.pair(
            7,
            if t.text.is_ascii() {
                "Standard"
            } else {
                "MRARCH_CJK"
            },
        );
        w.pair(72, 1);
        w.point(11, t.position);
        w.pair(100, "AcDbText");
        w.pair(73, 0);
        add(t.position);
    }
    w.pair(0, "ENDSEC");
    w.section("OBJECTS");
    let root = w.record("DICTIONARY", 0);
    w.pair(100, "AcDbDictionary");
    w.pair(281, 1);
    w.pair(3, "ACAD_GROUP");
    let groups = w.next;
    w.pair(350, format_args!("{groups:X}"));
    w.record("DICTIONARY", root);
    w.pair(100, "AcDbDictionary");
    w.pair(281, 1);
    w.pair(0, "ENDSEC");
    w.pair(0, "EOF");
    let mut header = Dxf {
        out: String::new(),
        next: 0,
        paper: paper.is_some(),
    };
    header.section("HEADER");
    header.pair(9, "$ACADVER");
    header.pair(1, "AC1015");
    header.pair(9, "$DWGCODEPAGE");
    header.pair(3, "ANSI_1252");
    header.pair(9, "$HANDSEED");
    header.pair(5, format_args!("{:X}", w.next));
    header.pair(9, "$INSUNITS");
    header.pair(70, 4);
    header.pair(9, "$MEASUREMENT");
    header.pair(70, 1);
    if let Some((width, height)) = paper {
        extents = Some((Vec2d::ZERO, Vec2d::new(width, height)));
        header.pair(9, "$LIMMIN");
        header.pair(10, 0);
        header.pair(20, 0);
        header.pair(9, "$LIMMAX");
        header.pair(10, width);
        header.pair(20, height);
    }
    if let Some((lo, hi)) = extents {
        header.pair(9, "$EXTMIN");
        header.point(10, lo);
        header.pair(9, "$EXTMAX");
        header.point(10, hi);
    }
    header.pair(0, "ENDSEC");
    header.out + &w.out
}
