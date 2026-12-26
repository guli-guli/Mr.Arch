//! Core shared contract for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Right-handed Z-up, double-precision `f64`, canonical unit millimeters (`mm`).
//! Zero UI, GPU, MCP, or filesystem-watcher dependencies.

pub mod bim;
pub mod document;
pub mod mesh;
pub mod nurbs;
pub mod traits;
pub mod units;

pub use bim::{
    deterministic_ifc_guid, BimElement, ElementCategory, ElementId, Layer, OpeningKind, RoofKind,
    Story, StoryId, WallJustification,
};
pub use document::{
    BakeEntry, BakeManifest, CameraPreset, DeltaReport, Document, DocumentMetadata, NprStyle, Op,
    SectionPlane,
};
pub use mesh::{BodyMesh, EdgeKind, FacePolygon, FeatureEdge};
pub use nurbs::{NurbsCurveData, NurbsSurfaceData};
pub use traits::{CommandExecutor, GraphPreviewSummary, Tessellator};
pub use units::{
    parse_length_mm, polygon_area_2d, snap_mm_to_dxf_370, AlignedDims, BBox3d, CoreError, Plane3d,
    Unit, Vec2d, Vec3d, DXF_LINEWEIGHT_TABLE,
};
