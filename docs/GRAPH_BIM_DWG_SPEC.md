# Node Graph, Rational NURBS, IFC4 & Sheet A-101 Specification (`v0.2.0`)

## 1. Rational NURBS Kernel & Parametric DAG (`mrarch-kernel`, `mrarch-graph`)

- **Curves & Surfaces**: `NurbsCurve3d` & `NurbsSurface3d` in `f64` millimeters with validated finite knot spans & weights, exact quadratic rational circles/arcs, homogeneous `(w*P, w)` cubic/loft interpolation, `Sweep1`, `Revolve`, adaptive tessellation with polar-normal fallback, closed thickened shells (`[0, +thickness]` soffit convention), interior `SharpCrease` horizon silhouettes, and uniformly spaced `EdgeKind::Isocurve` wireframe overlays.
- **22 DAG Nodes**: All 17 core architectural nodes plus 5 NURBS nodes (`NurbsCircleNode`, `NurbsArcNode`, `NurbsInterpCrvNode`, `NurbsLoftNode`, `NurbsVaultRoofNode`) and built-in `preset_courtyard_pavilion_graph()` + `preset_nurbs_vault_pavilion_graph()`.
- **Idempotent Bake & Slider Amendment**: `BakeManifest` maps `(graph_id, node_id, output_index) -> ElementId`, with safe empty-diff `amend_last_op` during continuous slider scrubbing.

## 2. Archicad / Revit Bidirectional IFC (`mrarch-ifc`)

- **Export (`IFC4` `ReferenceView_V1.2`)**: ISO 10303-21 STEP files with deterministic 22-char `GlobalId`s, spatial hierarchy (`IfcProject -> IfcSite -> IfcBuilding -> IfcBuildingStorey`), `IfcWall`, `IfcOpeningElement` + `IfcRelVoidsElement` (`+20 mm` void pad) + `IfcRelFillsElement` (`IfcWindow` / `IfcDoor`), perforated `IfcSlab`, `IfcColumn`, `IfcRoof` (`Slope` in radians matching `PLANEANGLEUNIT`), `IfcStair`, `IfcSpace` (`Qto_SpaceBaseQuantities`), and validated `IfcPolygonalFaceSet` meshes for `NurbsSurface` & `DirectSolid`.
- **Import (`IFC4` & `IFC2X3`)**: Strict duplicate `#id` & `END-ISO-10303-21;` checks, `\X2\...\X0\` UTF-16 CJK round-tripping, length unit auto-scaling (`mm`/`cm`/`m`/`ft`/`in`), `IfcSlab` `IfcRelVoidsElement` through-openings, non-unit scaling/reflection in `IfcMappedItem`, rough-opening void bounds & host-relative swing handedness.

## 3. One-Stop Construction Sheet (`A-101`) & DXF/DWG (`mrarch-dwg`, `mrarch-render`)

- **`Sheet2D` Vector Exports**: Coordinated A3 landscape (`420 × 297 mm`) uniting Floor Plan (`+1.500m`), Section A-A (flush-contact Poché fills preserved), South Elevation, 3D Axonometric, structural column/wall grids & staggered bubbles, two-tier dimensions, level markers, BIM schedule, and title block -> `%PDF-1.4` (exact byte-offset `xref`), XML-escaped `SVG`, and `AC1015` `DXF`/`DWG` (per-viewport `AcDbHatch` loops with `92 = 2` inner hole flags).
- **`render_sheet_preview_png`**: Archival `#FAF9F5` `1536×1088` (64 px-aligned) raster sheet with real `Column`/`Wall` structural bays, North Arrow, metric scale bar, `ROOFS/SHELLS` NURBS counts, and bounded non-overlapping layout.
