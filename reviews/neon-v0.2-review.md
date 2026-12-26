# Mr.Arch v0.2.0 — Round 2 Adversarial Rust Code Review (Neon)

**Reviewer**: Neon (Mist Architect / 岚·建筑设计 Engineering Review)  
**Target Workspace**: `/Users/bo/Agent/20 Dev/Mr. Arch`  
**Verification Commands Run** (isolated `CARGO_TARGET_DIR=/tmp/mrarch-rev-neon`, offline `--locked`):
- `cargo test -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-ifc -p mrarch-server -p mrarch-ai --locked` — **PASS** (all unit/integration/doc tests green: `mrarch-ai` 57, `mrarch-dwg` 28, `mrarch-graph` 20 + 1 doctest, `mrarch-ifc` 11, `mrarch-kernel` 44, `mrarch-server` 11)
- `cargo clippy -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-ifc -p mrarch-server -p mrarch-ai --all-targets --locked -- -D warnings` — **PASS** (zero crate warnings; 2 workspace manifest warnings for unused workspace deps `mrarch-ifc`, `mrarch-server`)
- Brand naming compliance scan across `crates/**` — **PASS** (compliant with `岚` / `岚·建筑设计` / `Mist Architect` / `Mr.Arch Contributors`)

---

## Executive Verdicts

| PR | Scope | Verdict | P0 | P1 | P2 |
| --- | --- | --- | :---: | :---: | :---: |
| **PR #10 (Astra 6.3)** | `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg` | **Request Changes** | 1 | 5 | 2 |
| **PR #11 (Carbon)** | `mrarch-ifc`, `mrarch-server`, `mrarch-ai` | **Request Changes** | 3 | 7 | 3 |

---

## PR #10 (Astra 6.3) — `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`

**Verdict: Request Changes**

The rational NURBS math (`Cox-de Boor`, Bernstein root finding, Boehm knot insertion, natural cubic lofting) and A3 `Sheet2D` SVG/PDF/DXF architecture are remarkably clean and well-structured, but there is one cross-crate P0 tessellation failure on pole surfaces and five P1 geometry/rendering/sheet defects that affect real architectural models.

### P0 Findings

#### [PR10-P0-1] `NurbsSurface3d::to_body_mesh` errors on degenerate poles, silently dropping `CIRCLE` NURBS disks and revolved domes/cones
- **Location**: `crates/mrarch-kernel/src/nurbs.rs:654-660`, `crates/mrarch-kernel/src/lib.rs:444-452` (interacts with `crates/mrarch-ai/src/nurbs_geom.rs:117-140`)
- **Reproduction**:
  1. Execute `CIRCLE 6000,4000,0 3000mm` via `mrarch-ai`'s `RhinoCommandExecutor` (producing a `BimElement::NurbsSurface` via `build_nurbs_disk_surface`, where `control_grid[i][1] == center` for all `i`), or revolve any profile whose endpoint lies on the revolution axis (`NurbsSurface3d::revolve`).
  2. Call `DocumentTessellator.try_tessellate_document(&doc)` or `DocumentTessellator.tessellate_document(&doc)`.
  3. At `v = 1.0`, `du == Vec3d::ZERO`, so `du.cross(dv).try_normalize()` returns `None` -> `Err(KernelError::Geometry("singular surface normal"))`. `tessellate_document()` silently discards the element via `.filter_map(|e| tessellate_element(doc, e).ok())`, causing every planar NURBS circle (and dome apex) to vanish from 3D viewport rendering, NPR PNG/SVG, and DXF/Sheet exports.
- **Concrete Fix**: At boundary/pole stations where `du.cross(dv)` is near zero, evaluate the limiting normal by nudging the parameter inward along the non-degenerate axis (`u ± 1e-6 * span_u` or `v ± 1e-6 * span_v`) and falling back to adjacent triangle normals; skip emitting zero-area degenerate triangles at collapsed poles rather than returning `Err`.

### P1 Findings

