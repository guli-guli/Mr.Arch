//! Viewport-first native desktop Studio UI for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Layout & interaction safeguards:
//! - Viewport-first chrome (>= 80% canvas) with cached `Arc<ClippedScene>`
//! - Top Rhino Command Bar with focus-gated autocomplete dropdown, Rhino aliases, coordinate readout & quick chips
//! - Left SketchUp Tool Strip (`Select`, `Wall`, `Rect`, `Push/Pull`, `Window`, `Door`, `Slab`, `Column`, `Roof`, `Section`, `Orbit`)
//! - Bottom-right VCB Dimension HUD supporting comma pairs (`6000,4000`, `,4000`), imperial/CJK suffixes, and `Document::amend_last_op`
//! - Zero shortcut conflicts: `Alt+1..4` switches NPR styles; `Cmd+Z`/`Space`/`W`/`R`/`P`/`V` gated on `!text_input_focused`
//! - Push-to-Talk Voice (`V`) HUD with interactive text utterance bar
//! - Live Section Cut Slider (`Off` / `Z-Cut Plan` / `Y-Cut Section`) without dirtying clean documents
//! - Cancel-safe Export PNG / SVG preserving interactive orthographic zoom
//! - Collapsible bottom Node Graph (GH) Visual Canvas Drawer with idempotent `bake_manifest` baking
//! - Live `.mrarch.json` file-watch poller with paired `(nonce, digest)` self-save suppression & conflict guard

use crate::graph_drawer::GraphCanvasState;
use crate::viewport_gl::{ViewportFrameData, ViewportGlRenderer};
use crate::watch::{
    hash_bytes, load_document_with_snapshot, probe_file, reconcile_selection, FileWatcher,
    WatchEvent,
};
use eframe::egui::{self, Align2, Color32, CornerRadius, Key, Pos2, Rect, Sense, Stroke, Vec2};
use mrarch_core::{
    parse_length_mm, BimElement, BodyMesh, CameraPreset, CommandExecutor, DeltaReport, Document,
    ElementCategory, ElementId, NprStyle, Op, OpeningKind, RoofKind, SectionPlane, Tessellator,
    Vec2d, Vec3d, WallJustification,
};
use mrarch_render::{
    clip_bodies_for_render, render_png, render_svg, CameraState, ClippedScene, RenderError,
    RenderOptions,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Minimalist SketchUp-inspired architectural tool strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTool {
    Select,
    Wall,
    Rect,
    PushPull,
    Window,
    Door,
    Slab,
    Column,
    Roof,
    Section,
    Orbit,
}

impl ActiveTool {
    pub fn all() -> &'static [ActiveTool] {
        &[
            ActiveTool::Select,
            ActiveTool::Wall,
            ActiveTool::Rect,
            ActiveTool::PushPull,
            ActiveTool::Window,
            ActiveTool::Door,
            ActiveTool::Slab,
            ActiveTool::Column,
            ActiveTool::Roof,
            ActiveTool::Section,
            ActiveTool::Orbit,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            ActiveTool::Select => "Select",
            ActiveTool::Wall => "Wall",
            ActiveTool::Rect => "Rect",
            ActiveTool::PushPull => "Push/Pull",
            ActiveTool::Window => "Window",
            ActiveTool::Door => "Door",
            ActiveTool::Slab => "Slab",
            ActiveTool::Column => "Column",
            ActiveTool::Roof => "Roof",
            ActiveTool::Section => "Section",
            ActiveTool::Orbit => "Orbit",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            ActiveTool::Select => "⌖",
            ActiveTool::Wall => "▬",
            ActiveTool::Rect => "▭",
            ActiveTool::PushPull => "⬆",
            ActiveTool::Window => "⊞",
            ActiveTool::Door => "▯",
            ActiveTool::Slab => "⬓",
            ActiveTool::Column => "▮",
            ActiveTool::Roof => "⌂",
            ActiveTool::Section => "✂",
            ActiveTool::Orbit => "⟳",
        }
    }
}

/// Active inference axis lock displayed in the bottom-right VCB HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisLock {
    #[default]
    Free,
    X,
    Y,
    Z,
}

impl AxisLock {
    pub fn badge(self) -> (&'static str, Color32) {
        match self {
            AxisLock::Free => ("FREE", Color32::from_rgb(132, 138, 148)),
            AxisLock::X => ("LOCK X", Color32::from_rgb(220, 78, 66)),
            AxisLock::Y => ("LOCK Y", Color32::from_rgb(76, 175, 112)),
            AxisLock::Z => ("LOCK Z", Color32::from_rgb(74, 144, 226)),
        }
    }
}

/// Live architectural section plane mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SectionMode {
    #[default]
    Off,
    ZCutPlan,
    YCutSection,
}

impl SectionMode {
    pub fn label(self) -> &'static str {
        match self {
            SectionMode::Off => "Off",
            SectionMode::ZCutPlan => "Z-Cut Plan",
            SectionMode::YCutSection => "Y-Cut Section",
        }
    }
}

/// Headless-testable keyboard event abstraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioKey {
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Space,
    KeyW,
    KeyR,
    KeyP,
    KeyV,
    KeyZ,
    KeyS,
    Enter,
    Escape,
    Backspace,
    ArrowRight,
    ArrowLeft,
    ArrowUp,
}

/// Rhino command autocomplete catalog including short CAD aliases.
pub const COMMAND_CATALOG: &[(&str, &str)] = &[
    (
        "WA",
        "WA <x1,y1> <x2,y2|@len<deg> [height] — Add BIM wall (alias)",
    ),
    (
        "REC",
        "REC <x,y> <width> <depth> [height] — Add 4-wall rectangular enclosure",
    ),
    (
        "WIN",
        "WIN <wall_id> [width] [height] [sill] — Place window in host wall",
    ),
    (
        "DR",
        "DR <wall_id> [width] [height] — Place door in host wall",
    ),
    ("SL", "SL <w> <d> [thickness] — Add floor slab (alias)"),
    (
        "COL",
        "COL <x,y> [size] [height] — Add structural column (alias)",
    ),
    (
        "COLGRID",
        "COLGRID <nx> <ny> <dx> <dy> — Add structural column grid",
    ),
    ("RF", "RF <w> <d> [pitch_deg] — Add gable roof (alias)"),
    ("ST", "ST <x1,y1> <x2,y2> [width] [rise] — Add stair flight"),
    ("RM", "RM <name> <w> <d> — Add room tag boundary"),
    ("BOX", "BOX <w> <d> <h> — Add direct massing solid"),
    ("M", "M <id> <dx,dy> — Move selected element"),
    ("RO", "RO <id> <deg> — Rotate selected element"),
    ("DEL", "DEL <id> — Delete element by ID"),
    ("SEL", "SEL <id...> — Set active selection"),
    ("SEC", "SEC off | z <mm> | y <mm> — Set section cut (alias)"),
    ("STORY", "STORY <name> <height> — Add building story"),
    ("wall", "wall <x1> <y1> <x2> <y2> [height] — Add BIM wall"),
    (
        "slab",
        "slab <w> <d> [thickness] — Add rectangular floor slab",
    ),
    (
        "column",
        "column <x> <y> [size] [height] — Add structural column",
    ),
    ("roof", "roof <w> <d> [pitch_deg] — Add gable roof"),
    ("box", "box <w> <d> <h> — Add direct massing solid"),
    (
        "section",
        "section off | z <mm> | y <mm> — Toggle live section cut",
    ),
    ("demo", "demo — Load minimalist courtyard pavilion massing"),
    ("undo", "undo — Undo last document transaction"),
    ("redo", "redo — Redo undone transaction"),
    ("fit", "fit — Fit camera cleanly to scene bounds"),
];

/// Standalone fallback `Tessellator` converting BIM elements into clean `BodyMesh`es
/// (including wall openings with translucent glazing panes and pitched gable roofs)
/// so `mrarch-app` renders realistic geometry before Step 6 wires `mrarch-kernel`.
#[derive(Debug, Default)]
pub struct DefaultTessellator;

