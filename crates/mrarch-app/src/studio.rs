//! Viewport-first native desktop Studio UI for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Layout & interaction safeguards:
//! - Viewport-first chrome (>= 80% canvas)
//! - Top Rhino Command Bar with live autocomplete dropdown, coordinate readout & quick chips
//! - Left SketchUp Tool Strip (`Select`, `Wall`, `Rect`, `Push/Pull`, `Window`, `Door`, `Slab`, `Column`, `Roof`, `Section`, `Orbit`)
//! - Bottom-right VCB Dimension HUD + `X/Y/Z` axis-lock badge
//! - Zero shortcut conflicts: `Alt+1..4` switches NPR styles; NO bare digits or `X` global keys hijack VCB typing
//! - Push-to-Talk Voice (`V`) HUD activates ONLY when no text input has focus
//! - Live Section Cut Slider (`Off` / `Z-Cut Plan` / `Y-Cut Section`) & 1-click Export PNG / SVG
//! - Collapsible bottom Node Graph (GH) Visual Canvas Drawer
//! - Live `.mrarch.json` file-watch poller preserving camera & valid selection while guarding dirty edits

use crate::graph_drawer::GraphCanvasState;
use crate::viewport_gl::{ViewportFrameData, ViewportGlRenderer};
use crate::watch::{reconcile_selection, FileWatcher, WatchEvent};
use eframe::egui::{self, Align2, Color32, CornerRadius, Key, Pos2, Rect, Sense, Stroke, Vec2};
use mrarch_core::{
    parse_length_mm, BimElement, BodyMesh, CameraPreset, CommandExecutor, DeltaReport, Document,
    ElementCategory, NprStyle, Op, RoofKind, SectionPlane, Tessellator, Vec2d, Vec3d,
    WallJustification,
};
use mrarch_render::{render_png, render_svg, CameraState, RenderError, RenderOptions};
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

/// Rhino command autocomplete catalog.
pub const COMMAND_CATALOG: &[(&str, &str)] = &[
    ("wall", "wall <x1> <y1> <x2> <y2> [height] — Add BIM wall"),
    ("slab", "slab <w> <d> [thickness] — Add rectangular floor slab"),
    ("column", "column <x> <y> [size] [height] — Add structural column"),
    ("roof", "roof <w> <d> [pitch_deg] — Add gable roof"),
    ("box", "box <w> <d> <h> — Add direct massing solid"),
    ("section", "section off | z <mm> | y <mm> — Toggle live section cut"),
    ("demo", "demo — Load minimalist courtyard pavilion massing"),
    ("undo", "undo — Undo last document transaction"),
    ("redo", "redo — Redo undone transaction"),
    ("fit", "fit — Fit camera cleanly to scene bounds"),
];