#### [PR10-P1-1] Cross-element `seen` deduplication breaks Poché wall/slab/roof closure in `Section A-A` and flush contacts
- **Location**: `crates/mrarch-dwg/src/slice.rs:342-343`, `crates/mrarch-dwg/src/sheet.rs:98-107`, `crates/mrarch-dwg/src/sheet.rs:475-489`
- **Reproduction**:
  1. Bake `preset_courtyard_pavilion_graph()` (or any building where walls sit flush on a floor slab at `z = 0` and roofs sit flush on walls at `z = 3300`).
  2. Call `compose_architectural_sheet(&doc, &bodies, &SheetOptions::default())`.
  3. In `Section A-A`, `slice()` slices Slab #1 first and adds its top cut edge (`z = 0`) to `seen`. When each Wall (`z ∈ [0, 3300]`) is sliced next, `remove_coincident(seg, &seen)` strips the wall's bottom edge at `z = 0`, leaving an **open** (`closed: false`) 3-sided `"A-WALL-CUT"` polyline.
  4. `View::place()` (`sheet.rs:98`) only re-stitches `"A-WALL-CUT"` runs (not `"A-SLAB"`, `"A-ROOF"`, or `"A-COLS"`), and has no matching wall edge at `z = 0` to close the loop. `cut_groups()` (`sheet.rs:478`) drops every `!l.closed` polyline, so **all walls resting on the slab lose their Poché fill completely** in SVG, PDF, and DXF `HATCH`. (This escaped `tests.rs:640` because `sheets::sample()` accidentally left a 100 mm gap between slab `z = 0` and wall `z = 100`.)
- **Concrete Fix**: Separate Poché fill boundary extraction from stroke deduplication. Keep per-body closed loops (stripping only `internal_contact` seams so mitered/T-joined walls still merge across shared contacts, NOT cross-element `seen` segments from slabs/roofs/columns), and run `remove_coincident(..., &seen)` only on stroke segments or emit intact fill loops alongside deduplicated strokes.

#### [PR10-P1-2] `NurbsSurface3d::to_body_mesh` omits silhouette-candidate interior edges, puts wrong normals on the 4 corner vertical edges, and misclassifies open boundaries as `SharpCrease`
- **Location**: `crates/mrarch-kernel/src/nurbs.rs:682-714` (interacts with `crates/mrarch-render/src/raster.rs:1161-1182` and `crates/mrarch-app/src/viewport_gl.rs:423-446`)
- **Reproduction**:
  1. Tessellate `preset_nurbs_vault_pavilion_graph()` or a revolved cylinder (`revolve(..., TAU, 1.0)`) via `DocumentTessellator` and render with `mrarch-render::render_png` / `render_svg` or `mrarch-app`'s OpenGL viewport.
  2. Because `to_body_mesh` never emits interior facet edges as `EdgeKind::SharpCrease` with `(normal_a, normal_b)` (only sparse `EdgeKind::Isocurve` with `normal_b: None`, which `classify_edge_tier` never promotes to `EdgeTier::Silhouette`), curved NURBS vault crests and cylindrical walls render with **no view-dependent silhouette outline** (unlike circular `Column`s in `mrarch-kernel/src/lib.rs:514-523`).
  3. For thickened open shells (`solid && !closed_u && !closed_v`), lines 709–713 emit the 4 vertical corner edges via `feature(&mut mesh, corner, corner + top, EdgeKind::SharpCrease, None)`. This assigns `normal_a = Some(soffit_normal)` (bottom skin normal, not a side-rim normal) and `normal_b = None`, so `classify_edge_tier` can never promote those corners to `EdgeTier::Silhouette`.
  4. When `thickness_mm == 0.0` (`!solid`), perimeter edges are tagged `EdgeKind::SharpCrease` instead of `EdgeKind::Boundary`, downgrading them to thinner `Crease` weight (`0.95 px` vs `1.25 px` in `TechnicalPen`).
- **Concrete Fix**:
  - Emit interior grid edges of `NurbsSurface` as `EdgeKind::SharpCrease` carrying their two adjacent facet normals `(Some(n_left), Some(n_right))` — both `mrarch-render/src/raster.rs:1176` and `viewport_gl.rs:431` already suppress smooth interior creases (`na.dot(nb) > 0.85`) while promoting horizon edges (`fa * fb <= 0`) to bold silhouettes.
  - On the 4 corner vertical edges, populate `normal_a` and `normal_b` with the two adjacent side-rim face normals.
  - Tag `boundary && !solid` edges as `EdgeKind::Boundary`.

