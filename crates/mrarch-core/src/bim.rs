//! BIM-Lite semantic building elements, stories, layers, and architectural enums.

use crate::mesh::BodyMesh;
use crate::nurbs::NurbsSurfaceData;
use crate::units::Vec2d;
use serde::{Deserialize, Serialize};

pub type ElementId = u64;
pub type StoryId = u32;

/// Official IFC 64-character Base64 alphabet for 22-character `GlobalId` compression.
const IFC_B64: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";

/// Generates a deterministic, spec-compliant 22-character IFC `GlobalId` from a
/// project seed and `ElementId` (first char always in `'0'..='3'` per 128-bit IFC rules).
pub fn deterministic_ifc_guid(project_seed: &str, element_id: ElementId) -> String {
    // Two independent FNV-1a 64-bit hashes producing a stable 128-bit ID
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for b in project_seed.bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 ^= u64::from(b.wrapping_add(0x5d));
        h2 = h2.wrapping_mul(0x0100_0000_01b3);
    }
    for b in element_id.to_le_bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 ^= u64::from(b ^ 0xa5);
        h2 = h2.wrapping_mul(0x0100_0000_01b3);
    }
    let val: u128 = (u128::from(h1) << 64) | u128::from(h2);
    let mut out = String::with_capacity(22);
    // Top 2 bits encoded first (range 0..=3), followed by 21 × 6-bit groups
    out.push(IFC_B64[((val >> 126) & 0x3) as usize] as char);
    for i in (0..21).rev() {
        let idx = ((val >> (i * 6)) & 0x3f) as usize;
        out.push(IFC_B64[idx] as char);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ElementCategory {
    Wall,
    Opening,
    Glazing,
    DoorLeaf,
    Slab,
    Column,
    Roof,
    Stair,
    Room,
    DirectSolid,
    NurbsSurface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WallJustification {
    #[default]
    Center,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpeningKind {
    Window,
    Door,
    Archway,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RoofKind {
    Flat,
    Gable {
        pitch_deg: f64,
        ridge_along_x: bool,
        overhang_mm: f64,
    },
    Shed {
        pitch_deg: f64,
        overhang_mm: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Story {
    pub id: StoryId,
    pub name: String,
    pub elevation_mm: f64,
    pub height_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub aia_code: String,
    pub color_rgb: [u8; 3],
    pub lineweight_mm: f64,
    pub visible: bool,
    pub locked: bool,
}

impl Layer {
    pub fn default_architectural_layers() -> Vec<Self> {
        vec![
            Self {
                name: "Walls".into(),
                aia_code: "A-WALL-CUT".into(),
                color_rgb: [28, 28, 30],
                lineweight_mm: 0.50,
                visible: true,
                locked: false,
            },
            Self {
                name: "Openings".into(),
                aia_code: "A-OPEN-WIND".into(),
                color_rgb: [46, 118, 166],
                lineweight_mm: 0.25,
                visible: true,
                locked: false,
            },
            Self {
                name: "Doors".into(),
                aia_code: "A-OPEN-DOOR".into(),
                color_rgb: [130, 82, 48],
                lineweight_mm: 0.25,
                visible: true,
                locked: false,
            },
            Self {
                name: "Slabs".into(),
                aia_code: "A-SLAB".into(),
                color_rgb: [120, 120, 124],
                lineweight_mm: 0.25,
                visible: true,
                locked: false,
            },
            Self {
                name: "Columns".into(),
                aia_code: "A-COLS".into(),
                color_rgb: [60, 56, 52],
                lineweight_mm: 0.35,
                visible: true,
                locked: false,
            },
            Self {
                name: "Roofs".into(),
                aia_code: "A-ROOF".into(),
                color_rgb: [84, 72, 62],
                lineweight_mm: 0.30,
                visible: true,
                locked: false,
            },
            Self {
                name: "Stairs".into(),
                aia_code: "A-STAIR".into(),
                color_rgb: [90, 90, 96],
                lineweight_mm: 0.20,
                visible: true,
                locked: false,
            },
            Self {
                name: "Rooms".into(),
                aia_code: "A-ANNO-ROOM".into(),
                color_rgb: [64, 96, 84],
                lineweight_mm: 0.13,
                visible: true,
                locked: false,
            },
        ]
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum BimElement {
    Wall {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        start: Vec2d,
        end: Vec2d,
        thickness_mm: f64,
        height_mm: f64,
        #[serde(default)]
        base_offset_mm: f64,
        #[serde(default)]
        justification: WallJustification,
        /// Explicit orientation for facade/WWR reporting (left normal of `end - start`).
        #[serde(default = "default_true")]
        exterior_side_left: bool,
        material: String,
    },
    Opening {
        id: ElementId,
        name: String,
        host_wall_id: ElementId,
        opening_kind: OpeningKind,
        /// Center distance from `host_wall.start` along the wall axis (`mm`).
        offset_along_mm: f64,
        width_mm: f64,
        height_mm: f64,
        /// Height above host wall base (`>= 0.0`, allowing full-height doors & archways).
        sill_height_mm: f64,
        #[serde(default = "default_true")]
        swing_positive: bool,
    },
    Slab {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        outer_loop: Vec<Vec2d>,
        #[serde(default)]
        holes: Vec<Vec<Vec2d>>,
        thickness_mm: f64,
        #[serde(default)]
        offset_mm: f64,
        material: String,
    },
    Column {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        center: Vec2d,
        width_mm: f64,
        depth_mm: f64,
        height_mm: f64,
        #[serde(default)]
        circular: bool,
        material: String,
    },
    Roof {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        footprint: Vec<Vec2d>,
        thickness_mm: f64,
        base_elevation_mm: f64,
        roof_kind: RoofKind,
        material: String,
    },
    Stair {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        start: Vec2d,
        end: Vec2d,
        width_mm: f64,
        total_rise_mm: f64,
        riser_count: u32,
        slab_thickness_mm: f64,
    },
    Room {
        id: ElementId,
        name: String,
        story_id: StoryId,
        category: String,
        boundary: Vec<Vec2d>,
    },
    DirectSolid {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        mesh: BodyMesh,
    },
    NurbsSurface {
        id: ElementId,
        name: String,
        story_id: StoryId,
        layer: String,
        surface: NurbsSurfaceData,
        material: String,
    },
}

impl BimElement {
    pub fn id(&self) -> ElementId {
        match self {
            BimElement::Wall { id, .. }
            | BimElement::Opening { id, .. }
            | BimElement::Slab { id, .. }
            | BimElement::Column { id, .. }
            | BimElement::Roof { id, .. }
            | BimElement::Stair { id, .. }
            | BimElement::Room { id, .. }
            | BimElement::DirectSolid { id, .. }
            | BimElement::NurbsSurface { id, .. } => *id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            BimElement::Wall { name, .. }
            | BimElement::Opening { name, .. }
            | BimElement::Slab { name, .. }
            | BimElement::Column { name, .. }
            | BimElement::Roof { name, .. }
            | BimElement::Stair { name, .. }
            | BimElement::Room { name, .. }
            | BimElement::DirectSolid { name, .. }
            | BimElement::NurbsSurface { name, .. } => name,
        }
    }

    pub fn category(&self) -> ElementCategory {
        match self {
            BimElement::Wall { .. } => ElementCategory::Wall,
            BimElement::Opening { .. } => ElementCategory::Opening,
            BimElement::Slab { .. } => ElementCategory::Slab,
            BimElement::Column { .. } => ElementCategory::Column,
            BimElement::Roof { .. } => ElementCategory::Roof,
            BimElement::Stair { .. } => ElementCategory::Stair,
            BimElement::Room { .. } => ElementCategory::Room,
            BimElement::DirectSolid { .. } => ElementCategory::DirectSolid,
            BimElement::NurbsSurface { .. } => ElementCategory::NurbsSurface,
        }
    }
}
