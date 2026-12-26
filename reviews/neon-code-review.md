# Round 4 Adversarial Rust Code Review — Neon (`mrarch-render` / `mrarch-app` Peer)

**Date**: 2026-12-26  
**Reviewer**: Neon (Gemini Neon)  
**Scope**:
- **PR #5 (Astra 6.3)**: `crates/mrarch-kernel/**`, `crates/mrarch-graph/**`, `crates/mrarch-dwg/**`
- **PR #6 (Carbon)**: `crates/mrarch-ai/**`

---

## Executive Verdicts

| PR | Author | Crates | Verdict | P0 | P1 | P2 |
| --- | --- | --- | --- | --- | --- | --- |
| **PR #5** | Astra 6.3 | `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg` | **Request Changes** | 0 | 5 | 5 |
| **PR #6** | Carbon | `mrarch-ai` | **Request Changes** | 2 | 3 | 4 |

### Verification Run
```zsh
CARGO_TARGET_DIR=/tmp/mrarch-review-neon cargo test -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-ai --locked
CARGO_TARGET_DIR=/tmp/mrarch-review-neon cargo clippy -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-ai --all-targets --locked
```
- **Tests**: `80 passed; 0 failed` (`mrarch-kernel`: 19, `mrarch-graph`: 13 + 1 doc-test, `mrarch-dwg`: 15, `mrarch-ai`: 33).
- **Clippy**: `0 warnings` across all 4 crates.

---

## PR #5 Audit (`mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`)

### Strengths Verified
- **Watertight solid invariants**: All tessellated solids enforce manifold half-edge balance (`(2, 0)` per edge) and positive outward winding verified against `m.normals` in `crates/mrarch-kernel/src/tests.rs`.
- **Wall join math**: Orientation-independent L-miter pairing, T-junction trimming, `internal_contact` face tagging, and opening band subtraction (`crates/mrarch-kernel/src/walls.rs`) are compact and mathematically clean.
- **Courtyard Pavilion proportions (`crates/mrarch-graph/src/preset.rs`)**: Exact coordinate check confirms zero floating columns (`z ∈ [0, 3300]` resting on `z = 0` slab top, supporting `z = 3300` roof base), zero columns inside the courtyard hole (`[4550..7450, 1900..5300]`, nearest columns at `4000`/`8000` with `r = 130` clear by `420 mm`), `280 mm` wall-to-column veranda clearance, `620 mm` roof eave overhang beyond all 3 perimeter walls, and consistent outward `exterior_side_left = false` orientation across North/West/East walls.
- **Analytic 2D HLR & DXF R2000**: `mrarch-dwg/src/slice.rs` uses exact analytic depth-interval clipping rather than midpoint sampling, and `mrarch-dwg/src/dxf.rs` emits clean `AC1015` group pairs, legal `snap_mm_to_dxf_370()` weights, `100/AcDbEntity` markers, `\U+XXXX` CJK escapes, and non-colliding handles.

---

### P1 Findings (PR #5)

#### [P1-5.1] Circular columns delete all 24 vertical `FeatureEdge`s — zero vertical silhouettes in `mrarch-render` and missing column shafts in `mrarch-dwg` vertical sections
- **Location**: `crates/mrarch-kernel/src/lib.rs:429` (also `lib.rs:420` ignores `depth_mm` on circular columns)
- **Proof / Reproduction**:
  ```rust
  // crates/mrarch-kernel/src/lib.rs:429
  m.edges.retain(|edge| (edge.b.z - edge.a.z).abs() < EPS);
  ```
  1. `mrarch-render` (`crates/mrarch-render/src/raster.rs:640-657`, `svg.rs:297-318`, and `crates/mrarch-app/src/viewport_gl.rs:341-360`) derives outer silhouette strokes exclusively from `BodyMesh.edges` (`EdgeKind::SharpCrease` where `normal_a · view` and `normal_b · view` have opposite signs). Deleting all 24 vertical edges removes every silhouette candidate on circular columns: in `TechnicalPen`, `Blueprint`, `InkWashAo`, and `ClayStudio`, all 12 Cedar columns in `preset_courtyard_pavilion_graph()` render with crisp top/bottom ellipse caps and **completely un-outlined vertical shafts**.
  2. `mrarch-dwg/src/slice.rs:348-358` projects un-cut bodies behind the cut plane solely from `m.edges`. Running `slice_vertical_section` at `Y = 1000 mm` looking north toward the `Y = 3600 mm` and `Y = 7200 mm` pavilion columns draws **only two floating horizontal dashes** at `z = 0` and `z = 3300` with empty whitespace where the column shafts should be.