/// Standalone fallback `Tessellator` converting BIM elements into clean `BodyMesh`es
/// so `mrarch-app` works out of the box before Step 6 wires `mrarch-kernel`.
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
                    let n = Vec2d::new(-u.y, u.x) * (*thickness_mm * 0.5);
                    let pts = [*start - n, *end - n, *end + n, *start + n];
                    meshes.push(extruded_quad_mesh(
                        *id,
                        name,
                        ElementCategory::Wall,
                        [234, 231, 224, 255],
                        pts,
                        z0,
                        z1,
                    ));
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
                    ..
                } => {
                    if let Some((min_xy, max_xy)) = loop_bounds(footprint) {
                        meshes.push(BodyMesh::from_box(
                            *id,
                            name.clone(),
                            ElementCategory::Roof,
                            [201, 167, 125, 255],
                            Vec3d::new(min_xy.x - 300.0, min_xy.y - 300.0, *base_elevation_mm),
                            Vec3d::new(
                                max_xy.x + 300.0,
                                max_xy.y + 300.0,
                                base_elevation_mm + thickness_mm,
                            ),
                        ));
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
                BimElement::Opening { .. } | BimElement::Room { .. } => {}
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

/// Standalone fallback `CommandExecutor` supporting Rhino-style CAD commands.
#[derive(Debug, Default)]
pub struct DefaultCommandExecutor;

impl CommandExecutor for DefaultCommandExecutor {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
        let parts: Vec<&str> = input.split_whitespace().collect();
        let Some(&cmd) = parts.first() else {
            return Err("Empty command".into());
        };
        match cmd.to_ascii_lowercase().as_str() {
            "wall" => {
                if parts.len() < 5 {
                    return Err("Usage: wall <x1> <y1> <x2> <y2> [height]".into());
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
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Wall {
                        id,
                        name: format!("Wall #{id}"),
                        story_id: 1,
                        layer: "Walls".into(),
                        start: Vec2d::new(x1, y1),
                        end: Vec2d::new(x2, y2),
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
            "slab" => {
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
            "column" => {
                if parts.len() < 3 {
                    return Err("Usage: column <x> <y> [size] [height]".into());
                }
                let x = parse_length_mm(parts[1]).map_err(|e| e.to_string())?;
                let y = parse_length_mm(parts[2]).map_err(|e| e.to_string())?;
                let sz = if let Some(s) = parts.get(3) {
                    parse_length_mm(s).map_err(|e| e.to_string())?
                } else {
                    400.0
                };
                let h = if let Some(hs) = parts.get(4) {
                    parse_length_mm(hs).map_err(|e| e.to_string())?
                } else {
                    3300.0
                };
                let id = doc.alloc_element_id();
                doc.apply_op(Op::AddElement {
                    element: BimElement::Column {
                        id,
                        name: format!("Column #{id}"),
                        story_id: 1,
                        layer: "Columns".into(),
                        center: Vec2d::new(x, y),
                        width_mm: sz,
                        depth_mm: sz,
                        height_mm: h,
                        circular: false,
                        material: "Concrete".into(),
                    },
                })
                .map_err(|e| e.to_string())
            }
            "roof" => {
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
            "section" => {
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
                g.bake_to_document(doc)?;
                Ok(doc.build_report(Vec::new(), Vec::new(), Vec::new()))
            }
            "undo" => doc.undo().map_err(|e| e.to_string()),
            "redo" => doc.redo().map_err(|e| e.to_string()),
            other => Err(format!(
                "Unknown command '{other}'. Try: wall, slab, column, roof, box, section, demo, undo, redo"
            )),
        }
    }
}

/// Native desktop Mr.Arch Studio application (works both interactively in `eframe` and headlessly in tests).
pub struct StudioApp {
    pub doc: Document,
    pub file_path: Option<PathBuf>,
    pub dirty: bool,
    tessellator: Box<dyn Tessellator>,
    executor: Box<dyn CommandExecutor>,
    pub cached_meshes: Vec<BodyMesh>,
    cached_revision: u64,

    pub camera: CameraState,
    pub style: NprStyle,
    pub active_tool: ActiveTool,
    pub axis_lock: AxisLock,
    pub section_mode: SectionMode,
    pub section_offset_mm: f64,
    pub show_grid: bool,
    pub sun_direction: Vec3d,

    pub command_input: String,
    pub vcb_input: String,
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
        let bbox = doc.estimate_scene_bbox();
        let camera = CameraState::from_preset(CameraPreset::IsometricNE, bbox, 16.0 / 10.0);
        let (section_mode, section_offset_mm) = infer_section_ui(&doc.section_plane);
        let rev = doc.revision;

        Self {
            doc,
            file_path: None,
            dirty: false,
            tessellator,
            executor,
            cached_meshes,
            cached_revision: rev,
            camera,
            style: NprStyle::TechnicalPen,
            active_tool: ActiveTool::Select,
            axis_lock: AxisLock::Free,
            section_mode,
            section_offset_mm,
            show_grid: true,
            sun_direction: Vec3d::new(0.55, -0.45, 0.70).normalize(),
            command_input: String::new(),
            vcb_input: String::new(),
            cursor_world_mm: Vec3d::ZERO,
            status_message: "Mr.Arch Studio ready · Alt+1..4 styles · V push-to-talk".into(),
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
        self.watcher = Some(FileWatcher::new(&p));
        self.file_path = Some(p);
    }

    /// Saves atomically to `file_path` (if set) and suppresses watcher echo via `writer_nonce`.
    pub fn save_current_file(&mut self) -> Result<(), String> {
        let Some(path) = self.file_path.clone() else {
            return Err("No project file path set".into());
        };
        self.doc.save_atomic(&path).map_err(|e| e.to_string())?;
        self.dirty = false;
        if let Some(w) = &mut self.watcher {
            w.record_self_save(self.doc.writer_nonce);
        }
        self.status_message = format!(
            "Saved {} (rev {}, nonce {})",
            path.display(),
            self.doc.revision,
            self.doc.writer_nonce
        );
        Ok(())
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
        let preserved_sel = reconcile_selection(&self.doc.active_selection, &ext_doc);
        ext_doc.active_selection = preserved_sel;
        let (mode, offset) = infer_section_ui(&ext_doc.section_plane);
        self.section_mode = mode;
        self.section_offset_mm = offset;
        self.doc = ext_doc;
        self.dirty = false;
        self.pending_external_doc = None;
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
        }
    }

    pub fn refresh_meshes_force(&mut self) {
        self.cached_meshes = self.tessellator.tessellate_document(&self.doc);
        self.cached_revision = self.doc.revision;
    }

    /// Live command autocomplete suggestions matching `command_input`.
    pub fn autocomplete_suggestions(&self) -> Vec<(&'static str, &'static str)> {
        let q = self.command_input.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let head = q.split_whitespace().next().unwrap_or("");
        COMMAND_CATALOG
            .iter()
            .copied()
            .filter(|(cmd, _)| cmd.starts_with(head))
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
        self.dirty = true;
        let (mode, offset) = infer_section_ui(&self.doc.section_plane);
        self.section_mode = mode;
        self.section_offset_mm = offset;
        self.refresh_meshes_force();
        self.status_message = format!("OK · {}", report.summary);
        Ok(self.status_message.clone())
    }

    /// Applies the VCB numeric dimension buffer (`vcb_input`) according to the active tool.
    pub fn submit_vcb(&mut self) -> Result<String, String> {
        let raw = self.vcb_input.trim().to_string();
        if raw.is_empty() {
            return Ok(String::new());
        }
        let mm = parse_length_mm(&raw).map_err(|e| e.to_string())?;
        self.vcb_input.clear();

        let msg = match self.active_tool {
            ActiveTool::Section => {
                let mode = if self.section_mode == SectionMode::Off {
                    SectionMode::ZCutPlan
                } else {
                    self.section_mode
                };
                self.set_section_mode(mode, mm);
                format!("Section cut set to {mm:.0} mm")
            }
            ActiveTool::Wall => {
                let end = match self.axis_lock {
                    AxisLock::Y => Vec2d::new(0.0, mm),
                    _ => Vec2d::new(mm, 0.0),
                };
                let id = self.doc.alloc_element_id();
                let r = self
                    .doc
                    .apply_op(Op::AddElement {
                        element: BimElement::Wall {
                            id,
                            name: format!("Wall #{id}"),
                            story_id: 1,
                            layer: "Walls".into(),
                            start: Vec2d::ZERO,
                            end,
                            thickness_mm: 240.0,
                            height_mm: 3300.0,
                            base_offset_mm: 0.0,
                            justification: WallJustification::Center,
                            exterior_side_left: false,
                            material: "Concrete".into(),
                        },
                    })
                    .map_err(|e| e.to_string())?;
                self.dirty = true;
                self.refresh_meshes_force();
                format!("VCB Wall ({mm:.0} mm) · {}", r.summary)
            }
            _ => {
                format!("VCB dimension captured: {mm:.0} mm")
            }
        };
        self.status_message = msg.clone();
        Ok(msg)
    }

    /// Updates the live section plane mode and offset in the `Document`.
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
        if self.doc.apply_op(Op::SetSectionPlane { section }).is_ok() {
            self.dirty = true;
        }
    }

    /// Conflict-free keyboard shortcut handler (callable directly in headless unit tests).
    ///
    /// Rules enforced:
    /// - `Alt+1..4` switches `NprStyle`; bare `1..4` NEVER switch styles (reserved for VCB digits!)
    /// - `V` push-to-talk activates ONLY when `text_input_focused == false`
    /// - Arrow keys toggle X/Y/Z SketchUp axis lock when `text_input_focused == false`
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

        if cmd_or_ctrl {
            match key {
                StudioKey::KeyZ => {
                    let res = if shift {
                        self.doc.redo()
                    } else {
                        self.doc.undo()
                    };
                    match res {
                        Ok(r) => {
                            self.dirty = true;
                            self.refresh_meshes_force();
                            self.status_message = r.summary;
                        }
                        Err(e) => self.status_message = e.to_string(),
                    }
                    return true;
                }
                StudioKey::KeyS => {
                    if let Err(e) = self.save_current_file() {
                        self.status_message = e;
                    }
                    return true;
                }
                _ => {}
            }
        }

        if text_input_focused {
            return false;
        }

        match key {
            StudioKey::KeyV => {
                self.voice_ptt_active = !self.voice_ptt_active;
                self.status_message = if self.voice_ptt_active {
                    "Voice Push-to-Talk active — listening for architectural instruction...".into()
                } else {
                    "Voice Push-to-Talk paused".into()
                };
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
    pub fn handle_vcb_text_char(&mut self, ch: char, text_input_focused: bool) -> bool {
        if text_input_focused {
            return false;
        }
        if ch.is_ascii_digit() || matches!(ch, '.' | ',' | '-' | 'm' | 'c' | 'f' | 't' | 'i' | 'n')
        {
            self.vcb_input.push(ch);
            return true;
        }
        false
    }

    /// Builds `RenderOptions` synced to the live viewport camera, style, and section plane.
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

    fn export_png_interactive(&mut self) {
        match self.export_png_bytes(1024, 768) {
            Ok(bytes) => {
                let path = rfd::FileDialog::new()
                    .set_file_name("mrarch-render-1024x768.png")
                    .add_filter("PNG Image", &["png"])
                    .save_file()
                    .unwrap_or_else(|| PathBuf::from("mrarch-render-1024x768.png"));
                match std::fs::write(&path, &bytes) {
                    Ok(()) => {
                        self.status_message = format!(
                            "Exported 64px-aligned PNG ({} bytes) → {}",
                            bytes.len(),
                            path.display()
                        );
                    }
                    Err(e) => self.status_message = format!("PNG write error: {e}"),
                }
            }
            Err(e) => self.status_message = format!("PNG render error: {e}"),
        }
    }

    fn export_svg_interactive(&mut self) {
        match self.export_svg_string(1024, 768) {
            Ok(svg) => {
                let path = rfd::FileDialog::new()
                    .set_file_name("mrarch-render.svg")
                    .add_filter("SVG Vector", &["svg"])
                    .save_file()
                    .unwrap_or_else(|| PathBuf::from("mrarch-render.svg"));
                match std::fs::write(&path, svg.as_bytes()) {
                    Ok(()) => {
                        self.status_message = format!(
                            "Exported layered SVG ({} bytes) → {}",
                            svg.len(),
                            path.display()
                        );
                    }
                    Err(e) => self.status_message = format!("SVG write error: {e}"),
                }
            }
            Err(e) => self.status_message = format!("SVG render error: {e}"),
        }
    }

    fn load_file_path(&mut self, path: &Path) -> Result<(), String> {
        let loaded = Document::load(path).map_err(|e| e.to_string())?;
        self.doc = loaded;
        self.dirty = false;
        self.watch_file(path);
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

        // Process keyboard events with zero VCB/typing collision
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
                egui::Event::Text(text) if !text_input_focused => {
                    for ch in text.chars() {
                        self.handle_vcb_text_char(ch, false);
                    }
                }
                _ => {}
            }
        }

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
                            .hint_text("wall 0 0 6m 0 | slab 6m 4.5m | demo"),
                    );
                    if cmd_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let raw = std::mem::take(&mut self.command_input);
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
                        self.pending_external_doc = None;
                    }
                });
            });
        }

        // Live autocomplete popup when typing in the Rhino Command Bar
        let suggestions = self.autocomplete_suggestions();
        if !suggestions.is_empty() {
            egui::Area::new(egui::Id::new("mrarch_cmd_autocomplete"))
                .fixed_pos(Pos2::new(82.0, 34.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        for (cmd, desc) in suggestions {
                            if ui.selectable_label(false, desc).clicked() {
                                self.command_input = format!("{cmd} ");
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
                            self.active_tool = tool;
                            self.status_message = format!("Tool → {}", tool.label());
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
                                self.dirty = true;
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
                        bodies: self.cached_meshes.clone(),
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

                // Floating Push-to-Talk Voice (V) HUD pill
                if self.voice_ptt_active {
                    draw_voice_hud(ui.painter(), rect);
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

fn draw_voice_hud(painter: &egui::Painter, vp_rect: Rect) {
    let pill = Rect::from_center_size(
        Pos2::new(vp_rect.center().x, vp_rect.top() + 26.0),
        Vec2::new(260.0, 30.0),
    );
    painter.rect_filled(
        pill,
        CornerRadius::same(15),
        Color32::from_rgba_unmultiplied(190, 48, 42, 230),
    );
    painter.text(
        pill.center(),
        Align2::CENTER_CENTER,
        "● VOICE PTT ACTIVE (Press V to stop)",
        egui::FontId::proportional(12.0),
        Color32::WHITE,
    );
}

fn map_egui_key(key: Key) -> Option<StudioKey> {
    match key {
        Key::Num1 => Some(StudioKey::Digit1),
        Key::Num2 => Some(StudioKey::Digit2),
        Key::Num3 => Some(StudioKey::Digit3),
        Key::Num4 => Some(StudioKey::Digit4),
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