impl Tessellator for DefaultTessellator {
    fn tessellate_document(&self, doc: &Document) -> Vec<BodyMesh> {
        let mut meshes = Vec::new();
        for el in doc.elements.values() {
            match el {
                BimElement::Wall {
                    id,
                    name,
                    story_id,
                    start,
                    end,
                    thickness_mm,
                    height_mm,
                    base_offset_mm,
                    ..
                } => {
                    let z0 = doc.story_elevation(*story_id) + base_offset_mm;
                    let z1 = z0 + height_mm;
                    let dir = *end - *start;
                    let len = dir.length();
                    if len < 1.0 {
                        continue;
                    }
                    let u = dir / len;
                    let n_half = Vec2d::new(-u.y, u.x) * (*thickness_mm * 0.5);

                    // Collect hosted openings along this wall span
                    let mut openings: Vec<(ElementId, &str, f64, f64, f64, f64, OpeningKind)> = doc
                        .elements
                        .values()
                        .filter_map(|cand| match cand {
                            BimElement::Opening {
                                id: oid,
                                name: oname,
                                host_wall_id,
                                offset_along_mm,
                                width_mm,
                                height_mm: oh,
                                sill_height_mm,
                                opening_kind,
                                ..
                            } if *host_wall_id == *id => {
                                let u0 = (offset_along_mm - width_mm * 0.5).clamp(0.0, len);
                                let u1 = (offset_along_mm + width_mm * 0.5).clamp(0.0, len);
                                let oz0 = (z0 + sill_height_mm).clamp(z0, z1);
                                let oz1 = (oz0 + oh).clamp(oz0, z1);
                                if u1 - u0 > 1.0 && oz1 - oz0 > 1.0 {
                                    Some((*oid, oname.as_str(), u0, u1, oz0, oz1, *opening_kind))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        })
                        .collect();
                    openings.sort_by(|a, b| a.2.total_cmp(&b.2));

                    if openings.is_empty() {
                        let pts = [
                            *start - n_half,
                            *end - n_half,
                            *end + n_half,
                            *start + n_half,
                        ];
                        meshes.push(extruded_quad_mesh(
                            *id,
                            name,
                            ElementCategory::Wall,
                            [234, 231, 224, 255],
                            pts,
                            z0,
                            z1,
                        ));
                    } else {
                        let mut cursor_u = 0.0_f64;
                        for (oid, oname, u0, u1, oz0, oz1, kind) in openings {
                            let seg_start = u0.max(cursor_u);
                            if seg_start > cursor_u + 1.0 {
                                let p0 = *start + u * cursor_u;
                                let p1 = *start + u * seg_start;
                                meshes.push(extruded_quad_mesh(
                                    *id,
                                    name,
                                    ElementCategory::Wall,
                                    [234, 231, 224, 255],
                                    [p0 - n_half, p1 - n_half, p1 + n_half, p0 + n_half],
                                    z0,
                                    z1,
                                ));
                            }
                            if u1 > seg_start + 1.0 {
                                let p0 = *start + u * seg_start;
                                let p1 = *start + u * u1;
                                // Sill below opening
                                if oz0 > z0 + 1.0 {
                                    meshes.push(extruded_quad_mesh(
                                        *id,
                                        name,
                                        ElementCategory::Wall,
                                        [234, 231, 224, 255],
                                        [p0 - n_half, p1 - n_half, p1 + n_half, p0 + n_half],
                                        z0,
                                        oz0,
                                    ));
                                }
                                // Lintel above opening
                                if z1 > oz1 + 1.0 {
                                    meshes.push(extruded_quad_mesh(
                                        *id,
                                        name,
                                        ElementCategory::Wall,
                                        [234, 231, 224, 255],
                                        [p0 - n_half, p1 - n_half, p1 + n_half, p0 + n_half],
                                        oz1,
                                        z1,
                                    ));
                                }
                                // Translucent glazing pane for windows
                                if kind == OpeningKind::Window {
                                    let glass_half = Vec2d::new(-u.y, u.x) * 20.0;
                                    meshes.push(extruded_quad_mesh(
                                        oid,
                                        oname,
                                        ElementCategory::Glazing,
                                        [180, 212, 232, 160],
                                        [
                                            p0 - glass_half,
                                            p1 - glass_half,
                                            p1 + glass_half,
                                            p0 + glass_half,
                                        ],
                                        oz0,
                                        oz1,
                                    ));
                                }
                                cursor_u = u1;
                            }
                        }
                        if len > cursor_u + 1.0 {
                            let p0 = *start + u * cursor_u;
                            let p1 = *end;
                            meshes.push(extruded_quad_mesh(
                                *id,
                                name,
                                ElementCategory::Wall,
                                [234, 231, 224, 255],
                                [p0 - n_half, p1 - n_half, p1 + n_half, p0 + n_half],
                                z0,
                                z1,
                            ));
                        }
                    }
                }
                BimElement::Slab {
                    id,
                    name,
                    story_id,
                    outer_loop,
                    thickness_mm,
                    offset_mm,
                    ..
                } => {
                    if let Some((min_xy, max_xy)) = loop_bounds(outer_loop) {
                        let z1 = doc.story_elevation(*story_id) + offset_mm;
                        let z0 = z1 - thickness_mm;
                        meshes.push(BodyMesh::from_box(
                            *id,
                            name.clone(),
                            ElementCategory::Slab,
                            [226, 222, 214, 255],
                            Vec3d::new(min_xy.x, min_xy.y, z0),
                            Vec3d::new(max_xy.x, max_xy.y, z1),
                        ));
                    }
                }
                BimElement::Column {
                    id,
                    name,
                    story_id,
                    center,
                    width_mm,
                    depth_mm,
                    height_mm,
                    ..
                } => {
                    let z0 = doc.story_elevation(*story_id);
                    let hw = width_mm * 0.5;
                    let hd = depth_mm * 0.5;
                    meshes.push(BodyMesh::from_box(
                        *id,
                        name.clone(),
                        ElementCategory::Column,
                        [216, 212, 204, 255],
                        Vec3d::new(center.x - hw, center.y - hd, z0),
                        Vec3d::new(center.x + hw, center.y + hd, z0 + height_mm),
                    ));
                }
                BimElement::Roof {
                    id,
                    name,
                    footprint,
                    thickness_mm,
                    base_elevation_mm,
                    roof_kind,
                    ..
                } => {
                    if let Some((min_xy, max_xy)) = loop_bounds(footprint) {
                        match roof_kind {
                            RoofKind::Gable {
                                pitch_deg,
                                ridge_along_x,
                                overhang_mm,
                            } if *pitch_deg > 1.0 => {
                                let ov = overhang_mm.max(0.0);
                                meshes.push(gable_roof_mesh(
                                    *id,
                                    name,
                                    Vec2d::new(min_xy.x - ov, min_xy.y - ov),
                                    Vec2d::new(max_xy.x + ov, max_xy.y + ov),
                                    *base_elevation_mm,
                                    *thickness_mm,
                                    *pitch_deg,
                                    *ridge_along_x,
                                ));
                            }
                            _ => {
                                meshes.push(BodyMesh::from_box(
                                    *id,
                                    name.clone(),
                                    ElementCategory::Roof,
                                    [201, 167, 125, 255],
                                    Vec3d::new(
                                        min_xy.x - 300.0,
                                        min_xy.y - 300.0,
                                        *base_elevation_mm,
                                    ),
                                    Vec3d::new(
                                        max_xy.x + 300.0,
                                        max_xy.y + 300.0,
                                        base_elevation_mm + thickness_mm,
                                    ),
                                ));
                            }
                        }
                    }
                }
                BimElement::Stair {
                    id,
                    name,
                    story_id,
                    start,
                    end,
                    width_mm,
                    total_rise_mm,
                    ..
                } => {
                    let z0 = doc.story_elevation(*story_id);
                    let min_x = start.x.min(end.x);
                    let max_x = start.x.max(end.x).max(min_x + 300.0);
                    let min_y = start.y.min(end.y);
                    let max_y = (start.y.max(end.y)).max(min_y + width_mm);
                    meshes.push(BodyMesh::from_box(
                        *id,
                        name.clone(),
                        ElementCategory::Stair,
                        [218, 214, 206, 255],
                        Vec3d::new(min_x, min_y, z0),
                        Vec3d::new(max_x, max_y, z0 + total_rise_mm),
                    ));
                }
                BimElement::DirectSolid { mesh, .. } => {
                    meshes.push(mesh.clone());
                }
                BimElement::NurbsSurface { .. }
                | BimElement::Opening { .. }
                | BimElement::Room { .. } => {}
            }
        }
        meshes
    }
}

fn loop_bounds(pts: &[Vec2d]) -> Option<(Vec2d, Vec2d)> {
    let first = *pts.first()?;
    let mut mn = first;
    let mut mx = first;
    for &p in &pts[1..] {
        mn = mn.min(p);
        mx = mx.max(p);
    }
    Some((mn, mx))
}

#[allow(clippy::too_many_arguments)]
fn gable_roof_mesh(
    element_id: u64,
    name: &str,
    min_xy: Vec2d,
    max_xy: Vec2d,
    base_z: f64,
    thickness_mm: f64,
    pitch_deg: f64,
    ridge_along_x: bool,
) -> BodyMesh {
    use mrarch_core::{EdgeKind, FacePolygon, FeatureEdge};

    let span = if ridge_along_x {
        (max_xy.y - min_xy.y).max(200.0)
    } else {
        (max_xy.x - min_xy.x).max(200.0)
    };
    let rise = (span * 0.5) * pitch_deg.clamp(1.0, 60.0).to_radians().tan();
    let mid_x = (min_xy.x + max_xy.x) * 0.5;
    let mid_y = (min_xy.y + max_xy.y) * 0.5;
    let z_eave = base_z;
    let z_ridge = base_z + rise + thickness_mm * 0.5;

    let (p0, p1, p2, p3, r0, r1) = if ridge_along_x {
        (
            Vec3d::new(min_xy.x, min_xy.y, z_eave),
            Vec3d::new(max_xy.x, min_xy.y, z_eave),
            Vec3d::new(max_xy.x, max_xy.y, z_eave),
            Vec3d::new(min_xy.x, max_xy.y, z_eave),
            Vec3d::new(min_xy.x, mid_y, z_ridge),
            Vec3d::new(max_xy.x, mid_y, z_ridge),
        )
    } else {
        (
            Vec3d::new(min_xy.x, min_xy.y, z_eave),
            Vec3d::new(min_xy.x, max_xy.y, z_eave),
            Vec3d::new(max_xy.x, max_xy.y, z_eave),
            Vec3d::new(max_xy.x, min_xy.y, z_eave),
            Vec3d::new(mid_x, min_xy.y, z_ridge),
            Vec3d::new(mid_x, max_xy.y, z_ridge),
        )
    };

    let mut vertices = Vec::new();
    let mut normals = Vec::new();
    let mut triangles = Vec::new();
    let mut faces = Vec::new();

    let mut push_poly = |fid: usize, pts: Vec<Vec3d>| {
        if pts.len() < 3 {
            return;
        }
        let n = (pts[1] - pts[0])
            .cross(pts[2] - pts[0])
            .normalize_or(Vec3d::Z);
        let base = vertices.len() as u32;
        for &pt in &pts {
            vertices.push(pt);
            normals.push(n);
        }
        for i in 1..(pts.len() - 1) {
            triangles.push([base, base + i as u32, base + (i + 1) as u32]);
        }
        faces.push(FacePolygon {
            id: fid,
            outer_loop: pts,
            holes: Vec::new(),
            normal: n,
            category: ElementCategory::Roof,
            internal_contact: false,
        });
    };

    // Bottom, two pitched slopes, two gable triangles
    push_poly(0, vec![p0, p3, p2, p1]);
    push_poly(1, vec![p0, p1, r1, r0]);
    push_poly(2, vec![p2, p3, r0, r1]);
    push_poly(3, vec![p0, r0, p3]);
    push_poly(4, vec![p1, p2, r1]);

    let n_bot = faces[0].normal;
    let n_s1 = faces[1].normal;
    let n_s2 = faces[2].normal;
    let n_g0 = faces[3].normal;
    let n_g1 = faces[4].normal;
    let edges = vec![
        FeatureEdge {
            a: p0,
            b: p1,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_bot),
            normal_b: Some(n_s1),
        },
        FeatureEdge {
            a: p2,
            b: p3,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_bot),
            normal_b: Some(n_s2),
        },
        FeatureEdge {
            a: r0,
            b: r1,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_s1),
            normal_b: Some(n_s2),
        },
        FeatureEdge {
            a: p0,
            b: r0,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_s1),
            normal_b: Some(n_g0),
        },
        FeatureEdge {
            a: p3,
            b: r0,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_s2),
            normal_b: Some(n_g0),
        },
        FeatureEdge {
            a: p1,
            b: r1,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_s1),
            normal_b: Some(n_g1),
        },
        FeatureEdge {
            a: p2,
            b: r1,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_s2),
            normal_b: Some(n_g1),
        },
        FeatureEdge {
            a: p0,
            b: p3,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_bot),
            normal_b: Some(n_g0),
        },
        FeatureEdge {
            a: p1,
            b: p2,
            kind: EdgeKind::SharpCrease,
            normal_a: Some(n_bot),
            normal_b: Some(n_g1),
        },
    ];

    BodyMesh {
        name: name.to_string(),
        element_id,
        category: ElementCategory::Roof,
        color_rgba: [201, 167, 125, 255],
        vertices,
        normals,
        triangles,
        faces,
        edges,
        is_closed_solid: true,
    }
}

fn extruded_quad_mesh(
    element_id: u64,
    name: &str,
    category: ElementCategory,
    color_rgba: [u8; 4],
    q: [Vec2d; 4],
    z0: f64,
    z1: f64,
) -> BodyMesh {
    use mrarch_core::{EdgeKind, FacePolygon, FeatureEdge};

    // Ensure CCW order in XY
    let area = (q[1].x - q[0].x) * (q[2].y - q[0].y) - (q[1].y - q[0].y) * (q[2].x - q[0].x);
    let base = if area >= 0.0 {
        q
    } else {
        [q[0], q[3], q[2], q[1]]
    };

    let p = [
        Vec3d::new(base[0].x, base[0].y, z0),
        Vec3d::new(base[1].x, base[1].y, z0),
        Vec3d::new(base[2].x, base[2].y, z0),
        Vec3d::new(base[3].x, base[3].y, z0),
        Vec3d::new(base[0].x, base[0].y, z1),
        Vec3d::new(base[1].x, base[1].y, z1),
        Vec3d::new(base[2].x, base[2].y, z1),
        Vec3d::new(base[3].x, base[3].y, z1),
    ];

    let side_n = |a: Vec2d, b: Vec2d| -> Vec3d {
        let d = (b - a).normalize_or(Vec2d::X);
        Vec3d::new(d.y, -d.x, 0.0)
    };
    let ns = [
        side_n(base[0], base[1]),
        side_n(base[1], base[2]),
        side_n(base[2], base[3]),
        side_n(base[3], base[0]),
    ];

    let quads: [([usize; 4], Vec3d); 6] = [
        ([0, 3, 2, 1], Vec3d::NEG_Z),
        ([4, 5, 6, 7], Vec3d::Z),
        ([0, 1, 5, 4], ns[0]),
        ([1, 2, 6, 5], ns[1]),
        ([2, 3, 7, 6], ns[2]),
        ([3, 0, 4, 7], ns[3]),
    ];

    let mut vertices = Vec::with_capacity(24);
    let mut normals = Vec::with_capacity(24);
    let mut triangles = Vec::with_capacity(12);
    let mut faces = Vec::with_capacity(6);
    for (fid, (idx, n)) in quads.iter().enumerate() {
        let b_idx = vertices.len() as u32;
        let mut lp = Vec::with_capacity(4);
        for &vi in idx {
            vertices.push(p[vi]);
            normals.push(*n);
            lp.push(p[vi]);
        }
        triangles.push([b_idx, b_idx + 1, b_idx + 2]);
        triangles.push([b_idx, b_idx + 2, b_idx + 3]);
        faces.push(FacePolygon {
            id: fid,
            outer_loop: lp,
            holes: Vec::new(),
            normal: *n,
            category,
            internal_contact: false,
        });
    }

    let edge_defs = [
        (0, 1, Vec3d::NEG_Z, ns[0]),
        (1, 2, Vec3d::NEG_Z, ns[1]),
        (2, 3, Vec3d::NEG_Z, ns[2]),
        (3, 0, Vec3d::NEG_Z, ns[3]),
        (4, 5, Vec3d::Z, ns[0]),
        (5, 6, Vec3d::Z, ns[1]),
        (6, 7, Vec3d::Z, ns[2]),
        (7, 4, Vec3d::Z, ns[3]),
        (0, 4, ns[3], ns[0]),
        (1, 5, ns[0], ns[1]),
        (2, 6, ns[1], ns[2]),
        (3, 7, ns[2], ns[3]),
    ];
    let edges = edge_defs
        .into_iter()
        .map(|(a, b, na, nb)| FeatureEdge {
            a: p[a],
            b: p[b],
            kind: EdgeKind::SharpCrease,
            normal_a: Some(na),
            normal_b: Some(nb),
        })
        .collect();

    BodyMesh {
        name: name.to_string(),
        element_id,
        category,
        color_rgba,
        vertices,
        normals,
        triangles,
        faces,
        edges,
        is_closed_solid: true,
    }
}