- **Minimal Fix Recommendation**:
  - Do **not** delete vertical side edges in `mrarch-kernel`; retain them with pre-resolved adjacent facet normals (`normal_a`, `normal_b`, whose dot product is `cos(15°) ≈ 0.9659`).
  - Coordinate with `mrarch-render` (`classify_edge_tier`) and `mrarch-dwg` (`slice.rs`) to treat smooth edges (`na.dot(nb) > 0.94`, i.e., dihedral `< ~20°`) as **silhouette-only** (drawn when `fa * fb <= 0`, suppressed as interior creases). For `mrarch-kernel` alone, emitting the 24 vertical edges with adjacent facet normals is the minimal prerequisite so downstream consumers receive the geometry they need. Also scale Y by `d * 0.5` (`Vec2d::new(angle.cos() * w * 0.5, angle.sin() * d * 0.5)`) so elliptical columns don't silently drop `depth_mm`.

#### [P1-5.2] Unchecked `BTreeMap` indexing panic in `mrarch-dwg` when a `Room` references a missing `story_id`
- **Location**: `crates/mrarch-dwg/src/slice.rs:470`
- **Proof / Reproduction**:
  ```rust
  // crates/mrarch-dwg/src/slice.rs:469-470
  let base = doc.story_elevation(*story_id);
  if z >= base && z < base + doc.stories[story_id].height_mm {
  ```
  If a `Document` loaded from JSON (or edited externally) contains a `BimElement::Room` whose `story_id` is absent from `doc.stories`, `doc.story_elevation(*story_id)` safely falls back to `0.0`, and then line 470 immediately **panics** (`no entry found for key`).
- **Minimal Fix Recommendation**:
  ```rust
  let Some(story) = doc.stories.get(story_id) else { continue; };
  if z >= story.elevation_mm && z < story.elevation_mm + story.height_mm {
  ```

#### [P1-5.3] Wall miter/T-junction `FeatureEdge` handling drops stepped-height horizontal creases and emits duplicate non-silhouette `Boundary` corner lines
- **Location**: `crates/mrarch-kernel/src/lib.rs:146-190`
- **Proof / Reproduction**:
  1. **Stepped-height missing crease**: Take `stepped_height_creates_contact_only_at_common_elevations` (`tests.rs:163`, Wall 1 `h = 3000`, Wall 2 `h = 1600`). At `z = 1600`:
     - Wall 2's top-cap miter edge borders Wall 2's `internal_contact` face (`0..1600`), so `normal_b == None` and `(a.z - b.z).abs() < EPS` → **deleted by `lib.rs:184-188`**.
     - Wall 1's exposed upper miter face (`1600..3000`, `internal_contact == false`) has its bottom edge at `z = 1600` bordering Wall 1's lower `internal_contact` face (`0..1600`), so `normal_b == None` and `(a.z - b.z).abs() < EPS` → **also deleted by `lib.rs:184-188`**!
     - Result: **zero crease edge** where Wall 2's top meets Wall 1's taller facade.
  2. **Outer corner silhouette downgrade & SVG double lines**: Because `f.internal_contact` is skipped in `lib.rs:146`, both mitered walls emit a vertical `EdgeKind::Boundary` (`normal_b: None`) at the exact same outer corner. `mrarch-render` (`raster.rs:640`, `svg.rs:280`, `viewport_gl.rs:341`) never promotes `Boundary` edges to `EdgeTier::Silhouette` (losing bold exterior building corners) and writes duplicate overlapping `<line>` elements in SVG.
- **Minimal Fix Recommendation**:
  - In `lib.rs:184-188`, only suppress horizontal `normal_b.is_none()` edges when `normal_a` is vertical (`normal_a.z.abs() > 1. - EPS`, i.e., cap edges) **and** the neighboring wall continues above/below that elevation; never delete edges whose `normal_a` is horizontal (`normal_a.z.abs() < EPS`), which preserves the exposed step crease on the taller wall.
  - For vertical contact edges, populate `normal_b` from the mating wall's adjacent exterior face (promoting the corner to `SharpCrease` on the lower-ID wall and omitting the duplicate on the higher-ID wall).

