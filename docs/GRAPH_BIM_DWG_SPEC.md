# Node Graph, BIM-Lite & AutoCAD R2000 DXF/DWG Specification

## 1. Grasshopper-Like Parametric DAG (`mrarch-graph`)

- **Typed Ports**: `Number`, `Int`, `Bool`, `Text`, `Vec2`, `Vec3`, `Polyline`, `Element`, `Mesh`, `List`.
- **List Lacing**: `Shortest`, `Longest` (repeats last element), `CrossReference` (Cartesian product). Any empty input list yields an empty output list safely without panicking.
- **Execution & Cache**: Kahn topological sort detects cycles explicitly; per-node content hash (input values + parameter JSON + node kind) skips unchanged downstream recomputation and tracks `cached_nodes` vs `recomputed_nodes`.
- **Catalog (16 Nodes)**: `NumberSlider`, `Point2D`, `Rect2D`, `Polygon2D`, `Grid2D`, `LinearArray`, `PolarArray`, `OffsetCurve`, `WallNode`, `OpeningArrayNode`, `SlabNode`, `ColumnGridNode`, `RoofNode`, `ExtrudeSolidNode`, `StoryRepeaterNode`, `AreaMeasureNode`.
- **Idempotent Bake**: `BakeManifest` maps `(graph_id, node_id, output_index)` → `ElementId` inside `Document`, so re-baking updates existing parametric elements in place instead of duplicating geometry.

## 2. BIM-Lite Quantity Takeoff & Checks (`mrarch-dwg`)

- **Gross Floor Area (GFA)**: Outer slab area minus interior hole voids (courtyards, stairwells).
- **Net Room Area**: Shoelace polygon area of `BimElement::Room`.
- **Wall Gross / Net Area**: Length × height minus hosted openings (`Window`, `Door`, `Archway`).
- **Window-to-Wall Ratio (WWR)**: Only `OpeningKind::Window` glazing area contributes to `glazing_area_m2` (solid `Door` leaves and unglazed `Archway` voids are excluded).
- **Blondel Stair Check**: Evaluates $2R + T \in [590, 650]\;\text{mm}$ with riser/tread comfort warnings.

## 3. AutoCAD R2000 (`AC1015`) DXF & DWG Bridge

- **Header**: `$ACADVER = AC1015`, `$INSUNITS = 4` (mm), world `(0,0)` XREF-aligned coordinates.
- **Tables**:
  - `LTYPE`: `CONTINUOUS`, `DASHED`
  - `STYLE`: `Standard` + CJK-friendly `MRARCH_CJK` referencing Unicode TTF fallback for Chinese room tags
  - `LAYER`: `A-WALL-CUT`, `A-WALL-PROJ`, `A-OPEN-DOOR`, `A-OPEN-WIND`, `A-COLS`, `A-SLAB`, `A-ROOF`, `A-STAIR`, `A-GRID`, `A-ANNO-DIMS`, `A-ANNO-ROOM` with ACI colors and **exact** `snap_mm_to_dxf_370()` integer lineweights.
- **Entities**: Strict `100 / AcDbEntity` + `100 / AcDbPolyline` subclass markers, exact vertex count `90`, `LINE`, `ARC`, `CIRCLE`, `TEXT`, door swing arc + leaf, window triple-line sill/glass symbols, exterior dimension chains, and room area tags.
- **DWG Conversion**: Gracefully probes `dxf2dwg` (LibreDWG) and `ODAFileConverter` in `PATH`, returning a structured conversion status report when absent.
