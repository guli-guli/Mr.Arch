//! Bidirectional ISO 10303-21 STEP `.ifc` (`IFC4` & `IFC2X3`) engine for **Mr.Arch**
//! (`Projects · 2026.10`), engineered for clean interoperability with **Archicad 27/29**
//! and **Autodesk Revit**.
//!
//! - [`export_ifc4_step`]: Exports a canonical `f64`-millimeter [`mrarch_core::Document`]
//!   and optional tessellated [`mrarch_core::BodyMesh`] slice to a strict `IFC4`
//!   `ReferenceView_V1.2` STEP file with deterministic 22-character `GlobalId`s,
//!   native parametric `IfcWall`, `IfcOpeningElement` + `IfcWindow` / `IfcDoor`,
//!   perforated `IfcSlab` (`IfcArbitraryProfileDefWithVoids`), `IfcColumn`, `IfcRoof`,
//!   `IfcStair`, `IfcSpace` (`Qto_SpaceBaseQuantities`), and `IfcBuildingElementProxy`
//!   (`IfcPolygonalFaceSet`) freeform NURBS / solid meshes.
//! - [`import_ifc_step`]: Recursive ISO 10303-21 STEP lexer, `\X2\...\X0\` UTF-16 CJK decoder,
//!   unit auto-detector (`MILLI.METRE`, `METRE`, `FOOT`, `CENTI.METRE`, `INCH`), chained
//!   `IfcLocalPlacement` 3D transform resolver, and semantic BIM reconstructor supporting
//!   both `IFC4` and `IFC2X3`.

pub mod export;
pub mod import;
pub mod nurbs_tess;
pub mod step;

pub use export::{export_ifc4_file, export_ifc4_step};
pub use import::{import_ifc_file, import_ifc_step, import_ifc_step_with_report, IfcImportReport};
pub use step::{
    decode_step_string, encode_step_string, encode_step_string_content, parse_step_file, IfcError,
    IfcSchema, StepEntity, StepFile, StepHeader, StepValue,
};

#[cfg(test)]
mod tests;