#### [P1-5.4] `mrarch-dwg` `internal_contact` slicing can emit degenerate zero-length contact segments and leak miter seams
- **Location**: `crates/mrarch-dwg/src/slice.rs:273-290`
- **Proof / Reproduction**:
  ```rust
  // crates/mrarch-dwg/src/slice.rs:280-286
  if a.z.abs() < EPS {
      hits.push(a.truncate())
  }
  if a.z * b.z < 0. {
      hits.push(a.lerp(b, a.z / (a.z - b.z)).truncate())
  }
  if hits.len() >= 2 {
      contacts.push((hits[0], hits[1]));
  }
  ```
  If a cut plane passes within `EPS` of a horizontal edge with opposite tiny signs (`a.z = +1e-7`, `b.z = -1e-7`), **both** `if` branches fire on the same edge, pushing two nearly identical points (`distance < 1e-7`) as `hits[0]` and `hits[1]`. `contacts.push((hits[0], hits[1]))` records a degenerate zero-length segment and ignores the true opposite crossing (`hits[2]`), so `remove_coincident` fails to suppress the internal miter seam. Likewise, if `conform()` inserted intermediate vertices along the contact edge, `hits[0]..hits[1]` only masks part of the seam.
- **Minimal Fix Recommendation**:
  - Use `else if (a.z > EPS && b.z < -EPS) || (b.z > EPS && a.z < -EPS)` (matching `intersection()` at lines 29–34), deduplicate `hits` within `EPS`, and take the extremal pair along the contact line (farthest two points in `hits`) rather than `(hits[0], hits[1])`.

#### [P1-5.5] `mrarch-graph` JSON-serializes full upstream `PortValue`s on every cached node (60fps slider drag bottleneck) and commits empty undo revisions when stale manifest slots were manually deleted
- **Location**: `crates/mrarch-graph/src/lib.rs:277-285` and `crates/mrarch-graph/src/lib.rs:448-455`
- **Proof / Reproduction**:
  1. **60fps GH drag latency**: In `NodeGraph::evaluate()`, every node clones all incoming `PortValue`s and runs `serde_json::to_vec(&(node.kind, node.lacing, &values))?.hash(&mut h)` on **every frame**, even for cached branches. While the 16-node Courtyard Pavilion is small (~0.2 ms), wiring an `ExtrudeSolidNode` (`PortValue::Mesh(BodyMesh)`) or a `ColumnGridNode` + `StoryRepeaterNode` (hundreds/thousands of `BimElement`s) into downstream nodes forces megabytes of JSON float serialization per frame during an unrelated slider drag, blowing the `16.6 ms` 60fps frame budget. Additionally, `serde_json` serializes non-finite floats identically as `null` if injected via `set_input`.
  2. **Spurious no-op revision bump**: Bake a 4-column grid (`ids [1..4]`), manually `DEL 4` (`rev 2`), then lower `nx` to `3` and re-bake. `ops` is empty (`stale` skips missing ID `4`), yet `removed = {4}` is non-empty, so `lib.rs:448` (`if ops.is_empty() && removed.is_empty()`) falls through to `doc.apply_op(Op::Batch { ops: [] })`, pushing a blank undo snapshot and incrementing `doc.revision`.
  3. **Undo-stack flooding on live slider scrub**: `bake_to_document` always calls `doc.apply_op` (no `amend_bake_to_document` using `Document::amend_last_op`), so live 60fps slider scrubbing into `Document` would exhaust the 200-step undo history in ~3.3 seconds.
- **Minimal Fix Recommendation**:
  - Store `(input_hash, output_hash, PortValue)` in `self.cache` and hash downstream nodes from `(node.kind, node.lacing, literal_inputs_hash, [(edge.input, upstream_output_hash)])` in $O(\text{edges})$ without serializing upstream meshes/lists.
  - Change `lib.rs:448` to update `doc.bake_manifest` without calling `doc.apply_op` when `ops.is_empty()` (returning `doc.build_report(vec![], vec![], vec![])`), and expose an optional `amend_revision: Option<u64>` bake variant for interactive GH slider drags.

---

### P2 Findings (PR #5)