#### [PR10-P1-3] `EdgeKind::Isocurve` stride formula collapses to wireframe density for `limit <= 16`, bunches under adaptive refinement, and omits vault soffit isocurves
- **Location**: `crates/mrarch-kernel/src/nurbs.rs:682-706`
- **Reproduction**:
  1. Call `NurbsSurface3d::to_body_mesh(..., 15, 15)` (or any surface whose `stations()` returns `<= 16` samples along U or V).
  2. `((limit - 1) / 8).max(1)` evaluates to `15 / 8 == 1`, so `pos.is_multiple_of(1)` is true for **every** interior index — emitting 14 of 15 grid rows/columns as `Isocurve`s (dense wireframe clutter), then abruptly dropping by half to 7 at `limit = 17`.
  3. On adaptively refined surfaces (`stations()` inserting extra subdivisions in high-curvature strips), stepping by array index `pos` clusters isocurves unevenly.
  4. On thickened shells (`solid == true`), isocurves are only emitted on the top skin (`x + top, y + top`), leaving the underside soffit completely bare of isocurves in interior/eye-level views.
- **Concrete Fix**: Pick a deterministic target count (e.g., `4..=6` interior isocurves per axis, capped at `limit.saturating_sub(2) / 2`) spaced uniformly in normalized parameter space (`u` / `v`), selecting the closest station index for each target parameter; optionally emit matching soffit isocurves on solid shells so interior vault views remain legible.

#### [PR10-P1-4] `compose_architectural_sheet` (`mrarch-dwg`) diverges from `render_sheet_preview_png` (`mrarch-render`) on unclamped section cuts, grid-bubble/title collisions, and layout conventions
- **Location**: `crates/mrarch-dwg/src/sheet.rs:21, 197, 389-415` vs `crates/mrarch-render/src/sheet.rs:64, 284-289, 535-557`
- **Reproduction**:
  1. Compose an A3 sheet for a compact building (e.g., `6 m × 4 m` tea pavilion, `y ∈ [0, 4000]`) with `SheetOptions::default()` (`section_y_mm = 4500.0`). `mrarch-dwg` slices empty air at `y = 4500` and omits the `A-A` section marker on the Floor Plan, whereas `mrarch-render` (`resolve_section_cut_y`) clamps/centers the cut at `y = 2000`.
  2. Compose a sheet where the plan fills its Y fit budget (`size.y / scale == 102 mm` in `sheet.rs:390`). The plan extends to `hi.y = 219 + 51 = 270 mm`, placing top grid bubbles at `center.y = 275..280 mm` (radius `2.4 mm` -> top `282.4 mm`), overlapping the `"01 / Floor Plan"` title at `y = 282 mm`.
  3. Layout/metrics drift: `mrarch-dwg` places a horizontal bottom title block + a BIM Quantity Takeoff box inside the Section A-A quadrant (`y ∈ [153, 172]`), while `mrarch-render` uses a right-hand vertical title panel and omits `NurbsSurface` shell count/volume from its BIM summary.
- **Concrete Fix**: Resolve `cut_z_mm` and `section_y_mm` against `bb` when out of bounds (matching `mrarch-render`), align default `section_y_mm` (`3600.0` or `bb.center().y`), tighten Floor Plan Y fit from `102 mm` to `~90 mm` (or shift `pv` center Y to `213 mm`) so staggered bubbles clear `y = 282`, and synchronize title-block/takeoff fields between both sheet renderers.

#### [PR10-P1-5] `mrarch-dwg` PDF Type-1 CJK fallback destructively collapses arbitrary CJK/Latin-1 text to `"[label]"` (causing title-block overflow) and `arc()` divides by zero on zero-sweep arcs
- **Location**: `crates/mrarch-dwg/src/pdf.rs:7-32, 58-60` (interacts with `crates/mrarch-dwg/src/sheet.rs:299-310`)
- **Reproduction**:
  1. Create a document with rooms `"客厅"`, `"主卧"`, `"书房"` or author `"张工"` / `"Studio Müller"`, compose a `Sheet2D`, and call `export_sheet_pdf(&sheet)`.
  2. Every CJK room renders identically as `"[label]  24.00 m2"`, `"[label]  18.00 m2"`, etc., and `"Studio Müller"` corrupts to `"Studio M[label]ller"` despite `/Encoding /WinAnsiEncoding` supporting Latin-1 `ü` (`0xFC`).
  3. Because `sheet.rs::fitted()` computes font height from the original 2-character CJK string (`height = 4.4`), replacing 2 chars with 7-char `"[label]"` makes the string ~3.5× wider and overflows narrow title-block cells (`DRAWN BY` / `SHEET`).
  4. Passing an `Arc2D` with `start_deg == end_deg` (`sweep == 0.0`) into `pdf.rs:59` yields `count = 0`, `step = 0.0 / 0.0 = NaN`, and writes a stray moveto with no path.