/// Parses a 2D coordinate token supporting absolute `x,y`, relative `@dx,dy`, and polar `@len<deg`.
fn parse_point_token(token: &str, anchor: Vec2d) -> Result<Vec2d, String> {
    let t = token.trim();
    if let Some(rel) = t.strip_prefix('@') {
        if let Some((len_s, deg_s)) = rel.split_once('<') {
            let len = parse_length_mm(len_s).map_err(|e| e.to_string())?;
            let deg = deg_s
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("Invalid polar angle: {deg_s}"))?;
            if !deg.is_finite() {
                return Err(format!("Invalid polar angle: {deg_s}"));
            }
            let rad = deg.to_radians();
            return Ok(anchor + Vec2d::new(len * rad.cos(), len * rad.sin()));
        }
        if let Some((dx_s, dy_s)) = rel.split_once(',') {
            if dy_s.contains(',') {
                return Err(format!("Expected 2D coordinate, got: {token}"));
            }
            let dx = parse_length_mm(dx_s).map_err(|e| e.to_string())?;
            let dy = parse_length_mm(dy_s).map_err(|e| e.to_string())?;
            return Ok(anchor + Vec2d::new(dx, dy));
        }
        return Err(format!("Invalid relative point: {token}"));
    }
    if let Some((x_s, y_s)) = t.split_once(',') {
        if y_s.contains(',') {
            return Err(format!("Expected 2D coordinate, got: {token}"));
        }
        let x = parse_length_mm(x_s).map_err(|e| e.to_string())?;
        let y = parse_length_mm(y_s).map_err(|e| e.to_string())?;
        return Ok(Vec2d::new(x, y));
    }
    Err(format!("Expected x,y or @len<deg point, got: {token}"))
}

/// Standalone fallback `CommandExecutor` supporting Rhino-style CAD commands and short aliases.
#[derive(Debug, Default)]
pub struct DefaultCommandExecutor;

impl CommandExecutor for DefaultCommandExecutor {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
        let parts: Vec<&str> = input.split_whitespace().collect();
        let Some(&cmd) = parts.first() else {
            return Err("Empty command".into());
        };
        match cmd.to_ascii_lowercase().as_str() {
            "wall" | "wa" => {
                // Support both `WA 0,0 6000,0 [h]` / `WA 0,0 @6m<90 [h]` and `wall x1 y1 x2 y2 [h]`
                let (start, end, h) = if parts.len() >= 3
                    && (parts[1].contains(',') || parts[1].starts_with('@'))
                {
                    let p0 = parse_point_token(parts[1], Vec2d::ZERO)?;
                    let p1 = parse_point_token(parts[2], p0)?;
                    let h = if let Some(hs) = parts.get(3) {
                        parse_length_mm(hs).map_err(|e| e.to_string())?
                    } else {
                        3300.0
                    };
                    (p0, p1, h)
                } else {
                    if parts.len() < 5 {
                        return Err("Usage: WA <x1,y1> <x2,y2|@len<deg> [height] | wall <x1> <y1> <x2> <y2> [height]".into());
                    }
                    let x1 = parse_length_mm(parts[1]).map_err(|e| e.to_string())?;
                    let y1 = parse_length_mm(parts[2]).map_err(|e| e.to_string())?;
                    let x2 = parse_length_mm(parts[3]).map_err(|e| e.to_string())?;
                    let y2 = parse_length_mm(parts[4]).map_err(|e| e.to_string())?;
                    let h = if let Some(hs) = parts.get(5) {
                        parse_length_mm(hs).map_err(|e| e.to_string())?
                    } else {
                        3300.0
                    };
                    (Vec2d::new(x1, y1), Vec2d::new(x2, y2), h)
                };
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Wall {
                        id,
                        name: format!("Wall #{id}"),
                        story_id: 1,
                        layer: "Walls".into(),
                        start,
                        end,
                        thickness_mm: 240.0,
                        height_mm: h,
                        base_offset_mm: 0.0,
                        justification: WallJustification::Center,
                        exterior_side_left: false,
                        material: "Concrete".into(),
                    },
                })
                .map_err(|e| e.to_string())
            }
            "rec" => {
                if parts.len() < 4 {
                    return Err("Usage: REC <x,y> <width> <depth> [height]".into());
                }
                let origin = parse_point_token(parts[1], Vec2d::ZERO)?;
                let w = parse_length_mm(parts[2]).map_err(|e| e.to_string())?;
                let d = parse_length_mm(parts[3]).map_err(|e| e.to_string())?;
                let h = if let Some(hs) = parts.get(4) {
                    parse_length_mm(hs).map_err(|e| e.to_string())?
                } else {
                    3300.0
                };
                let corners = [
                    origin,
                    origin + Vec2d::new(w, 0.0),
                    origin + Vec2d::new(w, d),
                    origin + Vec2d::new(0.0, d),
                ];
                let mut ops = Vec::with_capacity(4);
                for i in 0..4 {
                    let wid = doc.alloc_element_id();
                    ops.push(Op::AddElement {
                        element: BimElement::Wall {
                            id: wid,
                            name: format!("Wall #{wid}"),
                            story_id: 1,
                            layer: "Walls".into(),
                            start: corners[i],
                            end: corners[(i + 1) % 4],
                            thickness_mm: 240.0,
                            height_mm: h,
                            base_offset_mm: 0.0,
                            justification: WallJustification::Center,
                            exterior_side_left: false,
                            material: "Concrete".into(),
                        },
                    });
                }
                doc.apply_op(Op::Batch { ops }).map_err(|e| e.to_string())
            }
            "win" | "dr" => {
                if parts.len() < 2 {
                    return Err("Usage: WIN|DR <wall_id> [width] [height] [sill]".into());
                }
                let wall_id: ElementId = parts[1]
                    .parse()
                    .map_err(|_| format!("Invalid wall id: {}", parts[1]))?;
                let wall_len = match doc.elements.get(&wall_id) {
                    Some(BimElement::Wall { start, end, .. }) => (*end - *start).length(),
                    _ => return Err(format!("Wall #{wall_id} not found")),
                };
                let is_door = cmd.eq_ignore_ascii_case("dr");
                let width_mm = parts
                    .get(2)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(if is_door { 1000.0 } else { 1500.0 });
                let height_mm = parts
                    .get(3)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(if is_door { 2100.0 } else { 1500.0 });
                let sill_height_mm = parts
                    .get(4)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(if is_door { 0.0 } else { 900.0 });
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Opening {
                        id,
                        name: format!("{} #{id}", if is_door { "Door" } else { "Window" }),
                        host_wall_id: wall_id,
                        opening_kind: if is_door {
                            OpeningKind::Door
                        } else {
                            OpeningKind::Window
                        },
                        offset_along_mm: wall_len * 0.5,
                        width_mm,
                        height_mm,
                        sill_height_mm,
                        swing_positive: true,
                    },
                })
                .map_err(|e| e.to_string())
            }
            "slab" | "sl" => {
                if parts.len() < 3 {
                    return Err("Usage: slab <width> <depth> [thickness]".into());
                }
                let w = parse_length_mm(parts[1]).map_err(|e| e.to_string())?;
                let d = parse_length_mm(parts[2]).map_err(|e| e.to_string())?;
                let t = if let Some(ts) = parts.get(3) {
                    parse_length_mm(ts).map_err(|e| e.to_string())?
                } else {
                    200.0
                };
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Slab {
                        id,
                        name: format!("Slab #{id}"),
                        story_id: 1,
                        layer: "Slabs".into(),
                        outer_loop: Document::rect_loop(0.0, 0.0, w, d),
                        holes: Vec::new(),
                        thickness_mm: t,
                        offset_mm: 0.0,
                        material: "Concrete".into(),
                    },
                })
                .map_err(|e| e.to_string())
            }
            "column" | "col" => {
                let (center, sz, h) = if parts.len() >= 2 && parts[1].contains(',') {
                    let pt = parse_point_token(parts[1], Vec2d::ZERO)?;
                    let sz = parts
                        .get(2)
                        .map(|s| parse_length_mm(s))
                        .transpose()
                        .map_err(|e| e.to_string())?
                        .unwrap_or(400.0);
                    let h = parts
                        .get(3)
                        .map(|s| parse_length_mm(s))
                        .transpose()
                        .map_err(|e| e.to_string())?
                        .unwrap_or(3300.0);
                    (pt, sz, h)
                } else {
                    if parts.len() < 3 {
                        return Err("Usage: column <x> <y> [size] [height]".into());
                    }
                    let x = parse_length_mm(parts[1]).map_err(|e| e.to_string())?;
                    let y = parse_length_mm(parts[2]).map_err(|e| e.to_string())?;
                    let sz = parts
                        .get(3)
                        .map(|s| parse_length_mm(s))
                        .transpose()
                        .map_err(|e| e.to_string())?
                        .unwrap_or(400.0);
                    let h = parts
                        .get(4)
                        .map(|s| parse_length_mm(s))
                        .transpose()
                        .map_err(|e| e.to_string())?
                        .unwrap_or(3300.0);
                    (Vec2d::new(x, y), sz, h)
                };
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Column {
                        id,
                        name: format!("Column #{id}"),
                        story_id: 1,
                        layer: "Columns".into(),
                        center,
                        width_mm: sz,
                        depth_mm: sz,
                        height_mm: h,
                        circular: false,
                        material: "Concrete".into(),
                    },
                })
                .map_err(|e| e.to_string())
            }
            "roof" | "rf" => {
                let w = parts
                    .get(1)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(6000.0);
                let d = parts
                    .get(2)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(4500.0);
                let pitch = parts
                    .get(3)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(20.0);
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Roof {
                        id,
                        name: format!("Roof #{id}"),
                        story_id: 1,
                        layer: "Roofs".into(),
                        footprint: Document::rect_loop(0.0, 0.0, w, d),
                        thickness_mm: 240.0,
                        base_elevation_mm: 3300.0,
                        roof_kind: RoofKind::Gable {
                            pitch_deg: pitch,
                            ridge_along_x: true,
                            overhang_mm: 400.0,
                        },
                        material: "Timber".into(),
                    },
                })
                .map_err(|e| e.to_string())
            }
            "box" => {
                let w = parts
                    .get(1)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(3000.0);
                let d = parts
                    .get(2)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(3000.0);
                let h = parts
                    .get(3)
                    .map(|s| parse_length_mm(s))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(3000.0);
                let id = doc.alloc_element_id();
                let mesh = BodyMesh::from_box(
                    id,
                    format!("Mass #{id}"),
                    ElementCategory::DirectSolid,
                    [230, 226, 218, 255],
                    Vec3d::ZERO,
                    Vec3d::new(w, d, h),
                );
                doc.apply_op(Op::AddElement {
                    element: BimElement::DirectSolid {
                        id,
                        name: format!("Mass #{id}"),
                        story_id: 1,
                        layer: "Walls".into(),
                        mesh,
                    },
                })
                .map_err(|e| e.to_string())
            }
            "del" | "delete" => {
                if parts.len() < 2 {
                    return Err("Usage: DEL <element_id>".into());
                }
                let id: ElementId = parts[1]
                    .parse()
                    .map_err(|_| format!("Invalid element id: {}", parts[1]))?;
                doc.apply_op(Op::RemoveElement { id })
                    .map_err(|e| e.to_string())
            }
            "section" | "sec" => {
                let mode = parts.get(1).copied().unwrap_or("off").to_ascii_lowercase();
                let section = match mode.as_str() {
                    "off" => SectionPlane {
                        enabled: false,
                        ..doc.section_plane
                    },
                    "z" => {
                        let z = parts
                            .get(2)
                            .map(|s| parse_length_mm(s))
                            .transpose()
                            .map_err(|e| e.to_string())?
                            .unwrap_or(1500.0);
                        SectionPlane {
                            enabled: true,
                            origin: Vec3d::new(0.0, 0.0, z),
                            normal: Vec3d::Z,
                            poche_rgb: doc.section_plane.poche_rgb,
                        }
                    }
                    "y" => {
                        let y = parts
                            .get(2)
                            .map(|s| parse_length_mm(s))
                            .transpose()
                            .map_err(|e| e.to_string())?
                            .unwrap_or(2000.0);
                        SectionPlane {
                            enabled: true,
                            origin: Vec3d::new(0.0, y, 0.0),
                            normal: Vec3d::NEG_Y,
                            poche_rgb: doc.section_plane.poche_rgb,
                        }
                    }
                    _ => return Err("Usage: section off | z <mm> | y <mm>".into()),
                };
                doc.apply_op(Op::SetSectionPlane { section })
                    .map_err(|e| e.to_string())
            }
            "demo" => {
                let mut g = GraphCanvasState::default_pavilion_graph();
                let (report, _) = g.bake_to_document_with_report(doc)?;
                Ok(report)
            }
            "undo" => doc.undo().map_err(|e| e.to_string()),
            "redo" => doc.redo().map_err(|e| e.to_string()),
            other => Err(format!(
                "Unknown command '{other}'. Try: WA, REC, WIN, DR, SL, COL, RF, BOX, SEC, DEL, demo, undo, redo"
            )),
        }
    }
}