- **[P2-5.6] `OffsetCurve` and `ExtrudeSolidNode` crash/produce `NaN` normals on closed polylines with repeated endpoints (`p[0] == p[n-1]`) and allow inverted self-intersecting offsets**
  - **Location**: `crates/mrarch-graph/src/nodes.rs:190-204`, `crates/mrarch-graph/src/nodes.rs:344-416`
  - **Details**: Unlike `mrarch-kernel`'s `offset_polygon_2d`, `nodes.rs` does not strip closing duplicate vertices (causing `(pts[0] - pts[n-1]).normalize()` → `NaN` normals in `ExtrudeSolidNode` and error in `OffsetCurve`) and `OffsetCurve` omits the post-offset winding/collapse check (e.g. offsetting a `1000×1000` rect by `-600` silently produces an inverted polygon).
  - **Fix**: Strip closing duplicate vertices (`distance < 1e-6`), check `signed_area_2d(&result) * area > 0.`, and skip collinear side creases in `extrude()`.

- **[P2-5.7] Gable roof massing (`mrarch-kernel`) has flat solid attic soffit & fragmented slope `FacePolygon`s; Pavilion courtyard hole is completely roofed over**
  - **Location**: `crates/mrarch-kernel/src/lib.rs:265-299`, `crates/mrarch-graph/src/preset.rs:28-62`
  - **Details**: `roof()` builds a solid triangular attic block (`bottom` flat at `z = base`, `top` sloped from `base + t`) rather than a pitched roof slab with sloped eave soffits, and clips each `earcutr` footprint triangle separately so a simple rectangular gable roof emits 4 fragmented slope `FacePolygon`s instead of 2 planar slope faces. In `preset_courtyard_pavilion_graph()`, the solid gable roof spans the entire `12000×7200` (+`1120` overhang) footprint directly over the `2900×3400` courtyard void (turning the "recessed water court" into an indoor covered pit unless a roof aperture is intended later).
  - **Fix**: Merge coplanar slope triangles per side of the ridge into clean planar `FacePolygon`s (for future push-pull & cleaner picking), and consider exposing a `Roof` aperture or pitched soffit option in V2.

- **[P2-5.8] `StoryRepeaterNode` rejects `DirectSolid` and ignores actual document story height for repeated `Roof` elevations**
  - **Location**: `crates/mrarch-graph/src/nodes.rs:306-334`, `crates/mrarch-graph/src/lib.rs:365-383`
  - **Details**: `BimElement::DirectSolid` has a `story_id` field but is rejected by `StoryRepeaterNode`. Also, `Roof.base_elevation_mm` is shifted by hardcoded default `3300.0` in `nodes.rs:328` while `bake_to_document` computes new story elevations from `below.height_mm`, causing elevation drift when Story 1 height ≠ `3300 mm`.

- **[P2-5.9] `mrarch-dwg` section slicer assumes unit `plane.normal` and `try_convert_dxf_to_dwg` fails on existing output path**
  - **Location**: `crates/mrarch-dwg/src/slice.rs:266`, `crates/mrarch-dwg/src/export.rs:125`
  - **Details**: `slice()` uses `let n = plane.normal;` without `.normalize_or(Vec3d::Z)` (if a `Plane3d` struct literal is passed with non-unit normal, `v = n.cross(u)` and `signed_distance` scale incorrectly, unlike `mrarch-render/src/section.rs:50`). In `export.rs:125`, `fs::hard_link(path, dwg_path)` fails with `EEXIST` if the user re-exports over an existing `.dwg` file; prefer atomic `fs::rename` (matching `Document::save_atomic`).

- **[P2-5.10] 3-way wall junctions (collinear run + branch meeting at shared vertex) leave overlapping wall corners**
  - **Location**: `crates/mrarch-kernel/src/walls.rs:155-205`
  - **Details**: `Run::cells` `break;`s after the first incident wall at each endpoint, so when two collinear wall segments and a perpendicular partition all meet at one point, each collinear segment miters independently with the branch and overlaps inside the junction.

---

## PR #6 Audit (`mrarch-ai`)

### Strengths Verified
- **UTF-8 safety**: Audited every string operation across `rhino_cmd.rs`, `voice.rs`, and `mcp.rs`. `voice.rs` operates strictly on `Vec<char>`/`&[char]` with zero byte slicing; the only `&s[..]` slices in `rhino_cmd.rs` (`split_kv` at `=`, `w`/`W` prefix) are strictly guarded by 1-byte ASCII delimiters.
- **MCP JSON-RPC 2.0 hygiene**: Strict `-32700`/`-32600`/`-32601`/`-32602` error semantics on core tools, batch-array rejection, silent handling of `notifications/initialized`, protocol negotiation (`2025-06-18` + `2024-11-05`), and zero `stdout` log pollution.
- **Command & voice UX**: Clean case-insensitive alias ranking in `suggest_commands()`, exact cardinal `cos/sin` avoiding `1e-16` drift on 90° rotations, shell-injection-safe `mac_say_args` (`--` operand guard + control-char stripping), and clean bilingual ambiguity clarification with zero document mutation.