- **Concrete Fix**: Preserve WinAnsi Latin-1 code points (or transliterate cleanly), re-fit text width/height in `pdf.rs::text()` after ASCII substitution so fallback text never overflows cells, avoid colliding identical `[label]` tags (or embed a subset CJK/CID font for full CJK fidelity), and add `if !sweep.is_finite() || sweep <= 1e-6 { return; }` at the top of `pdf.rs::arc()`.

### P2 Findings

#### [PR10-P2-1] Curved NURBS meshes render flat-faceted in `mrarch-render`, and `preset_nurbs_vault_pavilion_graph` column heads protrude ~55 mm outboard of the vault eaves
- **Location**: `crates/mrarch-kernel/src/nurbs.rs:721-726`, `crates/mrarch-render/src/section.rs:206-220`, `crates/mrarch-graph/src/preset.rs:163-190`
- **Details**: `to_body_mesh` populates smooth vertex normals in `mesh.normals` but also pushes flat per-triangle `FacePolygon`s into `mesh.faces`, causing `mrarch-render::extract_render_triangles` to take the `faces` branch with flat triangle normals. In `preset_nurbs_vault_pavilion_graph`, the 300 mm circular cedar columns sit centered on `y = 0` and `y = 9000`, so their outer rim (`y = -150 mm` / `9150 mm`) extends slightly past the vault's eave overhang (`~95 mm`).
- **Concrete Fix**: Either preserve per-vertex normals through `ClippedTriangle` for smooth shading on `NurbsSurface`, or keep `preset` columns inset by `150 mm` (`y = 150` / `8850`, `dy = 8700`) or extend vault `depth` by `+300 mm` so the canopy fully shelters the cedar column caps.

#### [PR10-P2-2] `export_sheet_svg` omits `&apos;` escaping and finiteness guards, and DXF `cut_groups()` merges `"A-WALL-CUT"` hatches across disconnected viewports
- **Location**: `crates/mrarch-dwg/src/sheet.rs:467-489, 503-545`, `crates/mrarch-dwg/src/dxf.rs:212-235`
- **Details**: `sheet.rs::escaped()` escapes `& < > "` but not `'` (`&apos;`), `export_sheet_svg` does not guard `is_finite()` on line/polyline vertices (unlike `dxf.rs`), and `View::place` sets `element_id: 0` on all re-stitched `"A-WALL-CUT"` loops so Plan and Section A-A share a single cross-viewport DXF `HATCH` entity.
- **Concrete Fix**: Add `.replace('\'', "&apos;")` to `escaped()`, skip non-finite primitives in `export_sheet_svg`, and tag each viewport's stitched cut loops with a distinct view group ID.

---

## PR #11 (Carbon) — `mrarch-ifc`, `mrarch-server`, `mrarch-ai`

**Verdict: Request Changes**

The STEP lexer/encoder, IFC4/IFC2X3 relationship indexing, wall-opening lock grouping, and bilingual voice engine have strong foundations and comprehensive test coverage, but there are three P0 defects (singular `CIRCLE` NURBS disks, negative-weight `ARC` sweeps > 360°, and non-atomic in-memory/disk commit ordering in `TeamworkStore::handle_send`) plus seven P1 interoperability, protocol, and UX defects.

### P0 Findings

#### [PR11-P0-1] `mrarch-ai` `build_nurbs_disk_surface` (`CIRCLE`) creates a singular pole incompatible with `mrarch-kernel` tessellation
- **Location**: `crates/mrarch-ai/src/nurbs_geom.rs:117-140`, `crates/mrarch-ai/src/rhino_cmd.rs:2855-2870` (cross-crate with `crates/mrarch-kernel/src/nurbs.rs:654-659`)
- **Reproduction**:
  1. Run `CIRCLE 6000,4000,0 3000mm` in `RhinoCommandExecutor`.
  2. Pass the resulting `Document` to `mrarch_kernel::DocumentTessellator`.
  3. Because `control_grid[i][1] = center` for all `i`, `du == Vec3d::ZERO` at `v = 1.0`, causing `mrarch-kernel` to reject the surface with `KernelError::Geometry("singular surface normal")` and drop it from all renders and DXF/Sheet exports.
