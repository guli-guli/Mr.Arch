//! Self-contained PDF 1.4 with standard Type 1 fonts. Content coordinates
//! remain in paper mm until a single points-per-mm transform on the page.
use super::*;
use std::fmt::Write;
const PT: f64 = 72. / 25.4;

fn win_ansi(text: &str) -> String {
    let s = text
        .replace("岚·建筑设计 (Mist Architect)", "Mist Architect")
        .replace("Mist Architect · 岚·建筑设计", "Mist Architect")
        .replace("岚·建筑设计", "Mist Architect")
        .replace("云栖庭院茶亭", "Courtyard Tea Pavilion")
        .replace("茶室", "Tea room")
        .replace("岚", "Mist Architect")
        .replace(['–', '—'], "-");
    let mut result = String::new();
    let mut unknown = false;
    for c in s.chars() {
        if c as u32 <= 255 {
            result.push(if c.is_control() { ' ' } else { c });
            unknown = false;
        } else if !unknown {
            result.push_str("[label]");
            unknown = true;
        }
    }
    result
}
fn text(out: &mut String, t: &Text2D) {
    if !sheet::valid_text(t) {
        return;
    }
    let s = win_ansi(&t.text);
    let font = if t.layer == "A-TITLE" { "F2" } else { "F1" };
    let width: f64 = s
        .chars()
        .map(|c| match c {
            'i' | 'l' | 'I' | '.' | ',' | ' ' | ':' | '/' | '!' => 0.27,
            'm' | 'M' | 'W' | 'w' => 0.85,
            'f' | 't' | 'r' | '(' | ')' | '-' => 0.33,
            'A'..='Z' => 0.68,
            _ => 0.55,
        })
        .sum();
    // Refit expanded fallback labels to the paper width reserved by fitted().
    let height = if s == t.text {
        t.height
    } else {
        t.height * (sheet::label_units(&t.text).max(1.) / width.max(1.)).min(1.)
    };
    let mut escaped = String::new();
    for c in s.chars() {
        match c {
            '\\' | '(' | ')' => {
                escaped.push('\\');
                escaped.push(c);
            }
            // Three-digit octal preserves WinAnsi bytes and ASCII PDF offsets.
            '\u{a0}'..='\u{ff}' => write!(escaped, "\\{:03o}", c as u8).unwrap(),
            _ => escaped.push(c),
        }
    }
    let (sin, cos) = t.rotation_deg.to_radians().sin_cos();
    let p = t.position - Vec2d::new(cos, sin) * (height * width / 2.);
    if !p.is_finite() {
        return;
    }
    writeln!(
        out,
        "BT /{font} {:.5} Tf {cos:.6} {sin:.6} {:.6} {cos:.6} {:.5} {:.5} Tm ({escaped}) Tj ET",
        height, -sin, p.x, p.y
    )
    .unwrap();
}
// Standard cubic approximation, at most a quarter-turn per segment.
fn arc(out: &mut String, c: Vec2d, r: f64, start: f64, sweep: f64) {
    let count = (sweep / 90.).ceil() as usize;
    let step = sweep.to_radians() / count as f64;
    let k = 4. / 3. * (step / 4.).tan();
    let mut a = Vec2d::from_angle(start.to_radians()) * r;
    writeln!(out, "{:.5} {:.5} m", c.x + a.x, c.y + a.y).unwrap();
    for i in 1..=count {
        let b = Vec2d::from_angle(start.to_radians() + step * i as f64) * r;
        let p = c + a + a.perp() * k;
        let q = c + b - b.perp() * k;
        let end = c + b;
        writeln!(
            out,
            "{:.5} {:.5} {:.5} {:.5} {:.5} {:.5} c",
            p.x, p.y, q.x, q.y, end.x, end.y
        )
        .unwrap();
        a = b;
    }
}
fn path(out: &mut String, l: &Polyline2D) {
    for (i, p) in l.points.iter().enumerate() {
        write!(
            out,
            "{:.5} {:.5} {} ",
            p.x,
            p.y,
            if i == 0 { "m" } else { "l" }
        )
        .unwrap();
    }
    if l.closed {
        out.push_str("h ")
    }
}
fn content(sheet: &Sheet2D) -> String {
    let mut out = format!("q\n{PT:.10} 0 0 {PT:.10} 0 0 cm\n1 j 0.14 G 0.14 g\n");
    let d = &sheet.drawing;
    for l in &d.lines {
        if !l.a.is_finite() || !l.b.is_finite() {
            continue;
        }
        writeln!(
            out,
            "[{}] 0 d {} w {:.5} {:.5} m {:.5} {:.5} l S",
            sheet::dash(&l.layer),
            sheet::weight(&l.layer, l.class),
            l.a.x,
            l.a.y,
            l.b.x,
            l.b.y
        )
        .unwrap()
    }
    out.push_str("[] 0 d\n");
    for group in sheet::cut_groups(d) {
        for l in group {
            path(&mut out, l)
        }
        out.push_str("f*\n");
    }
    for l in sheet::strokes(d) {
        writeln!(out, "{} w", sheet::weight(&l.layer, l.class)).unwrap();
        path(&mut out, &l);
        out.push_str("S\n");
    }
    for c in &d.circles {
        if !sheet::valid_circle(c.center, c.radius) {
            continue;
        }
        out.push_str("q 1 g 0.2 w\n");
        arc(&mut out, c.center, c.radius, 0., 360.);
        out.push_str("h B Q\n");
    }
    for a in &d.arcs {
        let Some(sweep) = sheet::sweep(a) else {
            continue;
        };
        out.push_str("0.22 w\n");
        arc(&mut out, a.center, a.radius, a.start_deg, sweep);
        if sweep == 360. {
            out.push_str("h S\n");
        } else {
            out.push_str("S\n");
        }
    }
    for t in &d.texts {
        text(&mut out, t)
    }
    out.push_str("Q\n");
    out
}
pub fn export_sheet_pdf(sheet: &Sheet2D) -> Vec<u8> {
    let stream = content(sheet);
    let objects=[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.6} {:.6}] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>",sheet.width_mm*PT,sheet.height_mm*PT),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}endstream",stream.len())
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = vec![];
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{obj}\nendobj", i + 1).unwrap();
    }
    let start = pdf.len();
    let size = offsets.len() + 1;
    writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap()
    }
    writeln!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )
    .unwrap();
    pdf.into_bytes()
}