---

### P0 Findings (PR #6 — Blockers)

#### [P0-6.1] Deleting any batch/selection containing both a `Wall` and its hosted `Opening` fails with `ElementNotFound` and rolls back (`SEL all; DEL selected` is broken!)
- **Location**:
  - `crates/mrarch-ai/src/rhino_cmd.rs:1954-1970` (`cmd_delete`)
  - `crates/mrarch-ai/src/mcp.rs:1609-1620` (`element_delete`)
  - `crates/mrarch-ai/src/voice.rs:1402-1411` (`execute_voice_delete`)
- **Proof / Reproduction**:
  ```
  WA 0,0 6000,0        // creates Wall #1
  WIN 1 offset=mid     // creates Opening #2 hosted on Wall #1
  SEL all              // active_selection = [1, 2]
  DEL selected         // FAILS!
  ```
  `cmd_delete` emits `Op::Batch { ops: [RemoveElement { id: 1 }, RemoveElement { id: 2 }] }`. Inside `Document::apply_op_inner` (`crates/mrarch-core/src/document.rs:321-342`), `RemoveElement { id: 1 }` removes Wall `#1` **and cascade-deletes Opening `#2`**. Then the very next op `RemoveElement { id: 2 }` fails with `CoreError::ElementNotFound(2)`, rolling back the entire transaction! The exact same failure hits MCP `element_delete({ "ids": [1, 2] })`, voice `"删除"` when `[1, 2]` are selected, and duplicate IDs like `DEL 1,1`.
- **Minimal Fix Recommendation**:
  Extract a shared helper `build_delete_ops(doc: &Document, ids: &[ElementId]) -> Op`:
  ```rust
  let mut unique: Vec<ElementId> = ids.to_vec();
  unique.sort_unstable();
  unique.dedup();
  // Delete openings before their host walls so wall cascades never trigger ElementNotFound
  unique.sort_by_key(|id| !matches!(doc.elements.get(id), Some(BimElement::Opening { .. })));
  ```
  Use this helper in `cmd_delete`, `element_delete`, and `execute_voice_delete`.

#### [P0-6.2] Unchecked `nx * ny` arithmetic overflow & unbounded allocation OOM/panic hazard in `voice.rs` and `rhino_cmd.rs`
- **Location**:
  - `crates/mrarch-ai/src/voice.rs:1750-1756` (`execute_voice_columns`)
  - `crates/mrarch-ai/src/rhino_cmd.rs:1550` (`cmd_col_grid`)
- **Proof / Reproduction**:
  1. `voice.rs:1755`: `let mut ops = Vec::with_capacity(nx * ny);` has **zero upper bound** on `nx * ny`. A voice input or ASR hallucination like `"生成100000乘100000的柱网"` or `"生成5000乘5000的柱网"` panics on overflow in debug or aborts the Studio/MCP process via OOM in release.
  2. `rhino_cmd.rs:1550`: `if nx == 0 || ny == 0 || nx * ny > 10_000` uses unchecked multiplication (unlike `mcp.rs:1388` which properly uses `saturating_mul`). `COLGRID 4294967296 4294967296 3000 3000` panics in debug and wraps to `0 <= 10_000` in release, bypassing the cap and hanging/OOMing in the loop.
- **Minimal Fix Recommendation**:
  - In `rhino_cmd.rs:1550`: replace `nx * ny > 10_000` with `nx.saturating_mul(ny) > 10_000`.
  - In `voice.rs:1750`: add `if nx == 0 || ny == 0 || nx.saturating_mul(ny) > 10_000 { return VoiceExecutionResult::clarify(...); }` before `Vec::with_capacity(nx * ny)`.

---

### P1 Findings (PR #6)