- **Concrete Fix**: Avoid a collapsed pole in `build_nurbs_disk_surface` (e.g., use a small non-zero inner radius or a non-singular bi-quadratic rational square-to-circle patch, or extrude a small ribbon when `extrude` is omitted) alongside the pole-normal fix in PR #10.

#### [PR11-P0-2] `mrarch-ai` `build_planar_nurbs_arc` accepts `|sweep| > 360°`, generating `w_mid <= 0` and astronomical control points rejected by `mrarch-kernel`
- **Location**: `crates/mrarch-ai/src/nurbs_geom.rs:163-184` (vs `crates/mrarch-kernel/src/nurbs_data.rs:47-48`)
- **Reproduction**:
  1. Run `ARC 0,0 2000 0 720` or `ARC 0,0 2000 0 800` in `RhinoCommandExecutor`.
  2. `n_segs` is clamped to `4` without checking `sweep_rad.abs() <= TAU`. At `720°`, `seg_sweep = π`, `w_mid = cos(π/2) ≈ 6.12e-17`, placing control points at `~3.2e19 mm` and corrupting `scene_bbox`. At `800°`, `w_mid < 0`, creating negative rational weights that violate `mrarch-kernel::nurbs_data::valid_surface` (`*w > 0.`) and produce homogeneous zero-crossings / asymptotes during evaluation.
- **Concrete Fix**: Enforce `sweep_rad.abs() <= std::f64::consts::TAU + 1e-9` (or reject `> 360°`, matching `mrarch-kernel/src/nurbs_data.rs:47`) and validate `w_mid > 1e-6` before constructing control points.

#### [PR11-P0-3] `TeamworkStore::handle_send` mutates in-memory state and appends `changelog.jsonl` before `persist_snapshot_and_reservations()`, risking split-brain corruption on I/O failure or restart
- **Location**: `crates/mrarch-server/src/store.rs:664-670`, `crates/mrarch-server/src/store.rs:212-271`
- **Reproduction**:
  1. In `handle_send` (`store.rs:664-670`), `append_changelog_disk(&entry)?` succeeds, then `self.reservations`, `self.doc`, and `self.changelog` are overwritten in memory, and finally `self.persist_snapshot_and_reservations()?` runs.
  2. If `persist_snapshot_and_reservations()` fails (e.g., disk full, permission error, or crash between writes), the HTTP request returns 500 while the mutated revision remains live in memory. On restart, `load_from_project_dir` reloads the older `snapshot.mrarch.json` alongside the newer `changelog.jsonl` without replaying trailing entries, permanently desynchronizing `doc.revision` from `changelog`.
- **Concrete Fix**: Persist the updated snapshot & reservations (from `committed_doc` and `next_reservations` clones) *before* mutating `self.*` in memory; on startup in `load_from_project_dir`, replay any `changelog` entries with `entry.revision > doc.revision` (or truncate uncommitted tail) so disk recovery is always self-consistent.

### P1 Findings

#### [PR11-P1-1] `mrarch-ifc` fallback NURBS tessellator offsets symmetrically (`±thickness/2`) instead of soffit-upward (`[0, +thickness]`) and emits non-manifold internal diaphragms on closed shells
- **Location**: `crates/mrarch-ifc/src/nurbs_tess.rs:124-167` vs `crates/mrarch-kernel/src/nurbs.rs:629-663`
- **Reproduction**:
  1. Export a `Document` containing `preset_nurbs_vault_pavilion_graph()` via `export_ifc4_step(&doc, &[])` (empty `bodies`) vs `export_ifc4_step(&doc, &kernel_bodies)`.
  2. With empty `bodies`, `nurbs_tess.rs` offsets `±thick * 0.5`, dropping the vault soffit `75 mm` downward into the cedar column caps (`z = 3225 mm` vs `3300 mm` in `mrarch-kernel`).
  3. Exporting a closed NURBS shell (e.g., an extruded `CIRCLE` cylinder or revolved ring) via `export_ifc4_step(&doc, &[])` unconditionally stitches all 4 perimeter borders (`nurbs_tess.rs:155-167`), creating two internal coplanar diaphragm walls inside an `IfcPolygonalFaceSet` marked `Closed = .T.` (non-manifold in Archicad/Revit).