/// Tracks the most recent VCB-created element so follow-up VCB inputs retroactively amend it
/// via `Document::amend_last_op(expected_revision, ...)` instead of duplicating geometry.
#[derive(Debug, Clone)]
struct LastVcbCommit {
    revision: u64,
    tool: ActiveTool,
    element_id: ElementId,
    anchor: Vec2d,
    x_mm: f64,
    y_mm: f64,
}

/// Computes a deterministic content digest of the saved document fields so Undo back to the
/// exact saved state cleanly resets `dirty = false` even though `Document::undo` bumps `revision`.
fn document_content_digest(doc: &Document) -> u64 {
    serde_json::to_vec(&(
        &doc.metadata,
        &doc.stories,
        &doc.elements,
        &doc.bake_manifest,
    ))
    .map(|b| hash_bytes(&b))
    .unwrap_or(doc.revision)
}

/// Native desktop Mr.Arch Studio application (works both interactively in `eframe` and headlessly in tests).
pub struct StudioApp {
    pub doc: Document,
    pub file_path: Option<PathBuf>,
    pub dirty: bool,
    saved_content_digest: u64,
    disk_baseline_digest: Option<u64>,
    pre_reload_doc: Option<Document>,

    tessellator: Box<dyn Tessellator>,
    executor: Box<dyn CommandExecutor>,
    pub cached_meshes: Vec<BodyMesh>,
    cached_revision: u64,
    pub cached_scene: Arc<ClippedScene>,
    cached_scene_section: SectionPlane,

    pub camera: CameraState,
    pub style: NprStyle,
    pub active_tool: ActiveTool,
    pub axis_lock: AxisLock,
    pub section_mode: SectionMode,
    pub section_offset_mm: f64,
    pub show_grid: bool,
    pub sun_direction: Vec3d,

    pub command_input: String,
    pub voice_input: String,
    voice_focus_requested: bool,
    autocomplete_index: usize,
    autocomplete_dismissed: bool,
    pub vcb_input: String,
    last_vcb_amend: Option<LastVcbCommit>,
    tool_anchor_xy: Option<Vec2d>,

    pub cursor_world_mm: Vec3d,
    pub status_message: String,
    pub voice_ptt_active: bool,
    pub graph_drawer_open: bool,
    pub graph_state: GraphCanvasState,

    pub watcher: Option<FileWatcher>,
    pub pending_external_doc: Option<Document>,
    gl_renderer: Option<Arc<Mutex<ViewportGlRenderer>>>,
}

impl StudioApp {
    /// Creates a headless `StudioApp` with default fallback backends for unit tests and CLI smoke checks.
    pub fn new_headless(doc: Document) -> Self {
        Self::new_with_backends(
            doc,
            Box::new(DefaultTessellator),
            Box::new(DefaultCommandExecutor),
        )
    }

    /// Creates a `StudioApp` with injected `Tessellator` and `CommandExecutor` backends.
    pub fn new_with_backends(
        doc: Document,
        tessellator: Box<dyn Tessellator>,
        executor: Box<dyn CommandExecutor>,
    ) -> Self {
        let cached_meshes = tessellator.tessellate_document(&doc);
        let cached_scene = Arc::new(clip_bodies_for_render(&cached_meshes, &doc.section_plane));
        let cached_scene_section = doc.section_plane;
        let bbox = doc.estimate_scene_bbox();
        let camera = CameraState::from_preset(CameraPreset::IsometricNE, bbox, 16.0 / 10.0);
        let (section_mode, section_offset_mm) = infer_section_ui(&doc.section_plane);
        let rev = doc.revision;
        let saved_content_digest = document_content_digest(&doc);

        Self {
            doc,
            file_path: None,
            dirty: false,
            saved_content_digest,
            disk_baseline_digest: None,
            pre_reload_doc: None,
            tessellator,
            executor,
            cached_meshes,
            cached_revision: rev,
            cached_scene,
            cached_scene_section,
            camera,
            style: NprStyle::TechnicalPen,
            active_tool: ActiveTool::Select,
            axis_lock: AxisLock::Free,
            section_mode,
            section_offset_mm,
            show_grid: true,
            sun_direction: Vec3d::new(0.55, -0.45, 0.70).normalize(),
            command_input: String::new(),
            voice_input: String::new(),
            voice_focus_requested: false,
            autocomplete_index: 0,
            autocomplete_dismissed: false,
            vcb_input: String::new(),
            last_vcb_amend: None,
            tool_anchor_xy: None,
            cursor_world_mm: Vec3d::ZERO,
            status_message: "Mr.Arch Studio ready · Alt+1..4 styles · V voice · W/R/P tools".into(),
            voice_ptt_active: false,
            graph_drawer_open: false,
            graph_state: GraphCanvasState::default_pavilion_graph(),
            watcher: None,
            pending_external_doc: None,
            gl_renderer: None,
        }
    }

    /// Attaches an `eframe::CreationContext` OpenGL 3.2 Core renderer when running with a GPU window.
    pub fn attach_eframe_gl(&mut self, cc: &eframe::CreationContext<'_>) {
        if let Some(gl) = cc.gl.as_ref() {
            match ViewportGlRenderer::new(gl) {
                Ok(renderer) => {
                    self.gl_renderer = Some(Arc::new(Mutex::new(renderer)));
                    self.status_message = "OpenGL 3.2 Core / GLSL 150 viewport ready".into();
                }
                Err(err) => {
                    self.status_message = format!("GL init error: {err}");
                }
            }
        }
    }

    /// Attaches a `.mrarch.json` path for live file-watching and atomic saves.
    pub fn watch_file(&mut self, path: impl Into<PathBuf>) {
        let p = path.into();
        let watcher = FileWatcher::new(&p);
        self.disk_baseline_digest = watcher.last_digest();
        self.watcher = Some(watcher);
        self.file_path = Some(p);
    }

    /// Accepts the currently observed external disk version as the new save baseline
    /// when the user explicitly clicks `"Keep Local"` in the conflict banner.
    pub fn accept_local_over_external(&mut self) {
        if let Some(w) = &self.watcher {
            if let Some(observed) = w.last_digest() {
                self.disk_baseline_digest = Some(observed);
            }
        }
        self.pending_external_doc = None;
        self.status_message =
            "Kept local edits; press Cmd+S to overwrite the observed disk version".into();
    }

    /// Saves atomically to `file_path` (if set) while blocking blind overwrites when an
    /// unresolved external conflict exists or the file on disk has diverged from our baseline.
    pub fn save_current_file(&mut self) -> Result<(), String> {
        let Some(path) = self.file_path.clone() else {
            return Err("No project file path set".into());
        };
        if self.pending_external_doc.is_some() {
            let msg =
                "Save blocked: unresolved external conflict on disk (choose Reload External or Keep Local)"
                    .to_string();
            self.status_message = msg.clone();
            return Err(msg);
        }
        if let (Some(base_digest), Ok((_, _, Some(disk_digest)))) =
            (self.disk_baseline_digest, probe_file(&path))
        {
            if disk_digest != base_digest {
                if let Ok((ext_doc, snap)) = load_document_with_snapshot(&path) {
                    self.pending_external_doc = Some(ext_doc);
                    if let Some(w) = &mut self.watcher {
                        *w = FileWatcher::from_snapshot(&path, snap);
                    }
                }
                let msg =
                    "Save blocked: file on disk changed externally since last sync (choose Reload External or Keep Local)"
                        .to_string();
                self.status_message = msg.clone();
                return Err(msg);
            }
        }
        self.write_and_record_save(&path)
    }

    /// Explicit force-save after resolving a conflict (overwrites disk and refreshes baseline).
    pub fn force_save_current_file(&mut self) -> Result<(), String> {
        let Some(path) = self.file_path.clone() else {
            return Err("No project file path set".into());
        };
        self.write_and_record_save(&path)
    }

    fn write_and_record_save(&mut self, path: &Path) -> Result<(), String> {
        self.doc.save_atomic(path).map_err(|e| e.to_string())?;
        let written_bytes = serde_json::to_vec_pretty(&self.doc).map_err(|e| e.to_string())?;
        let written_digest = hash_bytes(&written_bytes);
        self.disk_baseline_digest = Some(written_digest);
        self.saved_content_digest = document_content_digest(&self.doc);
        self.dirty = false;
        self.pending_external_doc = None;
        if let Some(w) = &mut self.watcher {
            w.record_self_save_bytes(self.doc.writer_nonce, &written_bytes);
        }
        self.status_message = format!(
            "Saved {} (rev {}, nonce {})",
            path.display(),
            self.doc.revision,
            self.doc.writer_nonce
        );
        Ok(())
    }

    fn sync_dirty_flag(&mut self) {
        self.dirty = document_content_digest(&self.doc) != self.saved_content_digest;
    }

    /// Polls the attached `FileWatcher` (respecting `dirty` guard and preserving camera + valid selection).
    pub fn poll_watcher(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        match watcher.poll_if_due(self.dirty) {
            WatchEvent::NoChange => {}
            WatchEvent::Reloaded(ext_doc) => {
                self.apply_external_reload(*ext_doc);
            }
            WatchEvent::ConflictDetected { external_doc } => {
                self.status_message = format!(
                    "External change detected (rev {}); unsaved local edits preserved",
                    external_doc.revision
                );
                self.pending_external_doc = Some(*external_doc);
            }
            WatchEvent::Error(e) => {
                self.status_message = e;
            }
        }
    }

    /// Immediately forces a watcher poll (used by tests and manual refresh).
    pub fn poll_watcher_now(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        match watcher.poll_now(self.dirty) {
            WatchEvent::NoChange => {}
            WatchEvent::Reloaded(ext_doc) => {
                self.apply_external_reload(*ext_doc);
            }
            WatchEvent::ConflictDetected { external_doc } => {
                self.status_message = format!(
                    "External change detected (rev {}); unsaved local edits preserved",
                    external_doc.revision
                );
                self.pending_external_doc = Some(*external_doc);
            }
            WatchEvent::Error(e) => {
                self.status_message = e;
            }
        }
    }

    /// Applies an external reload while preserving camera state and valid element selection.
    pub fn apply_external_reload(&mut self, mut ext_doc: Document) {
        self.pre_reload_doc = Some(self.doc.clone());
        let preserved_sel = reconcile_selection(&self.doc.active_selection, &ext_doc);
        ext_doc.active_selection = preserved_sel;
        let (mode, offset) = infer_section_ui(&ext_doc.section_plane);
        self.section_mode = mode;
        self.section_offset_mm = offset;
        self.doc = ext_doc;
        self.saved_content_digest = document_content_digest(&self.doc);
        self.dirty = false;
        self.pending_external_doc = None;
        self.last_vcb_amend = None;
        if let Some(w) = &self.watcher {
            if let Some(d) = w.last_digest() {
                self.disk_baseline_digest = Some(d);
            }
        }
        self.refresh_meshes_force();
        self.status_message = format!(
            "Reloaded external update (rev {}, {} elements) — camera preserved",
            self.doc.revision,
            self.doc.elements.len()
        );
    }