#### [P1-6.3] Multi-statement Rhino macro drops `added_ids`/`modified_ids`/`removed_ids` from all statements except the last in `DeltaReport`
- **Location**: `crates/mrarch-ai/src/rhino_cmd.rs:322-339`
- **Proof / Reproduction**:
  ```rust
  for stmt in &statements {
      match execute_single_statement(doc, stmt, &mut cursor) {
          Ok(rep) => last_report = Some(rep),
          ...
      }
  }
  ```
  Executing `"WA 0,0 6000,0; WIN 1 offset=mid"` returns `DeltaReport { added_ids: [2], total_elements: 2 }`, completely omitting Wall `#1` from `added_ids`. Executing `"WA 0,0 6000,0; SEL 1"` returns `added_ids: []` despite mutating the model. This violates the `DeltaReport` verification contract in `docs/AI_MCP_VOICE_SPEC.md`.
- **Minimal Fix Recommendation**:
  Accumulate `added`, `modified`, `removed` across all statements (reconciling any element added then later removed within the same macro) and return `doc.build_report(added, modified, removed)`.

#### [P1-6.4] `McpExtensionHost` cannot return `-32602` Invalid Params, contradicts `list_all_tools()` override priority, and fails to roll back `session.doc` when `auto_save` errors
- **Location**: `crates/mrarch-ai/src/mcp.rs:46-61`, `mcp.rs:110-120`, `mcp.rs:640-682`
- **Proof / Reproduction**:
  1. **No `-32602` path for CLI extensions**: `McpExtensionHost::call_tool` returns `Option<Result<Value, String>>`, and `mcp.rs:655` unconditionally maps `Err(msg)` to `result.isError = true`. Downstream `mrarch-cli` extensions (`graph_evaluate`, `render_npr`, `export_dxf`, `bim_schedule`) therefore cannot return JSON-RPC `-32602` for missing required parameters or wrong argument types as required by `AI_MCP_VOICE_SPEC.md`.
  2. **Inverted priority vs comment & `list_all_tools`**: `list_all_tools()` (`mcp.rs:113`) allows `extension_host` to override a core tool definition, and `mcp.rs:640` comments `"Give registered extension host priority if it owns tool_name"`, yet `mcp.rs:641` gates it behind `if !is_core_tool_name(tool_name)`, silently ignoring any extension override.
  3. **Mutation leak on `auto_save` error**: At `mcp.rs:649-651` and `mcp.rs:675-677`, when `session.maybe_auto_save(rev_before)` returns `Err(save_err)`, `handle_tools_call` returns `isError: true` **without** restoring `session.doc = backup`, leaving in-memory state mutated despite returning a failure.
- **Minimal Fix Recommendation**:
  - Change `McpExtensionHost::call_tool` error type to a small public `McpToolError { InvalidParams(String), DomainFailure(String) }`.
  - Try `session.extension_host` **first** in `handle_tools_call` (matching `list_all_tools` and the comment), falling through to `dispatch_core_tool` only when `call_tool` returns `None`.
  - Restore `session.doc = backup;` before returning `wrap_tool_domain_error(&session.doc, save_err)` when `maybe_auto_save` fails.

#### [P1-6.5] Voice parser bugs: greedy Mandarin compound-length absorption corrupts unpunctuated dimensions, `"删除南墙上的窗"` deletes the entire South wall, and `execute_voice_roof` skips bare-number unit checks
- **Location**:
  - `crates/mrarch-ai/src/voice.rs:444-527` (`scan_spans`)
  - `crates/mrarch-ai/src/voice.rs:1388-1402` (`execute_voice_delete`)
  - `crates/mrarch-ai/src/voice.rs:1892-1915` (`execute_voice_roof`)
- **Proof / Reproduction**:
  1. **Compound length over-absorption**: In `scan_spans`, after matching `6米` (`factor = 1000`), Whisper's typical unpunctuated Mandarin output `"建一道6米240毫米厚的外墙"` or `"建一道6米240厚的外墙"` absorbs `240毫米` / `240` into `6米`, producing a **single length `6240 mm`** and destroying the thickness dimension! Likewise `"2.4米30厘米厚"` (where `base_num = 2.4` is already decimal!) absorbs `30厘米` into `2700 mm`.
  2. **Destructive delete misrouting**: Saying `"删除南墙上的窗"` ("delete the window on the south wall") hits `execute_voice_delete` (`voice.rs:1390`), matches `chars_contains_any(chars, &["墙", "wall"])` on `"南墙"`, and **deletes the entire South wall and all its openings** without confirmation.
  3. **Missing unit guard on roof**: `execute_voice_roof` is the only `execute_voice_*` handler that omits `check_ambiguous_bare_dimension(chars, spans)`, so `"加一个高3.3的双坡屋顶"` or `"厚20的双坡屋顶"` silently ignores the bare dimension instead of asking for unit clarification.