- **Concrete Fix**: Offset `[0, +thick]` along `grid_normals` to match `mrarch-kernel`'s soffit-origin convention, and check `closed_u` / `closed_v` seam coincidence before emitting border stitching quads.

#### [PR11-P1-2] `mrarch-ifc` `emit_polygonal_face_set` can emit invalid IFC4 faces (duplicate indices / `internal_contact` faces), `Pset_RoofCommon.Slope` violates `RADIAN` unit assignment, and stub walls swap length/thickness on import
- **Location**: `crates/mrarch-ifc/src/export.rs:230-271, 344, 907, 1342`, `crates/mrarch-ifc/src/import.rs:1387-1404, 1572-1575`
- **Reproduction**:
  1. **Face validity**: Passing a `BodyMesh` whose `faces` contain `internal_contact: true` or vertices collapsing under micron quantization into `emit_polygonal_face_set` emits internal diaphragms or invalid `< 3` distinct-vertex `IFCINDEXEDPOLYGONALFACE` loops (only the `mesh.triangles` branch checks `a == b || b == c || a == c`).
  2. **Angle unit mismatch**: `export.rs:344` declares `IFCSIUNIT(*,.PLANEANGLEUNIT.,$,.RADIAN.)`, yet `export.rs:907` writes `pitch_deg` (e.g. `24.0` degrees) inside `IFCPLANEANGLEMEASURE(24.)`. Archicad 27/29 and Revit interpret `24.` as 24 radians (`1,375°`). Conversely, importing an Archicad/Revit IFC4 roof with `Slope = IFCPLANEANGLEMEASURE(0.384)` reads it as `0.38°` because `import.rs:1572` ignores `PLANEANGLEUNIT`.
  3. **Stub wall swap**: A short masonry pier wall (`length = 200 mm`, `thickness = 240 mm`) hits `x_dim >= y_dim` (`false`) in `import.rs:1387`, swapping `len` and `thick` and computing the wrong `WallJustification` even when an explicit `'Axis'` `Curve2D` is present.
  4. **Coplanar void**: `export.rs:1342` sets `IfcOpeningElement` thickness to exact `host.thickness_mm`, risking coplanar boolean skins in Archicad/Revit CSG voiding.
- **Concrete Fix**: Skip `fp.internal_contact` and deduplicate/validate `>= 3` distinct indices in `emit_polygonal_face_set`; emit `pitch_deg.to_radians()` in `IFCPLANEANGLEMEASURE` and convert radians->degrees when importing radian-unit IFC files; prefer `'Axis'` orientation over `x_dim >= y_dim` when present; pad `void_prof` depth by `+20.0 mm`.

#### [PR11-P1-3] `TeamworkClient::connect()` only attempts the first resolved `SocketAddr` (breaking `http://localhost:...` on macOS) and 10s sync timeouts freeze `mrarch-app`'s UI thread on unreachable servers
- **Location**: `crates/mrarch-server/src/client.rs:56, 76-85` (interacts with `crates/mrarch-app/src/studio.rs:319-340, 2525-2610`)
- **Reproduction**:
  1. Bind `TeamworkServer::bind("127.0.0.1:7878", dir)` on macOS and connect with `TeamworkClient::new("http://localhost:7878")`.
  2. `to_socket_addrs()` yields `[::1]:7878` before `127.0.0.1:7878`. `connect()` calls `addrs.next()` once and fails immediately with `ConnectionRefused` without trying `127.0.0.1:7878`.
  3. Pointing `TeamworkUiBridge` at a firewalled/blackholed IP triggers `connect_timeout(10s)` synchronously on `StudioApp`'s egui thread (plus up to `10s` write + `10s` read), freezing the desktop UI for 10–30 seconds per button click.
- **Concrete Fix**: Iterate through all resolved `SocketAddr`s sharing a single overall deadline (`Instant::now() + self.timeout`) before returning the last error, and configure a bounded short timeout (e.g., `2s`) or background channel when bridging `TeamworkClient` to `TeamworkUiBridge`.