    pub fn refresh_meshes_if_needed(&mut self) {
        if self.cached_revision != self.doc.revision {
            self.refresh_meshes_force();
        } else if self.cached_scene_section != self.doc.section_plane {
            self.refresh_clipped_scene();
        }
    }

    pub fn refresh_meshes_force(&mut self) {
        self.cached_meshes = self.tessellator.tessellate_document(&self.doc);
        self.cached_revision = self.doc.revision;
        self.refresh_clipped_scene();
    }

    fn refresh_clipped_scene(&mut self) {
        self.cached_scene = Arc::new(clip_bodies_for_render(
            &self.cached_meshes,
            &self.doc.section_plane,
        ));
        self.cached_scene_section = self.doc.section_plane;
    }

    /// Live command autocomplete suggestions matching the command head (suppressed once arguments begin).
    pub fn autocomplete_suggestions(&self) -> Vec<(&'static str, &'static str)> {
        if self.autocomplete_dismissed || self.command_input.chars().any(char::is_whitespace) {
            return Vec::new();
        }
        let head = self.command_input.trim().to_ascii_lowercase();
        if head.is_empty() {
            return Vec::new();
        }
        COMMAND_CATALOG
            .iter()
            .copied()
            .filter(|(cmd, _)| cmd.to_ascii_lowercase().starts_with(&head))
            .collect()
    }

    /// Executes a command string through the `CommandExecutor` backend.
    pub fn submit_command(&mut self, raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        if trimmed.eq_ignore_ascii_case("fit") {
            if let Some(bb) = self.doc.estimate_scene_bbox() {
                self.camera.fit_to_bbox(bb, 16.0 / 10.0, 1.18);
            }
            self.status_message = "Camera fitted to scene bounds".into();
            return Ok(self.status_message.clone());
        }
        let report = self.executor.execute_text(&mut self.doc, trimmed)?;
        self.last_vcb_amend = None;
        self.sync_dirty_flag();
        let (mode, offset) = infer_section_ui(&self.doc.section_plane);
        self.section_mode = mode;
        self.section_offset_mm = offset;
        self.refresh_meshes_force();
        self.status_message = format!("OK · {}", report.summary);
        Ok(self.status_message.clone())
    }

    /// Submits a Voice HUD text utterance through the command executor backend.
    pub fn submit_voice_utterance(&mut self, raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        self.voice_input.clear();
        self.voice_ptt_active = false;
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        self.submit_command(trimmed)
    }