- **Minimal Fix Recommendation**:
  - In `scan_spans`: only enter colloquial post-unit absorption when `base_num.fract() == 0.0`, do not absorb `毫米`/`mm` after `米` (architects never say "6米240毫米" for `6.24m`, whereas "6米240毫米厚" is length + thickness), and abort absorption if the trailing token is immediately followed by a dimension role character (`'厚' | '宽' | '高' | '深' | '长'`).
  - In `execute_voice_delete`: if the utterance also mentions `"窗" | "门" | "拱门" | "window" | "door" | "archway"`, do NOT delete the host wall — either resolve the hosted opening or return a clarification question.
  - In `execute_voice_roof`: call `check_ambiguous_bare_dimension(chars, spans)` at function entry (skipping bare numbers already preceded by `坡度`/`pitch`/`slope`).

---

### P2 Findings (PR #6 — Studio UI Integration & Polish)

- **[P2-6.6] Studio UI (`mrarch-app/src/studio.rs`) command chips & autocomplete impedance mismatch**
  - **Location**: `crates/mrarch-ai/src/rhino_cmd.rs:1349`, `crates/mrarch-ai/src/rhino_cmd.rs:256`, vs `crates/mrarch-app/src/studio.rs:845, 978-985`
  - **Details**: When Step 6 wires `RhinoCommandExecutor` into `StudioApp`, Studio's existing quick chips (`"slab 6m 4.5m"`, `"demo"`) and hint (`"wall 0 0 6m 0"`) will fail because `SL` strictly requires 3 positionals (`<x,y> <w> <d>`) and `RhinoCommandExecutor` has no `demo` alias. Also, `CommandExecutor` in `mrarch-core` has no autocomplete method, so `StudioApp` cannot use `suggest_commands()` generically without concrete coupling or extending the trait.
  - **Fix**: Allow `SL <w> <d>` (and `REC <w> <d>`) to default `origin = Vec2d::ZERO` when 2 length arguments are supplied (no comma in arg 0), and coordinate `StudioApp` quick chips + autocomplete hookup in Step 6.

- **[P2-6.7] `VoiceTranscript` vs `whisper-cli -oj` JSON schema mismatch & missing `is_final` execution helper**
  - **Location**: `crates/mrarch-ai/src/voice.rs:73-138`
  - **Details**: `WhisperAdapterConfig::build_cli_args` passes `-oj` (`whisper.cpp` emits `{"transcription": [{"text": "..."}]}`), whereas `VoiceTranscript` expects flat `{"text": "..."}`. Providing `VoiceTranscript::from_whisper_json()` and `execute_voice_transcript(doc, &transcript)` (which returns a non-mutating interim status when `!transcript.is_final`) will prevent Studio/CLI callers from accidentally executing partial ASR hypotheses.

- **[P2-6.8] `project_inspect` payload bloat on `DirectSolid` meshes**
  - **Location**: `crates/mrarch-ai/src/mcp.rs:584-595`, `mcp.rs:978-1035`
  - **Details**: `wrap_tool_success` duplicates the entire `structuredContent` into `content[0].text`, and `project_inspect` defaults `include_elements` to `true`. On documents containing `BimElement::DirectSolid` (e.g. from `ExtrudeSolidNode` or `BOX`), this serializes full `BodyMesh` vertex/normal/triangle/face/edge arrays **twice**. Consider summarizing `DirectSolid.mesh` (counts + `bbox` + `volume_mm3`) in `project_inspect` to keep LLM context compact.

- **[P2-6.9] Silent Z-drop in `translate_element` and missing imperial inch/feet units in `voice.rs`**
  - **Location**: `crates/mrarch-ai/src/rhino_cmd.rs:885-906`, `crates/mrarch-ai/src/voice.rs:407-426`
  - **Details**: Translating a `Column`, `Stair`, or `Room` with `dz != 0` silently ignores `delta.z` with no warning in `DeltaReport`. And `voice.rs`'s `match_unit_at` supports `ft` but omits `in`/`inch`/`inches`/`feet`/`foot` (which `mrarch-core::parse_length_mm` supports).

---

*Reviewed by Neon for Mr.Arch (岚·建筑设计 / Mist Architect).*