#### [PR11-P1-4] `TeamworkClient` mangles `ProjectNotFound` error text & misclassifies `element_not_found`; `handle_send` lacks `host_wall_id` lock check on `UpdateElement` and omits `id_remap` for `TeamworkUiBridge` sync
- **Location**: `crates/mrarch-server/src/client.rs:144-149`, `crates/mrarch-server/src/protocol.rs:11, 152-159`, `crates/mrarch-server/src/store.rs:521-545`
- **Reproduction**:
  1. Calling `client.join("missing", "alice")` returns `TeamworkError::ProjectNotFound("Project 'missing' not found")`, whose `Display` formats as `"Project 'Project 'missing' not found' not found"`. Missing element errors (`code: "element_not_found"`) decode as `TeamworkError::BadRequest` instead of `TeamworkError::ElementNotFound`.
  2. In `store.rs:521-545`, if a user reserves Opening `#2` on Wall `#1` and sends `Op::UpdateElement` changing `host_wall_id` to Wall `#9` (owned by another user or unreserved), `handle_send` only checks ownership of `#2`, never the target `host_wall_id` `#9`.
  3. When `handle_send` rebases colliding locally allocated IDs (e.g., local `#6 -> #7`), `SendResponse` omits `id_remap`, so a `TeamworkUiBridge` cannot reconcile local `Document` IDs, `active_selection`, or `bake_manifest` without discarding local state via a full `fetch_snapshot`.
- **Concrete Fix**: Unwrap/fix `ProjectNotFound` Display or pass raw project ID in `ErrorPayload`; parse `element_not_found` cleanly; enforce `check_owned(*host_wall_id, ...)` on `Op::UpdateElement` for `Opening`s; add `#[serde(default)] pub id_remap: BTreeMap<ElementId, ElementId>` to `SendResponse`.

#### [PR11-P1-5] `mrarch-server` HTTP parser has unbounded `read_line` allocations in `read_header_lines` and `read_chunked_body`
- **Location**: `crates/mrarch-server/src/http.rs:88-107, 130-154`
- **Reproduction**:
  1. Send a request or chunked response with a multi-hundred-megabyte line containing no `\n` (either in headers, chunk-size line, or chunk trailers).
  2. `BufRead::read_line` buffers the entire stream into RAM before `total_bytes > MAX_HEADER_BYTES` is ever evaluated (and `read_chunked_body` has no size cap on chunk-size or trailer lines at all).
- **Concrete Fix**: Replace raw `reader.read_line` with a bounded line reader using `reader.by_ref().take(remaining_limit)` enforcing `MAX_HEADER_BYTES` across headers/trailers and a tight limit (e.g., 4 KiB) per chunk-size line; also combine repeated HTTP header fields with `, ` instead of overwriting.

#### [PR11-P1-6] `RhinoCommandExecutor` `LOFT` silently lofts deleted/undone ghost curves, and `build_nurbs_loft_surface` fails to interpolate middle profiles on 3+ rational curves
- **Location**: `crates/mrarch-ai/src/rhino_cmd.rs:1441-1452, 2390-2398, 3087-3130`, `crates/mrarch-ai/src/nurbs_geom.rs:423-441`
- **Reproduction**:
  1. Run `CIRCLE 0,0,0 2000; CIRCLE 0,0,3000 1500` -> `DEL 2` (or `UNDO`) -> `LOFT`. Because `CurveRegistry` is never pruned on `DEL`/`UNDO`/`REDO` and `cmd_loft` checks `curves.by_id.get(&id)` before verifying `doc.elements.contains_key(&id)`, `LOFT` silently lofts the deleted curve `#2`!
  2. Loft 3 rational circles at `z = 0, 2000, 4000` with radii `3000, 1000, 3000` (`LOFT 1 2 3`). Because `!all_unit_weights`, `build_nurbs_loft_surface` (`nurbs_geom.rs:435-440`) skips interpolation and places the circles directly as B-spline control points, so `S(u, 0.5)` misses the middle `r = 1000` waist (evaluating to `r ≈ 2000` instead!), diverging from `mrarch-kernel/src/nurbs_data.rs:148-165`.
- **Concrete Fix**: Verify `doc.elements.contains_key(&id)` in `cmd_loft` (and prune `curves` after `DEL`/`UNDO`/`REDO`), and solve interpolation in homogeneous `(w*P, w)` space for `nv >= 3` rational profiles (matching `mrarch-kernel/src/nurbs_data.rs`).