    /// Applies the VCB numeric dimension buffer (`vcb_input`) according to the active tool.
    ///
    /// Supports single dimensions (`6m`, `10'`, `3.3米`) and comma-separated pairs
    /// (`6000,4000`, `,4000`, `6000,`), retroactively amending the tip operation via
    /// `Document::amend_last_op(expected_revision, ...)` when consecutive VCB entries follow.
    pub fn submit_vcb(&mut self) -> Result<String, String> {
        let raw = self.vcb_input.trim().to_string();
        if raw.is_empty() {
            return Ok(String::new());
        }
        let (opt_x, opt_y, has_comma) = parse_vcb_pair(&raw)?;
        self.vcb_input.clear();

        let can_amend = self
            .last_vcb_amend
            .as_ref()
            .filter(|last| last.tool == self.active_tool && last.revision == self.doc.revision)
            .cloned();

        let msg = match self.active_tool {
            ActiveTool::Section => {
                let mm = opt_x
                    .or(opt_y)
                    .ok_or_else(|| "Invalid section offset".to_string())?;
                let mode = if self.section_mode == SectionMode::Off {
                    SectionMode::ZCutPlan
                } else {
                    self.section_mode
                };
                self.set_section_mode(mode, mm);
                format!("Section cut set to {mm:.0} mm")
            }
            ActiveTool::Wall => {
                let (dx, dy) = if has_comma {
                    let prev_x = can_amend.as_ref().map(|l| l.x_mm).unwrap_or(0.0);
                    let prev_y = can_amend.as_ref().map(|l| l.y_mm).unwrap_or(0.0);
                    (opt_x.unwrap_or(prev_x), opt_y.unwrap_or(prev_y))
                } else {
                    let mm = opt_x.unwrap_or(0.0);
                    match self.axis_lock {
                        AxisLock::Y => (0.0, mm),
                        AxisLock::X => (mm, 0.0),
                        AxisLock::Free | AxisLock::Z => {
                            if let Some(prev) = &can_amend {
                                let dir = Vec2d::new(prev.x_mm, prev.y_mm);
                                if dir.length() > 1e-3 {
                                    let scaled = dir.normalize() * mm;
                                    (scaled.x, scaled.y)
                                } else {
                                    (mm, 0.0)
                                }
                            } else {
                                (mm, 0.0)
                            }
                        }
                    }
                };
                let anchor = can_amend
                    .as_ref()
                    .map(|l| l.anchor)
                    .or(self.tool_anchor_xy)
                    .unwrap_or(Vec2d::new(self.cursor_world_mm.x, self.cursor_world_mm.y));
                let id = can_amend
                    .as_ref()
                    .map(|l| l.element_id)
                    .unwrap_or_else(|| self.doc.alloc_element_id());
                let element = BimElement::Wall {
                    id,
                    name: format!("Wall #{id}"),
                    story_id: 1,
                    layer: "Walls".into(),
                    start: anchor,
                    end: anchor + Vec2d::new(dx, dy),
                    thickness_mm: 240.0,
                    height_mm: 3300.0,
                    base_offset_mm: 0.0,
                    justification: WallJustification::Center,
                    exterior_side_left: false,
                    material: "Concrete".into(),
                };
                let report = if let Some(prev) = can_amend {
                    self.doc
                        .amend_last_op(prev.revision, Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                } else {
                    self.doc
                        .apply_op(Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                };
                self.last_vcb_amend = Some(LastVcbCommit {
                    revision: self.doc.revision,
                    tool: ActiveTool::Wall,
                    element_id: id,
                    anchor,
                    x_mm: dx,
                    y_mm: dy,
                });
                self.sync_dirty_flag();
                self.refresh_meshes_force();
                let len = Vec2d::new(dx, dy).length();
                format!("VCB Wall ({len:.0} mm) · {}", report.summary)
            }
            ActiveTool::Rect | ActiveTool::Slab => {
                let prev_x = can_amend.as_ref().map(|l| l.x_mm).unwrap_or(4000.0);
                let prev_y = can_amend.as_ref().map(|l| l.y_mm).unwrap_or(4000.0);
                let (w, d) = if has_comma {
                    (opt_x.unwrap_or(prev_x), opt_y.unwrap_or(prev_y))
                } else {
                    let v = opt_x.unwrap_or(prev_x);
                    if can_amend.is_some() {
                        (v, prev_y)
                    } else {
                        (v, v)
                    }
                };
                let anchor = can_amend
                    .as_ref()
                    .map(|l| l.anchor)
                    .or(self.tool_anchor_xy)
                    .unwrap_or(Vec2d::new(self.cursor_world_mm.x, self.cursor_world_mm.y));
                let id = can_amend
                    .as_ref()
                    .map(|l| l.element_id)
                    .unwrap_or_else(|| self.doc.alloc_element_id());
                let element = BimElement::Slab {
                    id,
                    name: format!("Slab #{id}"),
                    story_id: 1,
                    layer: "Slabs".into(),
                    outer_loop: Document::rect_loop(anchor.x, anchor.y, w, d),
                    holes: Vec::new(),
                    thickness_mm: 200.0,
                    offset_mm: 0.0,
                    material: "Concrete".into(),
                };
                let report = if let Some(prev) = can_amend {
                    self.doc
                        .amend_last_op(prev.revision, Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                } else {
                    self.doc
                        .apply_op(Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                };
                self.last_vcb_amend = Some(LastVcbCommit {
                    revision: self.doc.revision,
                    tool: self.active_tool,
                    element_id: id,
                    anchor,
                    x_mm: w,
                    y_mm: d,
                });
                self.sync_dirty_flag();
                self.refresh_meshes_force();
                format!("VCB Rect/Slab ({w:.0}×{d:.0} mm) · {}", report.summary)
            }
            ActiveTool::Column => {
                let prev_x = can_amend.as_ref().map(|l| l.x_mm).unwrap_or(400.0);
                let prev_y = can_amend.as_ref().map(|l| l.y_mm).unwrap_or(400.0);
                let (w, d) = if has_comma {
                    (opt_x.unwrap_or(prev_x), opt_y.unwrap_or(prev_y))
                } else {
                    let v = opt_x.unwrap_or(prev_x);
                    (v, v)
                };
                let anchor = can_amend
                    .as_ref()
                    .map(|l| l.anchor)
                    .or(self.tool_anchor_xy)
                    .unwrap_or(Vec2d::new(self.cursor_world_mm.x, self.cursor_world_mm.y));
                let id = can_amend
                    .as_ref()
                    .map(|l| l.element_id)
                    .unwrap_or_else(|| self.doc.alloc_element_id());
                let element = BimElement::Column {
                    id,
                    name: format!("Column #{id}"),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: anchor,
                    width_mm: w,
                    depth_mm: d,
                    height_mm: 3300.0,
                    circular: false,
                    material: "Concrete".into(),
                };
                let report = if let Some(prev) = can_amend {
                    self.doc
                        .amend_last_op(prev.revision, Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                } else {
                    self.doc
                        .apply_op(Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                };
                self.last_vcb_amend = Some(LastVcbCommit {
                    revision: self.doc.revision,
                    tool: ActiveTool::Column,
                    element_id: id,
                    anchor,
                    x_mm: w,
                    y_mm: d,
                });
                self.sync_dirty_flag();
                self.refresh_meshes_force();
                format!("VCB Column ({w:.0}×{d:.0} mm) · {}", report.summary)
            }
            ActiveTool::Roof => {
                let prev_x = can_amend.as_ref().map(|l| l.x_mm).unwrap_or(6000.0);
                let prev_y = can_amend.as_ref().map(|l| l.y_mm).unwrap_or(4500.0);
                let (w, d) = if has_comma {
                    (opt_x.unwrap_or(prev_x), opt_y.unwrap_or(prev_y))
                } else {
                    let v = opt_x.unwrap_or(prev_x);
                    (v, prev_y)
                };
                let anchor = can_amend
                    .as_ref()
                    .map(|l| l.anchor)
                    .or(self.tool_anchor_xy)
                    .unwrap_or(Vec2d::new(self.cursor_world_mm.x, self.cursor_world_mm.y));
                let id = can_amend
                    .as_ref()
                    .map(|l| l.element_id)
                    .unwrap_or_else(|| self.doc.alloc_element_id());
                let element = BimElement::Roof {
                    id,
                    name: format!("Roof #{id}"),
                    story_id: 1,
                    layer: "Roofs".into(),
                    footprint: Document::rect_loop(anchor.x, anchor.y, w, d),
                    thickness_mm: 220.0,
                    base_elevation_mm: 3300.0,
                    roof_kind: RoofKind::Gable {
                        pitch_deg: 22.0,
                        ridge_along_x: true,
                        overhang_mm: 400.0,
                    },
                    material: "Timber".into(),
                };
                let report = if let Some(prev) = can_amend {
                    self.doc
                        .amend_last_op(prev.revision, Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                } else {
                    self.doc
                        .apply_op(Op::AddElement { element })
                        .map_err(|e| e.to_string())?
                };
                self.last_vcb_amend = Some(LastVcbCommit {
                    revision: self.doc.revision,
                    tool: ActiveTool::Roof,
                    element_id: id,
                    anchor,
                    x_mm: w,
                    y_mm: d,
                });
                self.sync_dirty_flag();
                self.refresh_meshes_force();
                format!("VCB Roof ({w:.0}×{d:.0} mm) · {}", report.summary)
            }
            ActiveTool::PushPull => {
                let h = opt_x
                    .or(opt_y)
                    .ok_or_else(|| "Invalid Push/Pull distance".to_string())?;
                let target_id = can_amend
                    .as_ref()
                    .map(|l| l.element_id)
                    .or_else(|| self.doc.active_selection.first().copied());
                if let Some(tid) = target_id {
                    if let Some(mut el) = self.doc.elements.get(&tid).cloned() {
                        match &mut el {
                            BimElement::Wall { height_mm, .. } => *height_mm = h,
                            BimElement::Column { height_mm, .. } => *height_mm = h,
                            BimElement::Slab { thickness_mm, .. } => *thickness_mm = h,
                            BimElement::Roof { thickness_mm, .. } => *thickness_mm = h,
                            _ => {}
                        }
                        let report = if let Some(prev) = can_amend {
                            self.doc
                                .amend_last_op(prev.revision, Op::UpdateElement { element: el })
                                .map_err(|e| e.to_string())?
                        } else {
                            self.doc
                                .apply_op(Op::UpdateElement { element: el })
                                .map_err(|e| e.to_string())?
                        };
                        self.last_vcb_amend = Some(LastVcbCommit {
                            revision: self.doc.revision,
                            tool: ActiveTool::PushPull,
                            element_id: tid,
                            anchor: Vec2d::ZERO,
                            x_mm: h,
                            y_mm: 0.0,
                        });
                        self.sync_dirty_flag();
                        self.refresh_meshes_force();
                        format!("VCB Push/Pull #{tid} → {h:.0} mm · {}", report.summary)
                    } else {
                        format!("VCB Push/Pull target #{tid} missing")
                    }
                } else {
                    format!("VCB Push/Pull captured ({h:.0} mm); select an element first")
                }
            }
            _ => {
                let v = opt_x.or(opt_y).unwrap_or(0.0);
                format!("VCB dimension captured: {v:.0} mm")
            }
        };
        self.status_message = msg.clone();
        Ok(msg)
    }

    /// Updates the live viewport section preview plane WITHOUT marking a clean document dirty,
    /// so interactive section inspection never blocks live MCP/CLI file-watch reloads.
    pub fn set_section_mode(&mut self, mode: SectionMode, offset_mm: f64) {
        self.section_mode = mode;
        self.section_offset_mm = offset_mm;
        let section = match mode {
            SectionMode::Off => SectionPlane {
                enabled: false,
                ..self.doc.section_plane
            },
            SectionMode::ZCutPlan => SectionPlane {
                enabled: true,
                origin: Vec3d::new(0.0, 0.0, offset_mm),
                normal: Vec3d::Z,
                poche_rgb: self.doc.section_plane.poche_rgb,
            },
            SectionMode::YCutSection => SectionPlane {
                enabled: true,
                origin: Vec3d::new(0.0, offset_mm, 0.0),
                normal: Vec3d::NEG_Y,
                poche_rgb: self.doc.section_plane.poche_rgb,
            },
        };
        self.doc.section_plane = section;
        self.refresh_clipped_scene();
    }

    /// Switches the active tool, clearing any pending VCB amendment anchor.
    pub fn set_active_tool(&mut self, tool: ActiveTool) {
        if self.active_tool != tool {
            self.active_tool = tool;
            self.last_vcb_amend = None;
            self.tool_anchor_xy = None;
            self.status_message = format!("Tool → {}", tool.label());
        }
    }

    /// Conflict-free keyboard shortcut handler (callable directly in headless unit tests).
    ///
    /// Rules enforced:
    /// - `Alt+1..4` switches `NprStyle`; bare `1..4` NEVER switch styles (reserved for VCB digits!)
    /// - `Cmd+S` triggers save globally
    /// - `Cmd+Z` / `Cmd+Shift+Z`, `Space`, `W`, `R`, `P`, `V`, and arrows are ALL gated on `!text_input_focused`
    pub fn handle_shortcut(
        &mut self,
        key: StudioKey,
        alt: bool,
        cmd_or_ctrl: bool,
        shift: bool,
        text_input_focused: bool,
    ) -> bool {
        if alt && !cmd_or_ctrl {
            let next_style = match key {
                StudioKey::Digit1 => Some(NprStyle::TechnicalPen),
                StudioKey::Digit2 => Some(NprStyle::InkWashAo),
                StudioKey::Digit3 => Some(NprStyle::Blueprint),
                StudioKey::Digit4 => Some(NprStyle::ClayStudio),
                _ => None,
            };
            if let Some(st) = next_style {
                self.style = st;
                self.status_message = format!("NPR Style → {}", st.label());
                return true;
            }
        }

        if cmd_or_ctrl && key == StudioKey::KeyS {
            if let Err(e) = self.save_current_file() {
                self.status_message = e;
            }
            return true;
        }

        if text_input_focused {
            return false;
        }

        if cmd_or_ctrl && key == StudioKey::KeyZ {
            let res = if shift {
                self.doc.redo()
            } else {
                match self.doc.undo() {
                    Ok(r) => Ok(r),
                    Err(mrarch_core::CoreError::NothingToUndo) => {
                        if let Some(prev) = self.pre_reload_doc.take() {
                            self.doc = prev;
                            let r = self.doc.build_report(vec![], vec![], vec![]);
                            Ok(r)
                        } else {
                            Err(mrarch_core::CoreError::NothingToUndo)
                        }
                    }
                    Err(e) => Err(e),
                }
            };
            match res {
                Ok(r) => {
                    self.last_vcb_amend = None;
                    let (mode, offset) = infer_section_ui(&self.doc.section_plane);
                    self.section_mode = mode;
                    self.section_offset_mm = offset;
                    self.sync_dirty_flag();
                    self.refresh_meshes_force();
                    self.status_message = r.summary;
                }
                Err(e) => self.status_message = e.to_string(),
            }
            return true;
        }

        if cmd_or_ctrl || alt {
            return false;
        }

        match key {
            StudioKey::Space => {
                self.set_active_tool(ActiveTool::Select);
                true
            }
            StudioKey::KeyW => {
                self.set_active_tool(ActiveTool::Wall);
                true
            }
            StudioKey::KeyR => {
                self.set_active_tool(ActiveTool::Rect);
                true
            }
            StudioKey::KeyP => {
                self.set_active_tool(ActiveTool::PushPull);
                true
            }
            StudioKey::KeyV => {
                self.voice_ptt_active = !self.voice_ptt_active;
                if self.voice_ptt_active {
                    self.voice_input.clear();
                    self.voice_focus_requested = true;
                    self.status_message =
                        "Voice Push-to-Talk active — type or speak architectural command".into();
                } else {
                    self.status_message = "Voice Push-to-Talk paused".into();
                }
                true
            }
            StudioKey::ArrowRight => {
                self.axis_lock = if self.axis_lock == AxisLock::X {
                    AxisLock::Free
                } else {
                    AxisLock::X
                };
                true
            }
            StudioKey::ArrowLeft => {
                self.axis_lock = if self.axis_lock == AxisLock::Y {
                    AxisLock::Free
                } else {
                    AxisLock::Y
                };
                true
            }
            StudioKey::ArrowUp => {
                self.axis_lock = if self.axis_lock == AxisLock::Z {
                    AxisLock::Free
                } else {
                    AxisLock::Z
                };
                true
            }
            StudioKey::Backspace => {
                self.vcb_input.pop();
                true
            }
            StudioKey::Enter => {
                if !self.vcb_input.is_empty() {
                    if let Err(e) = self.submit_vcb() {
                        self.status_message = e;
                    }
                    return true;
                }
                false
            }
            StudioKey::Escape => {
                self.vcb_input.clear();
                self.tool_anchor_xy = None;
                self.axis_lock = AxisLock::Free;
                self.voice_ptt_active = false;
                self.active_tool = ActiveTool::Select;
                true
            }
            // Bare digits 1..4 are intentionally NOT bound as shortcuts so VCB typing is never hijacked
            StudioKey::Digit1
            | StudioKey::Digit2
            | StudioKey::Digit3
            | StudioKey::Digit4
            | StudioKey::KeyZ
            | StudioKey::KeyS => false,
        }
    }

    /// Feeds typed characters into the VCB buffer when no text input field is focused.
    /// Preserves digits, decimal/comma/sign, imperial `'`/`"`, upper/lower unit suffixes, and CJK suffixes.
    pub fn handle_vcb_text_char(&mut self, ch: char, text_input_focused: bool) -> bool {
        if text_input_focused || self.voice_ptt_active {
            return false;
        }
        if ch.is_ascii_digit()
            || matches!(
                ch,
                '.' | ','
                    | '-'
                    | '\''
                    | '"'
                    | 'm'
                    | 'M'
                    | 'c'
                    | 'C'
                    | 'f'
                    | 'F'
                    | 't'
                    | 'T'
                    | 'i'
                    | 'I'
                    | 'n'
                    | 'N'
                    | '米'
                    | '厘'
                    | '毫'
                    | '公'
                    | '尺'
            )
        {
            self.vcb_input.push(ch);
            return true;
        }
        false
    }

    /// Builds `RenderOptions` synced to the live viewport camera (preserving orthographic zoom & up),
    /// style, and section plane.
    pub fn current_render_options(&self, width: u32, height: u32) -> RenderOptions {
        RenderOptions {
            width,
            height,
            style: self.style,
            camera: CameraPreset::Custom {
                eye: self.camera.eye,
                target: self.camera.target,
                fov_deg: self.camera.fov_deg,
                orthographic: self.camera.orthographic,
            },
            camera_state: Some(self.camera),
            section: self.doc.section_plane,
            show_grid: self.show_grid,
            show_shadows: true,
            show_title_block: true,
            title: self.doc.metadata.project_name.clone(),
            sun_direction: self.sun_direction,
        }
    }

    pub fn export_png_bytes(&mut self, width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
        self.refresh_meshes_if_needed();
        let opts = self.current_render_options(width, height);
        render_png(&self.cached_meshes, &opts)
    }

    pub fn export_svg_string(&mut self, width: u32, height: u32) -> Result<String, RenderError> {
        self.refresh_meshes_if_needed();
        let opts = self.current_render_options(width, height);
        render_svg(&self.cached_meshes, &opts)
    }

    /// Cancel-safe PNG export: chooses path FIRST; returns `Ok(None)` without writing or touching
    /// any file on disk if cancelled, and never writes if rendering/dimension validation fails.
    pub fn export_png_to_selected_path<F>(
        &mut self,
        width: u32,
        height: u32,
        pick_path: F,
    ) -> Result<Option<PathBuf>, String>
    where
        F: FnOnce() -> Option<PathBuf>,
    {
        let Some(path) = pick_path() else {
            self.status_message = "PNG export cancelled".into();
            return Ok(None);
        };
        let bytes = self
            .export_png_bytes(width, height)
            .map_err(|e| format!("PNG render error: {e}"))?;
        std::fs::write(&path, &bytes).map_err(|e| format!("PNG write error: {e}"))?;
        self.status_message = format!(
            "Exported 64px-aligned PNG ({} bytes) → {}",
            bytes.len(),
            path.display()
        );
        Ok(Some(path))
    }

    /// Cancel-safe SVG export: chooses path FIRST; returns `Ok(None)` without writing or touching
    /// any file on disk if cancelled, and never writes if rendering/dimension validation fails.
    pub fn export_svg_to_selected_path<F>(
        &mut self,
        width: u32,
        height: u32,
        pick_path: F,
    ) -> Result<Option<PathBuf>, String>
    where
        F: FnOnce() -> Option<PathBuf>,
    {
        let Some(path) = pick_path() else {
            self.status_message = "SVG export cancelled".into();
            return Ok(None);
        };
        let svg = self
            .export_svg_string(width, height)
            .map_err(|e| format!("SVG render error: {e}"))?;
        std::fs::write(&path, svg.as_bytes()).map_err(|e| format!("SVG write error: {e}"))?;
        self.status_message = format!(
            "Exported layered SVG ({} bytes) → {}",
            svg.len(),
            path.display()
        );
        Ok(Some(path))
    }

    fn export_png_interactive(&mut self) {
        if let Err(e) = self.export_png_to_selected_path(1024, 768, || {
            rfd::FileDialog::new()
                .set_file_name("mrarch-render-1024x768.png")
                .add_filter("PNG Image", &["png"])
                .save_file()
        }) {
            self.status_message = e;
        }
    }

    fn export_svg_interactive(&mut self) {
        if let Err(e) = self.export_svg_to_selected_path(1024, 768, || {
            rfd::FileDialog::new()
                .set_file_name("mrarch-render.svg")
                .add_filter("SVG Vector", &["svg"])
                .save_file()
        }) {
            self.status_message = e;
        }
    }

    fn load_file_path(&mut self, path: &Path) -> Result<(), String> {
        let (loaded, snapshot) = load_document_with_snapshot(path)?;
        self.doc = loaded;
        self.saved_content_digest = document_content_digest(&self.doc);
        self.dirty = false;
        self.pending_external_doc = None;
        self.last_vcb_amend = None;
        self.disk_baseline_digest = Some(snapshot.digest);
        self.watcher = Some(FileWatcher::from_snapshot(path, snapshot));
        self.file_path = Some(path.to_path_buf());
        let (mode, offset) = infer_section_ui(&self.doc.section_plane);
        self.section_mode = mode;
        self.section_offset_mm = offset;
        self.refresh_meshes_force();
        if let Some(bb) = self.doc.estimate_scene_bbox() {
            self.camera.fit_to_bbox(bb, 16.0 / 10.0, 1.18);
        }
        Ok(())
    }

    /// Helper to load an initial `.mrarch.json` path from CLI args if provided.
    pub fn open_initial_path(&mut self, path: &Path) {
        if let Err(e) = self.load_file_path(path) {
            self.status_message = format!("Could not open {}: {e}", path.display());
        } else {
            self.status_message = format!("Opened & watching {}", path.display());
        }
    }

    /// Intersects a viewport screen coordinate with the active story ground plane (`z = z_ground`).
    pub fn screen_to_ground_xy(&self, pos: Pos2, rect: Rect) -> Option<Vec3d> {
        let w = f64::from(rect.width()).max(1.0);
        let h = f64::from(rect.height()).max(1.0);
        let aspect = w / h;
        let ndc_x = ((f64::from(pos.x - rect.left()) / w) * 2.0 - 1.0).clamp(-2.0, 2.0);
        let ndc_y = (1.0 - (f64::from(pos.y - rect.top()) / h) * 2.0).clamp(-2.0, 2.0);
        let origin = self
            .cached_scene
            .bbox
            .map(|b| b.center())
            .unwrap_or(self.camera.target);
        let frame = self.camera.build_frame(aspect, Some(origin));
        let ground_z = self.doc.story_elevation(1);

        let (ray_o, ray_d) = if frame.orthographic {
            let half_h = frame.ortho_half_height;
            let half_w = half_h * aspect;
            let ro = frame.eye + frame.right * (ndc_x * half_w) + frame.up * (ndc_y * half_h);
            (ro, frame.forward)
        } else {
            let tan_half = (self.camera.fov_deg.to_radians() * 0.5).tan();
            let dir = (frame.forward
                + frame.right * (ndc_x * tan_half * aspect)
                + frame.up * (ndc_y * tan_half))
                .normalize();
            (frame.eye, dir)
        };

        if ray_d.z.abs() < 1e-6 {
            return None;
        }
        let t = (ground_z - ray_o.z) / ray_d.z;
        if !t.is_finite() || t < 0.0 {
            return None;
        }
        let hit = ray_o + ray_d * t;
        Some(Vec3d::new(
            (hit.x / 10.0).round() * 10.0,
            (hit.y / 10.0).round() * 10.0,
            ground_z,
        ))
    }

    /// Handles a primary viewport click at world ground-plane coordinate `hit_mm`.
    pub fn handle_viewport_primary_click(&mut self, hit_mm: Vec3d) {
        let p2 = Vec2d::new(hit_mm.x, hit_mm.y);
        match self.active_tool {
            ActiveTool::Select => {
                let mut best: Option<(ElementId, f64)> = None;
                for mesh in &self.cached_meshes {
                    if let Some(bb) = mesh.bbox() {
                        let min_xy = Vec2d::new(bb.min.x - 150.0, bb.min.y - 150.0);
                        let max_xy = Vec2d::new(bb.max.x + 150.0, bb.max.y + 150.0);
                        if p2.x >= min_xy.x
                            && p2.x <= max_xy.x
                            && p2.y >= min_xy.y
                            && p2.y <= max_xy.y
                        {
                            let c = Vec2d::new(bb.center().x, bb.center().y);
                            let d = (p2 - c).length();
                            if best.is_none_or(|(_, bd)| d < bd) {
                                best = Some((mesh.element_id, d));
                            }
                        }
                    }
                }
                if let Some((eid, _)) = best {
                    self.doc.active_selection = vec![eid];
                    self.status_message = format!("Selected element #{eid}");
                } else {
                    self.doc.active_selection.clear();
                    self.status_message = "Selection cleared".into();
                }
            }
            ActiveTool::Wall => {
                if let Some(anchor) = self.tool_anchor_xy.take() {
                    let mut delta = p2 - anchor;
                    match self.axis_lock {
                        AxisLock::X => delta.y = 0.0,
                        AxisLock::Y => delta.x = 0.0,
                        _ => {}
                    }
                    if delta.length() >= 10.0 {
                        let id = self.doc.alloc_element_id();
                        let element = BimElement::Wall {
                            id,
                            name: format!("Wall #{id}"),
                            story_id: 1,
                            layer: "Walls".into(),
                            start: anchor,
                            end: anchor + delta,
                            thickness_mm: 240.0,
                            height_mm: 3300.0,
                            base_offset_mm: 0.0,
                            justification: WallJustification::Center,
                            exterior_side_left: false,
                            material: "Concrete".into(),
                        };
                        if let Ok(r) = self.doc.apply_op(Op::AddElement { element }) {
                            self.last_vcb_amend = Some(LastVcbCommit {
                                revision: self.doc.revision,
                                tool: ActiveTool::Wall,
                                element_id: id,
                                anchor,
                                x_mm: delta.x,
                                y_mm: delta.y,
                            });
                            self.sync_dirty_flag();
                            self.refresh_meshes_force();
                            self.status_message = format!(
                                "Wall #{id} ({:.0} mm) · type length in VCB to amend · {}",
                                delta.length(),
                                r.summary
                            );
                        }
                    }
                } else {
                    self.tool_anchor_xy = Some(p2);
                    self.status_message = format!(
                        "Wall start ({:.0}, {:.0}) — click end point or type length in VCB",
                        p2.x, p2.y
                    );
                }
            }
            ActiveTool::Rect | ActiveTool::Slab => {
                if let Some(anchor) = self.tool_anchor_xy.take() {
                    let w = (p2.x - anchor.x).abs();
                    let d = (p2.y - anchor.y).abs();
                    if w >= 10.0 && d >= 10.0 {
                        let min_p = Vec2d::new(anchor.x.min(p2.x), anchor.y.min(p2.y));
                        let id = self.doc.alloc_element_id();
                        let element = BimElement::Slab {
                            id,
                            name: format!("Slab #{id}"),
                            story_id: 1,
                            layer: "Slabs".into(),
                            outer_loop: Document::rect_loop(min_p.x, min_p.y, w, d),
                            holes: Vec::new(),
                            thickness_mm: 200.0,
                            offset_mm: 0.0,
                            material: "Concrete".into(),
                        };
                        if let Ok(r) = self.doc.apply_op(Op::AddElement { element }) {
                            self.last_vcb_amend = Some(LastVcbCommit {
                                revision: self.doc.revision,
                                tool: self.active_tool,
                                element_id: id,
                                anchor: min_p,
                                x_mm: w,
                                y_mm: d,
                            });
                            self.sync_dirty_flag();
                            self.refresh_meshes_force();
                            self.status_message =
                                format!("Slab #{id} ({w:.0}×{d:.0} mm) · {}", r.summary);
                        }
                    }
                } else {
                    self.tool_anchor_xy = Some(p2);
                    self.status_message = format!(
                        "Rect corner ({:.0}, {:.0}) — click opposite corner or type W,D in VCB",
                        p2.x, p2.y
                    );
                }
            }
            ActiveTool::Column => {
                let id = self.doc.alloc_element_id();
                let element = BimElement::Column {
                    id,
                    name: format!("Column #{id}"),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: p2,
                    width_mm: 400.0,
                    depth_mm: 400.0,
                    height_mm: 3300.0,
                    circular: false,
                    material: "Concrete".into(),
                };
                if let Ok(r) = self.doc.apply_op(Op::AddElement { element }) {
                    self.last_vcb_amend = Some(LastVcbCommit {
                        revision: self.doc.revision,
                        tool: ActiveTool::Column,
                        element_id: id,
                        anchor: p2,
                        x_mm: 400.0,
                        y_mm: 400.0,
                    });
                    self.sync_dirty_flag();
                    self.refresh_meshes_force();
                    self.status_message = format!("Column #{id} placed · {}", r.summary);
                }
            }
            _ => {}
        }
    }
}

/// Parses a VCB dimension input: single value (`"6m"`, `"10'"`, `"3.3米"`) or comma pair
/// (`"6000,4000"`, `",4000"`, `"6000,"`). Returns `(opt_x, opt_y, has_comma)`.
fn parse_vcb_pair(raw: &str) -> Result<(Option<f64>, Option<f64>, bool), String> {
    if let Some((lhs, rhs)) = raw.split_once(',') {
        if rhs.contains(',') {
            return Err(format!("Too many comma components in VCB input: {raw}"));
        }
        let x = if lhs.trim().is_empty() {
            None
        } else {
            Some(parse_length_mm(lhs).map_err(|e| e.to_string())?)
        };
        let y = if rhs.trim().is_empty() {
            None
        } else {
            Some(parse_length_mm(rhs).map_err(|e| e.to_string())?)
        };
        if x.is_none() && y.is_none() {
            return Err(format!("Empty VCB coordinate pair: {raw}"));
        }
        Ok((x, y, true))
    } else {
        let v = parse_length_mm(raw).map_err(|e| e.to_string())?;
        Ok((Some(v), None, false))
    }
}

fn infer_section_ui(section: &SectionPlane) -> (SectionMode, f64) {
    if !section.enabled {
        return (SectionMode::Off, section.origin.z);
    }
    if section.normal.z.abs() >= section.normal.y.abs() {
        (SectionMode::ZCutPlan, section.origin.z)
    } else {
        (SectionMode::YCutSection, section.origin.y)
    }
}

impl eframe::App for StudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_watcher();
        self.refresh_meshes_if_needed();

        let text_input_focused = ctx.wants_keyboard_input();

        // Process keyboard events with strict focus isolation and zero VCB/typing collision
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(sk) = map_egui_key(key) {
                        self.handle_shortcut(
                            sk,
                            modifiers.alt,
                            modifiers.command || modifiers.ctrl,
                            modifiers.shift,
                            text_input_focused,
                        );
                    }
                }
                egui::Event::Text(text) if !text_input_focused && !self.voice_ptt_active => {
                    for ch in text.chars() {
                        self.handle_vcb_text_char(ch, false);
                    }
                }
                _ => {}
            }
        }

        let mut cmd_rect_opt: Option<Rect> = None;
        let mut cmd_has_focus = false;
        let mut cmd_id_opt: Option<egui::Id> = None;

        // 1. Compact Top Chrome: Rhino Command Bar + 4-Style Live Pill + Section Cut + Export PNG/SVG
        egui::TopBottomPanel::top("mrarch_top_bar")
            .exact_height(62.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Mr.Arch");
                    ui.separator();

                    // Rhino Command Input
                    ui.label("Cmd:");
                    let cmd_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.command_input)
                            .desired_width(240.0)
                            .hint_text("WA 0,0 @6m<90 | REC 0,0 6m 4.5m | demo"),
                    );
                    if cmd_resp.changed() {
                        self.autocomplete_dismissed = false;
                        self.autocomplete_index = 0;
                    }
                    cmd_rect_opt = Some(cmd_resp.rect);
                    cmd_has_focus = cmd_resp.has_focus();
                    cmd_id_opt = Some(cmd_resp.id);

                    // Keyboard navigation for focused command bar autocomplete
                    if cmd_has_focus {
                        let sugs = self.autocomplete_suggestions();
                        if !sugs.is_empty() {
                            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                self.autocomplete_index =
                                    (self.autocomplete_index + 1) % sugs.len();
                            }
                            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                self.autocomplete_index =
                                    (self.autocomplete_index + sugs.len() - 1) % sugs.len();
                            }
                            if ui.input(|i| i.key_pressed(Key::Tab)) {
                                let chosen = sugs[self.autocomplete_index.min(sugs.len() - 1)].0;
                                self.command_input = format!("{chosen} ");
                                cmd_resp.request_focus();
                            }
                            if ui.input(|i| i.key_pressed(Key::Escape)) {
                                self.autocomplete_dismissed = true;
                            }
                        }
                    }

                    if cmd_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let raw = std::mem::take(&mut self.command_input);
                        self.autocomplete_dismissed = false;
                        if let Err(e) = self.submit_command(&raw) {
                            self.status_message = e;
                        }
                    }

                    // Quick command chips
                    for chip in ["demo", "slab 6m 4.5m", "fit"] {
                        if ui.small_button(chip).clicked() {
                            let _ = self.submit_command(chip);
                        }
                    }

                    ui.separator();

                    // Clickable 4-Style Live Pill (also Alt+1..4)
                    for (idx, &st) in NprStyle::all().iter().enumerate() {
                        let selected = self.style == st;
                        let resp = ui
                            .selectable_label(selected, st.label())
                            .on_hover_text(format!("Switch style (Alt+{})", idx + 1));
                        if resp.clicked() {
                            self.style = st;
                            self.status_message = format!("NPR Style → {}", st.label());
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Export SVG").clicked() {
                            self.export_svg_interactive();
                        }
                        if ui.button("Export PNG").clicked() {
                            self.export_png_interactive();
                        }
                        if ui
                            .selectable_label(self.graph_drawer_open, "GH Graph")
                            .clicked()
                        {
                            self.graph_drawer_open = !self.graph_drawer_open;
                        }
                    });
                });

                // Second compact row: Live Section Cut Slider + Coordinates + Status feedback
                ui.horizontal(|ui| {
                    ui.label("Section:");
                    for mode in [
                        SectionMode::Off,
                        SectionMode::ZCutPlan,
                        SectionMode::YCutSection,
                    ] {
                        if ui
                            .selectable_label(self.section_mode == mode, mode.label())
                            .clicked()
                        {
                            self.set_section_mode(mode, self.section_offset_mm);
                        }
                    }
                    if self.section_mode != SectionMode::Off {
                        let mut offset = self.section_offset_mm;
                        let slider = egui::Slider::new(&mut offset, -500.0..=6000.0)
                            .suffix(" mm")
                            .step_by(50.0);
                        if ui.add(slider).changed() {
                            self.set_section_mode(self.section_mode, offset);
                        }
                    }

                    ui.separator();
                    ui.monospace(format!(
                        "XYZ: {:.0}, {:.0}, {:.0} mm",
                        self.cursor_world_mm.x, self.cursor_world_mm.y, self.cursor_world_mm.z
                    ));
                    ui.separator();
                    ui.label(&self.status_message);
                });
            });

        // External conflict banner (non-destructive dirty guard!)
        if let Some(ext_doc) = self.pending_external_doc.clone() {
            egui::TopBottomPanel::top("mrarch_conflict_banner").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        Color32::from_rgb(235, 180, 60),
                        format!(
                            "⚠ File changed on disk (rev {}), but local unsaved edits exist.",
                            ext_doc.revision
                        ),
                    );
                    if ui.button("Reload External").clicked() {
                        self.apply_external_reload(ext_doc);
                    }
                    if ui.button("Keep Local").clicked() {
                        self.accept_local_over_external();
                    }
                });
            });
        }

        // Focus-gated live autocomplete popup when typing a command head in the Rhino Command Bar
        let suggestions = self.autocomplete_suggestions();
        if cmd_has_focus && !suggestions.is_empty() {
            let popup_pos = cmd_rect_opt
                .map(|r| Pos2::new(r.left(), r.bottom() + 2.0))
                .unwrap_or(Pos2::new(82.0, 34.0));
            egui::Area::new(egui::Id::new("mrarch_cmd_autocomplete"))
                .fixed_pos(popup_pos)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        for (idx, (cmd, desc)) in suggestions.iter().take(10).enumerate() {
                            let selected = idx == self.autocomplete_index;
                            if ui.selectable_label(selected, *desc).clicked() {
                                self.command_input = format!("{cmd} ");
                                if let Some(cid) = cmd_id_opt {
                                    ctx.memory_mut(|m| m.request_focus(cid));
                                }
                            }
                        }
                    });
                });
        }

        // 2. Left Minimalist SketchUp Tool Strip
        egui::SidePanel::left("mrarch_tool_strip")
            .exact_width(68.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    for &tool in ActiveTool::all() {
                        let selected = self.active_tool == tool;
                        let btn = egui::Button::new(format!("{}\n{}", tool.icon(), tool.label()))
                            .min_size(Vec2::new(56.0, 36.0))
                            .selected(selected);
                        if ui.add(btn).clicked() {
                            self.set_active_tool(tool);
                        }
                        ui.add_space(2.0);
                    }
                });
            });

        // 3. Collapsible Bottom Node Graph (GH) Visual Canvas Drawer
        if self.graph_drawer_open {
            egui::TopBottomPanel::bottom("mrarch_gh_drawer")
                .exact_height(242.0)
                .show(ctx, |ui| {
                    if self.graph_state.show(ui) {
                        match self.graph_state.bake_to_document(&mut self.doc) {
                            Ok(msg) => {
                                self.last_vcb_amend = None;
                                self.sync_dirty_flag();
                                self.refresh_meshes_force();
                                if let Some(bb) = self.doc.estimate_scene_bbox() {
                                    self.camera.fit_to_bbox(bb, 16.0 / 10.0, 1.18);
                                }
                                self.status_message = msg;
                            }
                            Err(e) => self.status_message = e,
                        }
                    }
                });
        }

        // 4. Central Viewport (>= 80% canvas) with OpenGL 3.2 Core CallbackFn + Floating HUDs
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let avail = ui.available_size();
                let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());

                // Live ground-plane XYZ readout on hover
                if let Some(pointer) = response.hover_pos() {
                    if let Some(world_pt) = self.screen_to_ground_xy(pointer, rect) {
                        self.cursor_world_mm = world_pt;
                    }
                }

                // Primary click dispatches to active SketchUp tool (Select/Wall/Rect/Slab/Column)
                if response.clicked_by(egui::PointerButton::Primary) {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        if let Some(world_pt) = self.screen_to_ground_xy(pointer, rect) {
                            self.cursor_world_mm = world_pt;
                            self.handle_viewport_primary_click(world_pt);
                        }
                    }
                }

                // Middle-drag Orbit, Right-drag Pan, Scroll Zoom (and Left-drag when Orbit tool active)
                let delta = response.drag_delta();
                if response.dragged_by(egui::PointerButton::Middle)
                    || (self.active_tool == ActiveTool::Orbit
                        && response.dragged_by(egui::PointerButton::Primary))
                {
                    self.camera
                        .orbit(f64::from(delta.x) * 0.008, f64::from(delta.y) * 0.008);
                } else if response.dragged_by(egui::PointerButton::Secondary) {
                    self.camera.pan(
                        f64::from(delta.x),
                        f64::from(delta.y),
                        f64::from(rect.height().max(1.0)),
                    );
                }
                if response.hovered() {
                    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.1 {
                        let factor = (1.0 - f64::from(scroll_y) * 0.0018).clamp(0.7, 1.4);
                        self.camera.zoom(factor);
                    }
                }

                if let Some(renderer) = self.gl_renderer.clone() {
                    let frame_data = ViewportFrameData {
                        scene: Arc::clone(&self.cached_scene),
                        camera: self.camera,
                        style: self.style,
                        section: self.doc.section_plane,
                        show_grid: self.show_grid,
                        sun_direction: self.sun_direction,
                    };
                    let cb = eframe::egui_glow::CallbackFn::new(move |info, painter| {
                        let vp = info.viewport_in_pixels();
                        let clip = info.clip_rect_in_pixels();
                        if let Ok(r) = renderer.lock() {
                            r.paint(
                                painter.gl(),
                                [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px],
                                [
                                    clip.left_px,
                                    clip.from_bottom_px,
                                    clip.width_px,
                                    clip.height_px,
                                ],
                                &frame_data,
                            );
                        }
                    });
                    ui.painter().add(egui::PaintCallback {
                        rect,
                        callback: Arc::new(cb),
                    });
                } else {
                    // Graceful software/headless fallback background when GL context is unavailable
                    let pal = mrarch_render::StylePalette::for_style(self.style);
                    ui.painter().rect_filled(
                        rect,
                        0.0,
                        Color32::from_rgb(pal.background[0], pal.background[1], pal.background[2]),
                    );
                }

                // Bottom-Right Floating VCB Dimension HUD + X/Y/Z Axis Lock Badge
                draw_vcb_hud(ui.painter(), rect, &self.vcb_input, self.axis_lock);

                // Interactive Floating Voice HUD with text utterance input bar
                if self.voice_ptt_active {
                    let hud_pos = Pos2::new(
                        (rect.center().x - 210.0).max(rect.left() + 8.0),
                        rect.top() + 12.0,
                    );
                    egui::Area::new(egui::Id::new("mrarch_voice_hud"))
                        .fixed_pos(hud_pos)
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            egui::Frame::NONE
                                .fill(Color32::from_rgba_unmultiplied(32, 20, 22, 236))
                                .stroke(Stroke::new(1.2_f32, Color32::from_rgb(208, 64, 58)))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.colored_label(Color32::from_rgb(235, 72, 66), "● VOICE");
                                        let vresp = ui.add(
                                            egui::TextEdit::singleline(&mut self.voice_input)
                                                .desired_width(250.0)
                                                .hint_text(
                                                    "Type utterance or command, Enter to run...",
                                                ),
                                        );
                                        if self.voice_focus_requested {
                                            vresp.request_focus();
                                            self.voice_focus_requested = false;
                                        }
                                        let submitted = (vresp.lost_focus()
                                            && ui.input(|i| i.key_pressed(Key::Enter)))
                                            || ui.button("Run").clicked();
                                        if submitted {
                                            let utterance = self.voice_input.clone();
                                            if let Err(e) = self.submit_voice_utterance(&utterance)
                                            {
                                                self.status_message = e;
                                            }
                                        }
                                        if ui.small_button("✕").clicked() {
                                            self.voice_ptt_active = false;
                                            self.voice_input.clear();
                                        }
                                    });
                                });
                        });
                }
            });

        // Keep periodic watch polling responsive (250ms cadence)
        if self.watcher.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let (Some(gl), Some(renderer)) = (gl, self.gl_renderer.take()) {
            if let Ok(r) = renderer.lock() {
                r.destroy(gl);
            }
        }
    }
}