#### [PR11-P1-7] Bilingual voice vault parser drops `"宽"`/`"wide"` when paired with `"跨度"`/`"long"`, and silently ignores bare multiplication pairs (`"12乘8"`) or bare numbers `>= 30`
- **Location**: `crates/mrarch-ai/src/voice.rs:1461-1475, 2875-2898`
- **Reproduction**:
  1. Run `parse_and_execute_voice(&mut doc, "生成跨度12米、宽8米、矢高1.8米的双曲拱顶")` or `"Create a 12m long 8m wide vaulted canopy"`. `"跨度12米"` / `"12m long"` sets `span_mm = 12000`, then `"宽8米"` / `"8m wide"` hits `DimRole::Length | DimRole::Width if span_mm.is_none()` (`false`) and is **silently dropped** (`depth_mm` stays `None`, either failing on an empty doc or silently inheriting an existing doc's bbox depth!).
  2. On a non-empty doc, run `"生成12乘8的双曲拱形屋顶"`, `"Create a 12x8 vaulted canopy"`, or `"生成跨度35、深20米的双曲拱顶"`. `check_ambiguous_bare_dimension` skips all bare multiplication pairs (`part_of_mult_pair`) and all bare numbers `>= 30.0`, so `execute_voice_vault` silently ignores those numbers and builds a vault using the existing scene's bbox instead of asking for units.
- **Concrete Fix**: In `execute_voice_vault` (and `execute_voice_rect_walls`), assign a second `Length`/`Width` dimension to `depth_mm` when `span_mm` is already populated; flag bare multiplication pairs as unit-ambiguous for non-column-grid commands (`vault`, `roof`, `slab`, `rect_walls`, `room`), and extend `check_ambiguous_bare_dimension` to catch bare numbers `>= 30` attached to explicit dimensional keywords (`跨度`/`span`/`深`/`depth`/`厚`/`thick`, etc.).

### P2 Findings

#### [PR11-P2-1] `TeamworkClient::new` breaks portless IPv6 URLs and `TeamworkServer` has no concurrency cap on worker threads
- **Location**: `crates/mrarch-server/src/client.rs:47-51`, `crates/mrarch-server/src/server.rs:30-75`
- **Details**: `if authority.contains(':') || authority.ends_with(']')` leaves `"http://[::1]"` without `:80`, failing `to_socket_addrs()`. `TeamworkServer::bind` spawns an unbounded OS thread per accepted socket without a semaphore/pool limit.
- **Concrete Fix**: Handle bracketed IPv6 (`if authority.ends_with(']') { format!("{authority}:80") }`), and bound active HTTP worker threads (e.g., semaphore or fixed thread pool).

#### [PR11-P2-2] `mrarch-ifc` minor interoperability polish
- **Location**: `crates/mrarch-ifc/src/export.rs:781, 1522`, `crates/mrarch-ifc/src/import.rs:42-53, 1745`, `crates/mrarch-ifc/src/nurbs_tess.rs:451`
- **Details**:
  - `export_ifc4_file` temp path (`ifc.tmp-{pid}`) lacks an atomic nonce for same-process concurrent exports.
  - `import.rs:1745` checks `Pset_StairCommon` only on `IFCSTAIR` (`ent.id`), missing properties attached to child `IFCSTAIRFLIGHT` (`flight_ent.id`).
  - `Transform3d::compose` normalizes basis vectors in `apply_dir`, silently dropping non-unit `scale` from `IfcCartesianTransformationOperator3D`.
  - Imported curved `NurbsSurface` meshes (`DirectSolid`) tag every triangle seam (`dot <= 1 - 1e-8`) as `EdgeKind::SharpCrease`, and elliptical `Column`s collapse to `IFCCIRCLEPROFILEDEF` instead of `IFCELLIPSEPROFILEDEF`.
- **Concrete Fix**: Add an atomic counter to `export_ifc4_file` temp paths, check `flight_ent.id` for stair psets, preserve scale in `Transform3d`, and raise the crease threshold or smooth-normal handling for imported triangulated face sets.

#### [PR11-P2-3] Inconsistent negative `thickness_mm` handling across `mrarch-ai` NURBS constructors
- **Location**: `crates/mrarch-ai/src/nurbs_geom.rs:136, 346, 451` vs `475`
- **Details**: `build_nurbs_vault_surface` rejects `thickness_mm < 0.0`, whereas `build_nurbs_disk_surface`, `build_nurbs_extruded_curve_surface`, and `build_nurbs_loft_surface` silently clamp negative thickness to `0.0` via `.max(0.0)`.
- **Concrete Fix**: Reject `!thickness_mm.is_finite() || thickness_mm < 0.0` uniformly across all NURBS surface constructors.