fn draw_vcb_hud(painter: &egui::Painter, vp_rect: Rect, vcb_input: &str, axis_lock: AxisLock) {
    let hud_size = Vec2::new(224.0, 34.0);
    let hud_rect = Rect::from_min_size(
        Pos2::new(
            vp_rect.right() - hud_size.x - 14.0,
            vp_rect.bottom() - hud_size.y - 14.0,
        ),
        hud_size,
    );
    painter.rect_filled(
        hud_rect,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(20, 22, 26, 215),
    );
    painter.rect_stroke(
        hud_rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, Color32::from_rgb(72, 78, 88)),
        egui::StrokeKind::Inside,
    );

    let (badge_txt, badge_col) = axis_lock.badge();
    let badge_rect = Rect::from_min_size(hud_rect.min + Vec2::new(6.0, 6.0), Vec2::new(58.0, 22.0));
    painter.rect_filled(badge_rect, CornerRadius::same(4), badge_col);
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge_txt,
        egui::FontId::monospace(10.0),
        Color32::WHITE,
    );

    let dim_text = if vcb_input.is_empty() {
        "VCB: type mm...".to_string()
    } else {
        format!("VCB: {vcb_input}")
    };
    painter.text(
        Pos2::new(badge_rect.right() + 10.0, hud_rect.center().y),
        Align2::LEFT_CENTER,
        dim_text,
        egui::FontId::monospace(12.0),
        Color32::from_rgb(240, 244, 248),
    );
}

fn map_egui_key(key: Key) -> Option<StudioKey> {
    match key {
        Key::Num1 => Some(StudioKey::Digit1),
        Key::Num2 => Some(StudioKey::Digit2),
        Key::Num3 => Some(StudioKey::Digit3),
        Key::Num4 => Some(StudioKey::Digit4),
        Key::Space => Some(StudioKey::Space),
        Key::W => Some(StudioKey::KeyW),
        Key::R => Some(StudioKey::KeyR),
        Key::P => Some(StudioKey::KeyP),
        Key::V => Some(StudioKey::KeyV),
        Key::Z => Some(StudioKey::KeyZ),
        Key::S => Some(StudioKey::KeyS),
        Key::Enter => Some(StudioKey::Enter),
        Key::Escape => Some(StudioKey::Escape),
        Key::Backspace => Some(StudioKey::Backspace),
        Key::ArrowRight => Some(StudioKey::ArrowRight),
        Key::ArrowLeft => Some(StudioKey::ArrowLeft),
        Key::ArrowUp => Some(StudioKey::ArrowUp),
        _ => None,
    }
}
