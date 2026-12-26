# Round 4 Adversarial Rust Code Review — Carbon (`gemini-4-carbon`)

- **Reviewer**: **Carbon** (Round 4 Implementation & Adversarial Audit)
- **Attribution & License**: **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** · `MIT OR Apache-2.0`
- **Audited Peers & Scope**:
  - **PR #5 (`Astra 6.3`)**: `crates/mrarch-kernel/**`, `crates/mrarch-graph/**`, `crates/mrarch-dwg/**`
  - **PR #7 (`Neon`)**: `crates/mrarch-render/**`, `crates/mrarch-app/**`
- **Verification Harness Executed**:
  - `CARGO_TARGET_DIR=/tmp/mrarch-review-carbon cargo test -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-render -p mrarch-app --locked` → **67 unit tests + 1 doc-test = 68/68 PASS** (`mrarch-kernel`: 19, `mrarch-graph`: 13 + 1 doc, `mrarch-dwg`: 15, `mrarch-render`: 10, `mrarch-app`: 10)
  - `CARGO_TARGET_DIR=/tmp/mrarch-review-carbon cargo clippy -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-render -p mrarch-app --all-targets --locked -- -D warnings` → **0 warnings**
  - `cargo fmt --check`: **PR #5 PASS** (`mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`) · **PR #7 FAIL** (`mrarch-render`, `mrarch-app` have unformatted diffs across 11 files)
  - Brand naming check (`AGENTS.md` §1): **PASS** (zero forbidden 3-character abbreviations in either PR)

---

## Executive Verdict Summary

| Pull Request | Owner | Crates Audited | Findings (`P0` / `P1` / `P2`) | Verdict |
| :--- | :--- | :--- | :---: | :---: |
| **PR #5** | **Astra 6.3** | `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg` | **1 P0 · 7 P1 · 1 P2** | **Request Changes** |
| **PR #7** | **Neon** | `mrarch-render`, `mrarch-app` | **1 P0 · 4 P1 · 1 P2** | **Request Changes** |

Both PRs demonstrate impressive architectural engineering:
- **PR #5 (`Astra 6.3`)** achieves remarkably compact, high-craft `f64` solid modeling: height-band wall cell decomposition with paired `internal_contact` miter faces, `sill = 0` full-height door/archway cuts, exact manifold test verification, Kahn cycle checking, absorbing empty-list `lace_inputs`, world-`(0,0)` XREF-aligned 2D section/plan HLR slicing, strict AutoCAD R2000 `AC1015` group-pair formatting (`snap_mm_to_dxf_370`, `100/AcDbEntity`, `100/AcDbPolyline`, exact `90` vertex counts, door swing arcs, triple-line window glass, CJK `\U+XXXX` room tags), and unioned BIM schedule WWR excluding `Archway`. However, **interior-justified (`Left`/`Right`) 90° L-corners fail the miter clamp (`√2·t > 1.25·t`) and leave an open `t × t` corner void (`P0`)**, alongside edge-shared sub-face push-pull fin corruption, world-zero snap yanking, `NaN` JSON corruption in `NodeGraph`, and a `doc.stories[story_id]` panic in `slice_horizontal_plan`.
- **PR #7 (`Neon`)** nails the `f64 -> f32` floating-origin camera math (`R * (p - origin) - R * (eye - origin)` verified at 50 km), strict macOS OpenGL 3.2 Core / GLSL 150 compliance (`bind_frag_data_location`, live VAO, 6-vertex CPU-expanded line quads clipped before `/ w`), watertight `earcutr` Poché caps with clipped roof shadows, `Alt+1..4` style switching without bare-digit VCB hijacking, and 4 genuinely distinct 2× SSAA NPR styles. However, **`FileWatcher` silently drops external MCP/CLI updates whenever sequential `writer_nonce` counters collide (`1 + 1 == 2`) or after any transient read/parse failure (`P0`)**, VCB comma-pair (`6000,4000`, `,4000`) & `amend_last_op` contracts are broken, `GlStateGuard` clobbers `egui_glow`'s premultiplied alpha blend functions without restoring them, `render_svg` emits XML 1.0 illegal control chars & unclipped margin bleed, and `cargo fmt --check` fails.

---

## Part 1 — Audit of PR #5 (`Astra 6.3`: `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`)

### `[P0-KERNEL-01]` Interior-Justified (`WallJustification::Left` / `Right`) 90° L-Corners Fail Miter Clamp (`√2·t > 1.25·t`) and Leave an Open `t × t` Corner Void; Acute/Unequal Butt Fallback Emits Far-Side Sliver

- **File & Lines**: `crates/mrarch-kernel/src/walls.rs:181-206`
- **Severity**: **P0 (Blocker — core `WallJustification` + L-corner miter invariant in `ADR-001` §2)**
- **Reproduction & Mathematical Proof**:
  In `Run::cells` (`crates/mrarch-kernel/src/walls.rs:181-188`):
  ```rust
  let points = [hit(ends[i][0], q[0]), hit(ends[i][1], q[1])];
  let scale = (self.q[1] - self.q[0]).max(w.q[1] - w.q[0]) * 0.5;
  let fits = points.iter().all(|r| {
      let v = *r - p;
      v.length() <= 2.5 * scale
          && v.dot(dir) < self.len * 0.5 - EPS
          && v.dot(outgoing) < w.len * 0.5 - EPS
  });
  ```
  1. **100% failure on interior-justified 90° L-corners**: Construct two perpendicular walls of thickness $t = 200\;\text{mm}$ traced counter-clockwise along an interior room boundary with `WallJustification::Right` (or clockwise with `WallJustification::Left`):
     - Wall 1 (`id = 1`): `(0, 0) -> (4000, 0)`, `q = [-200, 0]` (occupying $y \in [-200, 0]$).
     - Wall 2 (`id = 2`): `(4000, 0) -> (4000, 4000)`, `q = [-200, 0]` (occupying $x \in [4000, 4200]$).
     - At shared vertex $p = (4000, 0)$, the outer miter intersection is $r = (4200, -200)$.
     - Excursion from $p$: $\|r - p\| = \sqrt{t^2 + (-t)^2} = \sqrt{2}\,t \approx 1.41421\,t$ (`282.84 mm`).
     - Clamp threshold: `scale` $= 0.5\,t$ (`100 mm`), so `2.5 * scale` $= 1.25\,t$ (`250.0 mm`).
     - Because $\sqrt{2}\,t > 1.25\,t$ for **every** $t > 0$, `fits` is **`false` on every interior-justified 90° L-corner**!
     - Fallthrough (`lines 189-205`): Wall 1 (`id = 1 < 2`) stays untrimmed at $x = 4000$; for Wall 2 (`id = 2 > 1`), `(far - p).dot(outgoing) = 0 <= EPS`, so it subtracts Wall 1's `[0..4000] × [-200..0]` box (disjoint from Wall 2), leaving a **wide-open `200 × 200 mm` missing corner hole (`[4000..4200] × [-200..0]`)** and zero `internal_contact` faces.
  2. **Acute / unequal-thickness butt-fallback far-side sliver (`lines 195-205`)**:
     The half-plane trim `butt_planes.push(...)` is gated on `(far - p).dot(outgoing) <= w.len + EPS` (which barely passed `tests::acute_and_short_wings_never_protrude` because `wall(2)` ended at `x = 4000.0 == w.len`). Whenever the secondary acute wall is even `1 mm` longer (`(4001.0, 100.0)`) or thicker (`300 mm` meeting `200 mm`), it falls back to `masks.push(w_box)`, slicing completely across `self` and leaving a **disconnected triangular sliver protruding out the far side of `w`** near `p`.
- **Minimal Fix Patch Recommendation**:
  Measure miter ratio against the maximum lateral offset `max_q` (or intersection of the two wall centerlines `c_p`), and apply the near-face half-plane butt clip unconditionally whenever the secondary acute wall originates at `p`:
  ```diff
  --- a/crates/mrarch-kernel/src/walls.rs
  +++ b/crates/mrarch-kernel/src/walls.rs
  @@ -179,10 +179,15 @@
                       if (i == 0) == at_start {
                           q.reverse()
                       }
                       let points = [hit(ends[i][0], q[0]), hit(ends[i][1], q[1])];
  -                    let scale = (self.q[1] - self.q[0]).max(w.q[1] - w.q[0]) * 0.5;
  +                    let c_self = (self.q[0] + self.q[1]) * 0.5;
  +                    let c_other = if (i == 0) == at_start { -1. } else { 1. }
  +                        * (w.q[0] + w.q[1]) * 0.5;
  +                    let center_hit = hit(self.point(if i == 0 { 0. } else { self.len }, c_self), c_other);
  +                    let half_t = (self.q[1] - self.q[0]).max(w.q[1] - w.q[0]) * 0.5;
                       let fits = points.iter().all(|r| {
                           let v = *r - p;
  -                        v.length() <= 2.5 * scale
  +                        (*r - center_hit).length() <= 2.5 * half_t
                               && v.dot(dir) < self.len * 0.5 - EPS
                               && v.dot(outgoing) < w.len * 0.5 - EPS
                       });
                       if fits {
                           ends[i] = points;
                       } else if self.el.id() > w.el.id() {
                           let side = dir.dot(w.u.perp()).signum();
  -                        let far = p + dir * self.len;
                           let q = w.q[usize::from(side > 0.)];
  -                        if (far - p).dot(outgoing) > EPS && (far - p).dot(outgoing) <= w.len + EPS {
  +                        if dir.dot(outgoing) > 0. {
                               butt_planes.push((w.point(0., q), w.u.perp() * side));
                           } else {
  ```
  *(For obtuse/90° short-wing `fits == false` butt fallback where `dir.dot(outgoing) <= 0.`, extend the primary wall `self.el.id() < w.el.id()` end station by `-w.q[outer]` along `-dir` so the outer L-corner closes without a notch.)*

---

### `[P1-KERNEL-02]` Edge-Sharing Sub-Face `push_pull_face` (Stepped Terrace / Edge-Flush Notch) Emits Coplanar Back-to-Back Zero-Volume Parapet Fins

- **File & Lines**: `crates/mrarch-kernel/src/edit.rs:90-146`
- **Severity**: **P1 (Bug — corrupts manifold topology on partial face splits)**
- **Reproduction & Proof**:
  Split the top face (`z = 1000`, `normal = +Z`) of `cube()` (`[0..1000]^3`) along `y = 500` into two coplanar rectangles (`y ∈ [0, 500]` and `y ∈ [500, 1000]`) and call `push_pull_face(&mesh, south_half_id, -400.0)` to create a stepped terrace:
  1. `inset` (`lines 90-92`) tests whether *any* vertex of `f` touches *any* coplanar neighbor face `g`: because the two halves share `y = 500`, `inset` becomes `true` for the entire face.
  2. `if side.is_none() || inset` (`line 102`) pushes **all 4 edges** of `f` into `extra`, and `if !inset` (`line 108`) is skipped so the outer South (`y = 0`), East (`x = 1000`), and West (`x = 0`) side faces remain full height `z = 0..1000`.
  3. `extra` (`lines 144-146`) extrudes inward-facing vertical quads on `y = 0`, `x = 1000`, and `x = 0` from `z = 1000` down to `z = 600` directly on top of the existing outward-facing exterior walls, creating **zero-thickness double-backed parapet sheets** and non-manifold edges.
- **Minimal Fix Patch Recommendation**:
  Decide **per edge `(a, b)`** of `f` rather than via a whole-face `inset` boolean:
  - If `(a, b)` borders a coplanar face (`g.normal.dot(n) > 1. - EPS`) or has no orthogonal neighbor, emit the riser quad `(a, b, b + delta, a + delta)` into `extra`.
  - If `(a, b)` matches the reverse edge `(q, p)` of an orthogonal side face `side` (`g.normal.dot(n).abs() < EPS`), replace segment `(p, q)` inside `side.outer_loop` with `[p, p + delta, q + delta, q]` (followed by collinear/duplicate vertex cleanup) so the exterior wall steps down cleanly without double-backed fins.

---

### `[P1-KERNEL-03]` `infer_snap` Hardcodes World Origin `(0, 0, 0)` for `AxisLock` & `Parallel` Guides and Biases Face `Center` Snaps via `conform()` Split Vertices

- **File & Lines**: `crates/mrarch-kernel/src/edit.rs:245-250`, `279-285`, `290-296`
- **Severity**: **P1 (Bug — snaps drawing points onto world axes `x=0`/`y=0` and shifts T-joined wall centers)**
- **Reproduction & Proof**:
  1. **World-zero yank**: `AxisLock` returns `point: u * cursor.dot(u)` (`line 248`) and `Parallel` evaluates `candidate(u * cursor.dot(u), K::Parallel, 2)` (`line 284`). If an architect starts a wall at `(6000, 4000, 0)`, locks `+X` (`Some(Vec3d::X)`), and moves the cursor to `(9000, 4015, 0)`, `infer_snap` returns **`(9000, 0, 0)`** — yanking `Y` by `4000 mm` onto the world X-axis! Likewise, `Parallel` never snaps to the collinear extension `e.a + u * s` of an edge `e` unless `e` passes through `(0, 0, 0)` (which `cube()` at `Vec3d::ZERO` happened to do in `tests::snap_points_projections_grid_and_lock`).
  2. **Biased face center**: `conform()` (`crates/mrarch-kernel/src/lib.rs:60-105`) injects collinear split vertices along one edge of a wall face at T-junctions and height bands. Computing `f.outer_loop.iter().sum::<Vec3d>() / f.outer_loop.len() as f64` (`edit.rs:292`) shifts `SnapKind::Center` toward split edges (e.g., 2 collinear split vertices on the bottom edge of a `4000 × 3000 mm` wall pull `center.z` from `1500 mm` down to `1000 mm`).
- **Minimal Fix Patch Recommendation**:
  - For `Parallel` on edge `e`, project onto the edge's own supporting line `e.a + u * s` when `s` is outside `0.0..=len` (collinear extension), and add an overload `infer_snap_with_anchor(cursor, anchor: Option<Vec3d>, ...)` where `AxisLock` and `Parallel` project through `base = anchor.unwrap_or(Vec3d::ZERO)`: `base + u * (cursor - base).dot(u)`.
  - Compute face `Center` via area-weighted polygon centroid $\frac{1}{6A}\sum (p_i + p_{i+1} + o)\,\det_n(p_i - o, p_{i+1} - o)$, which is invariant to collinear split vertices inserted by `conform()`.

---

### `[P1-KERNEL-04]` Multi-Wall Endpoint Junctions Break After First Neighbor (`break;` at `walls.rs:219`), Causing Order-Dependent Volume Overlap at 3-Way / Split-Host Tees

- **File & Lines**: `crates/mrarch-kernel/src/walls.rs:154-220`
- **Severity**: **P1 (Bug — overlapping solid volumes when 3 non-collinear/split wall endpoints share a node)**
- **Reproduction & Proof**:
  Model a split corridor wall `W1: (0,0)->(3000,0)` (`id = 1`), `W2: (3000,0)->(6000,0)` (`id = 2`) met by perpendicular partition `W3: (3000,0)->(3000,3000)` (`id = 3`) at `(3000, 0)`:
  - `W1` skips collinear `W2` (`cross.abs() < EPS`) and miters at 45° with `W3`.
  - `W2` skips collinear `W1` and also miters at 45° with `W3`.
  - `W3` miters against `W1` (`id = 1`) and hits `break;` (`line 219`), never trimming its `+X` half against `W2` — leaving a `100 × 200 × 3000 mm` overlapping solid prism between `W2` and `W3`.
- **Minimal Fix Patch Recommendation**:
  Collect all incident active neighbors at endpoint `p`, sort their outgoing unit rays cyclically by angle around `p`, and intersect `self`'s left side (`ends[i][1]` / `ends[i][0]`) with the immediately counter-clockwise ray and `self`'s right side with the immediately clockwise ray instead of breaking after the first neighbor in `ElementId` order.

---

### `[P1-GRAPH-01]` `NodeGraph::set_slider` / `set_input` Accepts `NaN` / `±Inf`, Producing Undeserializable `{"Number": null}` `.archgraph.json` Files & Cache-Hash Collisions

- **File & Lines**: `crates/mrarch-graph/src/lib.rs:223-236`, `306-308`, `325-332`; `crates/mrarch-graph/src/nodes.rs:133-146`
- **Severity**: **P1 (Bug — corrupts persisted `.archgraph.json` files)**
- **Reproduction & Proof**:
  1. `graph.set_slider(id, f64::NAN)` succeeds (`Ok(())`).
  2. `graph.to_json()` (`lib.rs:326`) serializes `PortValue::Number(f64::NAN)` via `serde_json` as `{"Number": null}`, which **fails `NodeGraph::from_json` (`invalid type: null, expected f64`)**, rendering saved `.archgraph.json` files unloadable.
  3. Inside `evaluate()` (`lib.rs:307`), `serde_json::to_vec` maps `NaN`, `+Inf`, and `-Inf` all to identical `"null"` bytes in the content hash; and `Polygon2D` with `"points"` (`nodes.rs:138`) omits `p.is_finite()`, allowing `Vec2(NaN, 0.0)` to propagate into `PortValue::Polyline`.
- **Minimal Fix Patch Recommendation**:
  ```diff
  --- a/crates/mrarch-graph/src/lib.rs
  +++ b/crates/mrarch-graph/src/lib.rs
  @@ -221,6 +221,9 @@
           id
       }
       pub fn set_input(&mut self, id: NodeId, port: &str, value: PortValue) -> Result<()> {
  +        if !value.is_finite_deep() {
  +            return Err(GraphError::Input(format!("non-finite value on {port}")));
  +        }
           self.nodes
               .get_mut(&id)
               .ok_or(GraphError::MissingNode(id))?
  ```
  *(Also check `g.nodes.values().all(...)` inside `NodeGraph::from_json` and `p.is_finite()` in `Polygon2D` at `nodes.rs:138`.)*

---

### `[P1-GRAPH-02]` `Polygon2D` `"points"` Bypasses Empty-List Lacing & Minimum-Vertex Validation; `OffsetCurve` Allows Self-Inverting Inward Offsets & Fails on Closed Polylines

- **File & Lines**: `crates/mrarch-graph/src/nodes.rs:53-62`, `133-146`, `209-223`
- **Severity**: **P1 (Spec flaw — violates `GRAPH_BIM_DWG_SPEC.md` §1 empty-list safety & geometric validity)**
- **Reproduction & Proof**:
  1. **Broken empty-list lacing on `Polygon2D("points")`**: Wire `Grid2D` (`nx = 0` → `PortValue::List(vec![])`) into `Polygon2D` (`"points"`). Because `nodes::evaluate` strips `"points"` into `aggregate` before calling `lace_inputs` (`lines 54-61`), `lace_inputs(&[], mode)` executes 1 row instead of 0, and `Polygon2D` (`lines 133-146`) skips `items.len() >= 3`, emitting a broken scalar `PortValue::Polyline(vec![])` instead of `PortValue::List(vec![])`.
  2. **Unchecked inward collapse & closed-loop `NaN` in `OffsetCurve` (`lines 209-223`)**: Unlike `mrarch-kernel::offset_polygon_2d` (`crates/mrarch-kernel/src/edit.rs:3-35`), `OffsetCurve` does not strip a duplicate closing vertex (`pts.first() == pts.last()` causes `(0,0).normalize() == NaN`) and never checks `signed_area_2d(&result) * area <= 0.` or edge-direction reversal — so offsetting a `1000 × 1000 mm` `Rect2D` by `delta = -600.0` silently turns the loop inside-out (`[-200 × -200]`) instead of returning `Err(GraphError::Input(...))`.
- **Minimal Fix Patch Recommendation**:
  - In `nodes::evaluate` (`nodes.rs:54-58`), when `kind == Polygon2D` and `aggregate.get("points")` is `Some(V::List(l))` with `l.is_empty()`, return `Ok(V::List(vec![]))`; inside `Polygon2D` (`nodes.rs:134`), require `items.len() >= 3` and `p.is_finite()`.
  - In `OffsetCurve` (`nodes.rs:209-223`), strip duplicate closing points, require `area.abs() >= 1e-6`, use `try_normalize()`, and reject collapsed results where `signed_area_2d(&result) * area <= 0.` or any offset edge reverses direction `(result_edge).dot(orig_edge) <= 0.`.

---

### `[P1-GRAPH-03]` `bake_to_document` Resurrects/Clobbers Stale `BakeManifest` IDs After Manual Deletion, Pushes Empty Undo Batches, and Rejects `DirectSolid` in `StoryRepeaterNode`

- **File & Lines**: `crates/mrarch-graph/src/lib.rs:349-456`; `crates/mrarch-graph/src/nodes.rs:367-378`
- **Severity**: **P1 (Bug — manual delete + manual/JSON add ID collision & spurious revision/undo steps)**
- **Reproduction & Proof**:
  1. **Stale `BakeManifest` entry after manual deletion**: `Document::apply_op` (`Op::RemoveElement`) removes an element from `doc.elements` without purging `doc.bake_manifest`. In `bake_to_document` (`lib.rs:389`), `owned.get(&(node_id, output_slot))` blindly reuses `old_id` even when `!doc.elements.contains_key(&old_id)`. If an unrelated manual/loaded element later occupies `old_id`, re-baking **overwrites the user's manual element** via `Op::UpdateElement`; and if the node slot was *also* removed in the graph while all remaining elements are unchanged, `ops` is empty (`stale` only iterates `doc.elements`) yet `!removed.is_empty()` (`line 449`) runs `doc.apply_op(Op::Batch { ops: vec![] })` (`line 452`), pushing a no-op Undo history entry and bumping `doc.revision`.
  2. **`StoryRepeaterNode` rejects `DirectSolid`**: Both `nodes.rs:369-377` and `lib.rs:363-372` match `Slab | Column | Stair | Wall | Room | Roof` while omitting `BimElement::DirectSolid { story_id, .. }`.
- **Minimal Fix Patch Recommendation**:
  ```diff
  --- a/crates/mrarch-graph/src/lib.rs
  +++ b/crates/mrarch-graph/src/lib.rs
  @@ -351,6 +351,7 @@
               .bake_manifest
               .entries
               .iter()
               .filter(|e| e.graph_id == self.graph_id && doc.elements.contains_key(&e.element_id))
               .map(|e| ((e.node_id, e.output_slot), e.element_id))
               .collect();
  @@ -446,7 +447,11 @@
           }
           stale.sort_by_key(|e| !matches!(e, BimElement::Opening { .. }));
           ops.extend(stale.into_iter().map(|e| Op::RemoveElement { id: e.id() }));
  -        if ops.is_empty() && removed.is_empty() {
  +        if ops.is_empty() {
  +            doc.bake_manifest
  +                .entries
  +                .retain(|e| e.graph_id != self.graph_id);
  +            doc.bake_manifest.entries.extend(entries);
               return Ok(doc.build_report(vec![], vec![], vec![]));
           }
  ```
  *(And add `BimElement::DirectSolid { story_id, mesh, .. }` to `StoryRepeaterNode` in `nodes.rs:369` and `lib.rs:364`, translating `mesh` vertices/faces/edges in `+Z` by `levels * spacing`.)*

---

### `[P1-DWG-01]` `slice_horizontal_plan` Panics on Unresolved `Room.story_id` (`doc.stories[story_id]`) and `try_convert_dxf_to_dwg` Fails on Re-Export via `fs::hard_link` (`AlreadyExists`)

- **File & Lines**: `crates/mrarch-dwg/src/slice.rs:479-481`; `crates/mrarch-dwg/src/export.rs:145-148`
- **Severity**: **P1 (Bug — runtime panic on deserialized documents & guaranteed failure overwriting existing `.dwg`)**
- **Reproduction & Proof**:
  1. **Direct index panic in `symbols()` (`slice.rs:479-480`)**:
     ```rust
     let base = doc.story_elevation(*story_id);
     if z >= base && z < base + doc.stories[story_id].height_mm {
     ```
     Line 479 safely calls `doc.story_elevation(*story_id)` (`unwrap_or(0.0)`), and line 480 immediately indexes `doc.stories[story_id]` directly! Because `Document::load` deserializes JSON without calling `validate_element`, slicing any loaded JSON where a `Room` references a missing `story_id` **panics**.
  2. **`fs::hard_link` fails on iterative `.dwg` export (`export.rs:146`)**:
     `fs::hard_link(path, dwg_path)?;` fails with `AlreadyExists` (`os error 17`) whenever `dwg_path` already exists from a previous export (and fails with `EXDEV` if `dwg_path` is a symlink across filesystems).
- **Minimal Fix Patch Recommendation**:
  ```diff
  --- a/crates/mrarch-dwg/src/slice.rs
  +++ b/crates/mrarch-dwg/src/slice.rs
  @@ -476,8 +476,10 @@
                   story_id,
                   boundary,
                   ..
               } if !boundary.is_empty() => {
  -                let base = doc.story_elevation(*story_id);
  -                if z >= base && z < base + doc.stories[story_id].height_mm {
  +                let Some(story) = doc.stories.get(story_id) else {
  +                    continue;
  +                };
  +                let base = story.elevation_mm;
  +                if z >= base && z < base + story.height_mm {
  ```
  ```diff
  --- a/crates/mrarch-dwg/src/export.rs
  +++ b/crates/mrarch-dwg/src/export.rs
  @@ -143,7 +143,7 @@
                   let mut signature = [0; 6];
                   fs::File::open(&path)?.read_exact(&mut signature)?;
                   if &signature == b"AC1015" {
  -                    fs::hard_link(path, dwg_path)?;
  +                    fs::rename(&path, dwg_path)?;
                       return Ok(DwgConversionResult::Converted {
                           converter: tool.into(),
                       });
  ```

---

### `[P2-DWG-02]` Multi-Story Plan View-Depth Floor Clipping, Concave Room Label Placement, Desktop AutoCAD `ACAD_GROUP` Dictionary, and Per-Facade `exterior_side_left` WWR Polish

- **File & Lines**: `crates/mrarch-dwg/src/slice.rs:340-342`, `481`; `crates/mrarch-dwg/src/dxf.rs:157-170`, `277-281`; `crates/mrarch-dwg/src/schedule.rs:94-182`
- **Severity**: **P2 (Polish / CAD & BIM edge cases)**
- **Details & Recommendations**:
  1. **Upper-story plan view-depth bound (`slice.rs:340`)**: `slice_horizontal_plan` keeps all triangles below `cut_z_mm` down to $-\infty$, so cutting a 2F plan (`z = 4500 mm`) projects 1F walls/stairs underneath 2F open doorways and double-height voids; bounding projection to the active story floor slab bottom (`z >= story_elevation - slab_tol`) keeps multi-story plans clean.
  2. **Concave / courtyard room label anchor (`slice.rs:481`)**: `boundary.iter().sum::<Vec2d>() / boundary.len() as f64` can land inside the central courtyard void for U- or O-shaped veranda rooms; fall back to an interior ear-triangle centroid when the vertex mean lies outside `boundary`.
  3. **Strict desktop AutoCAD R2000 root dictionary (`dxf.rs:277-281`)**: Adding `3 / ACAD_GROUP` → `350 / <child_dict_handle>` inside the root `OBJECTS` `DICTIONARY` (and `1001 / ACAD`, `1000 / Noto Sans CJK SC` XDATA or `PingFang.ttc` / `simhei.ttf` fallback on `MRARCH_CJK`) prevents strict desktop AutoCAD 2000–2026 DXF readers from rejecting the minimal dictionary or substituting `simplex.shx`.
  4. **Facade-oriented WWR (`schedule.rs:94-182`)**: `generate_bim_schedule` rightly excludes `OpeningKind::Archway` and `OpeningKind::Door` from `glazing_area_m2` and unions overlapping window cutouts, while `Wall.exterior_side_left` is currently unused (no N/S/E/W directional WWR breakdown, and `mrarch_core::Document::glazing_area_m2` does not clamp out-of-bounds windows the way `schedule.rs` does).

---

## Part 2 — Audit of PR #7 (`Neon`: `mrarch-render`, `mrarch-app`)

### `[P0-APP-01]` `FileWatcher` Silently Drops External MCP/CLI Saves on Sequential `writer_nonce` Collisions (`1 + 1 == 2`) and Latches File Digest Before `Document::load` Succeeds

- **File & Lines**: `crates/mrarch-app/src/watch.rs:64-71`, `99-118`
- **Severity**: **P0 (Blocker — data-loss / silent external sync drop in live Studio ↔ MCP/CLI collaboration)**
- **Reproduction & Proof**:
  In `FileWatcher::poll_now` (`crates/mrarch-app/src/watch.rs:101-118`):
  ```rust
  if !mtime_changed && !len_changed && !digest_changed {
      return WatchEvent::NoChange;
  }

  // Update observed fingerprint
  self.last_mtime = mtime;
  self.last_len = len;
  self.last_digest = digest;

  let loaded = match Document::load(&self.path) {
      Ok(doc) => doc,
      Err(e) => return WatchEvent::Error(format!("Watch reload failed: {e}")),
  };

  // Skip self-saves using writer_nonce
  if self.last_self_nonce != 0 && loaded.writer_nonce == self.last_self_nonce {
      return WatchEvent::NoChange;
  }
  ```
  1. **Sequential `writer_nonce` collision permanently drops external saves**:
     `Document::save_atomic` (`crates/mrarch-core/src/document.rs:823`) computes `self.writer_nonce = self.writer_nonce.wrapping_add(1)` (a sequential `+1` counter, **not** a random 64-bit nonce).
     - Suppose `model.mrarch.json` on disk has `writer_nonce = 1`.
     - Both **Studio** (`StudioApp`) and an external **MCP / CLI process** load `model.mrarch.json` (`writer_nonce = 1`).
     - Studio saves once (`Cmd+S`): `save_atomic` writes `writer_nonce = 2`, and `watcher.record_self_save(2)` sets `last_self_nonce = 2`.
     - Next, the external MCP/CLI process mutates the model and calls `save_atomic(&path)`: its `writer_nonce` **also increments `1 + 1 = 2`**!
     - On the next 250 ms poll, `poll_now` sees `digest_changed == true`, **latches the external file's `last_mtime`, `last_len`, and `last_digest` at lines 106–108**, loads `loaded.writer_nonce == 2`, matches `loaded.writer_nonce == self.last_self_nonce` (`2 == 2` at line 116), and returns **`WatchEvent::NoChange` — permanently dropping the external update**!
     - *(Proof in Neon's own test suite: `crates/mrarch-app/src/tests.rs:312` had to manually write `ext.writer_nonce += 50;` specifically to dodge this `1 + 1 == 2` collision!)*
  2. **Premature fingerprint latch prevents retry after transient read/parse failure**:
     Lines `106-108` overwrite `last_mtime`, `last_len`, and `last_digest` *before* `Document::load(&self.path)` (`line 110`) succeeds. If `Document::load` hits a transient read/sharing error after `probe_file` read the updated file, subsequent 250 ms ticks see `digest == self.last_digest` and return `WatchEvent::NoChange` forever instead of retrying.
- **Minimal Fix Patch Recommendation**:
  Pair `last_self_nonce` with `last_self_digest` in `record_self_save`, and latch `(last_mtime, last_len, last_digest)` **only after** `Document::load` succeeds:
  ```diff
  --- a/crates/mrarch-app/src/watch.rs
  +++ b/crates/mrarch-app/src/watch.rs
  @@ -30,6 +30,7 @@
       last_len: u64,
       last_digest: Option<u64>,
       last_self_nonce: u64,
  +    last_self_digest: Option<u64>,
   }
  @@ -46,6 +47,7 @@
               last_len,
               last_digest,
               last_self_nonce: 0,
  +            last_self_digest: None,
           }
       }
  @@ -58,6 +60,7 @@
               self.last_mtime = mtime;
               self.last_len = len;
               self.last_digest = digest;
  +            self.last_self_digest = digest;
           }
           self.last_poll = Some(Instant::now());
       }
  @@ -102,18 +105,21 @@
               return WatchEvent::NoChange;
           }
  -        // Update observed fingerprint
  -        self.last_mtime = mtime;
  -        self.last_len = len;
  -        self.last_digest = digest;
  -
           let loaded = match Document::load(&self.path) {
               Ok(doc) => doc,
               Err(e) => return WatchEvent::Error(format!("Watch reload failed: {e}")),
           };
  +        self.last_mtime = mtime;
  +        self.last_len = len;
  +        self.last_digest = digest;
  -        // Skip self-saves using writer_nonce
  -        if self.last_self_nonce != 0 && loaded.writer_nonce == self.last_self_nonce {
  +        // Skip self-saves only when BOTH writer_nonce AND exact content digest match our save
  +        if self.last_self_nonce != 0
  +            && loaded.writer_nonce == self.last_self_nonce
  +            && digest == self.last_self_digest
  +        {
               return WatchEvent::NoChange;
           }
  ```

---

### `[P1-APP-02]` VCB Rejects Spec Comma-Pair Grammar (`6000,4000`, `,4000`) & Imperial/Uppercase Unit Suffixes (`10'`, `12"`, `3.3M`), Never Calls `Document::amend_last_op`, and `Cmd+Z` in Command Bar Undoes 3D Model History

- **File & Lines**: `crates/mrarch-app/src/studio.rs:909-962`, `994-1040`, `1081-1091`, `1602-1619`
- **Severity**: **P1 (Spec flaw & UX bug — breaks `ADR-001` §2–§3 VCB contract & focus isolation)**
- **Reproduction & Proof**:
  1. **Comma-separated VCB dimensions always error (`studio.rs:914`, `1085`)**: `handle_vcb_text_char` explicitly admits `','` into `self.vcb_input`, yet `submit_vcb` passes the unsplit string directly to `parse_length_mm(&raw)`. Typing `6000,4000` or `,4000` (`ADR-001` §2, `INTERACTION_DESIGN.md` §1) fails with `Invalid length literal: 6000,4000` and leaves `vcb_input` un-cleared.
  2. **Silent `304×` unit-stripping bug on imperial & uppercase suffixes (`studio.rs:1085`)**: `handle_vcb_text_char` only accepts `'.' | ',' | '-' | 'm' | 'c' | 'f' | 't' | 'i' | 'n'`, silently dropping `'`, `"`, uppercase `'M'`/`'F'`/`'C'`, and Chinese unit characters (`米`, `毫米`). Typing `10'` (10 feet = `3048 mm`) silently drops `'` and commits **`10` (`10 mm`)**!
  3. **`Document::amend_last_op` never called & 9/11 tools ignored (`studio.rs:917-959`)**: Post-commit VCB typing in `ActiveTool::Wall` spawns a second overlapping wall from `(0, 0)` via `apply_op` instead of amending the tip transaction via `amend_last_op(expected_revision, ...)` (`ADR-001` §3 item 1), and in `Rect`, `PushPull`, `Slab`, `Column`, `Roof`, `Window`, and `Door` it mutates nothing at all.
  4. **`Cmd+Z` focus leak & missing mode-less tool keys (`studio.rs:1011-1039`, `1602-1619`)**: `handle_shortcut` handles `Cmd+Z` *before* `if text_input_focused { return false; }`, so pressing `Cmd+Z` to undo text inside the focused Rhino Command Bar simultaneously undoes the last 3D BIM element in `self.doc`! Also, `Space` (`Select`), `W` (`Wall`), `R` (`Rect`), and `P` (`PushPull`) from `INTERACTION_DESIGN.md` §1 are unmapped in `StudioKey` / `map_egui_key`.
- **Minimal Fix Patch Recommendation**:
  - Move `StudioKey::KeyZ` undo/redo after `if text_input_focused { return false; }` (leaving only `Cmd+S` global), and add `Space`, `KeyW`, `KeyR`, `KeyP` to `StudioKey` / `map_egui_key` when `!text_input_focused && !alt && !cmd_or_ctrl`.
  - Allow `'`, `"`, ASCII letters (lowercased), and `米`/`厘`/`毫`/`公`/`尺` in `handle_vcb_text_char`.
  - Split `raw.split_once(',')` in `submit_vcb` (preserving previous X or Y for leading-comma `,4000`), support `Rect`/`Slab`/`Column`/`Roof`, and store `last_vcb_amend: Option<(u64, ActiveTool, ElementId)>` so retroactive VCB edits call `self.doc.amend_last_op(expected_rev, op)`.

---

### `[P1-APP-03]` Viewport Tool Strip Clicks, Voice HUD Input, and Idempotent GH Drawer Bake Are Stubbed/Duplicating, Rhino Autocomplete Popup Never Closes & Drops Focus, and Undo/Section Preview Locks Out Live Watch Reloads

- **File & Lines**: `crates/mrarch-app/src/studio.rs:150-163`, `703-707`, `835-851`, `873-883`, `965-983`, `1015-1028`, `1306-1352`, `1388-1467`, `1515-1531`; `crates/mrarch-app/src/graph_drawer.rs:235-321`
- **Severity**: **P1 (UX / Spec completeness flaws across Studio chrome)**
- **Reproduction & Proof**:
  1. **Viewport primary clicks & `XYZ` readout unhooked (`studio.rs:1306`, `1388-1467`)**: Primary viewport click/drag only acts on `ActiveTool::Orbit`; the remaining 10 SketchUp Tool Strip modes perform no ground-plane drawing or selection picking on canvas click, and `self.cursor_world_mm` stays hardcoded at `(0, 0, 0)`.
  2. **GH Drawer `Bake to BIM` stacks duplicate buildings (`graph_drawer.rs:248-311`)**: `GraphCanvasState::bake_to_document` ignores `doc.bake_manifest` and allocates 6 new element IDs on every click (clicking `Bake to BIM` 3 times creates 18 overlapping slabs, walls, and roofs), while `"demo"` (`studio.rs:706`) discards the bake report and returns an empty `+0 ~0 -0` `DeltaReport`.
  3. **Rhino Command Bar autocomplete popup UX (`studio.rs:150-163`, `873-883`, `1338-1352`)**:
     - Not gated on `cmd_resp.has_focus()`, so leaving partial text in `Cmd:` leaves the popup permanently floating over the UI.
     - Matches `head` even after a space (`"wall 0 0 6000"` still pops up `"wall ..."`), lacks `Tab`/`↑`/`↓`/`Esc` keyboard completion, and clicking a suggestion drops keyboard focus from `cmd_resp`.
     - `COMMAND_CATALOG` lists only 10 full words (`wall`, `slab`, ...), omitting all Rhino short aliases (`WA`, `REC`, `WIN`, `DR`, `SL`, `COL`, `COLGRID`, `RF`, `ST`, `RM`, `BOX`, `M`, `RO`, `DEL`, `SEL`, `SEC`, `STORY`) from `INTERACTION_DESIGN.md` §2.
  4. **Voice HUD & Watch/Dirty/Undo conflicts (`studio.rs:841`, `981`, `1022`, `1515-1531`)**:
     - Pressing `V` opens a static red pill with no voice transcript/utterance input field or `executor.execute_text` submission path (while digits typed during PTT leak into `vcb_input`).
     - Sliding the Section Cut inspection slider (`set_section_mode`, `line 981`) or pressing `Cmd+Z` back to the exact saved state (`line 1022`) forces `self.dirty = true`, blocking clean live MCP auto-reloads; and clicking `"Reload External"` (`apply_external_reload`, `line 841`) replaces `self.doc` with an empty `undo_stack` so an accidental reload cannot be undone with `Cmd+Z`.
- **Minimal Fix Patch Recommendation**:
  - Track `saved_revision: u64` on `StudioApp` and compute `self.dirty = self.doc.revision != self.saved_revision`.
  - In `GraphCanvasState::bake_to_document`, look up `(graph_id: "studio-gh-pavilion", node_id, slot)` in `doc.bake_manifest` to emit `Op::UpdateElement` when already baked and `Op::AddElement` + `bake_manifest.upsert(...)` on first bake.
  - Gate the autocomplete `egui::Area` on `cmd_resp.has_focus() && !self.command_input.contains(char::is_whitespace)`, call `cmd_resp.request_focus()` on suggestion click, and add the Rhino alias table to `COMMAND_CATALOG`.
  - Render an auto-focused single-line `voice_input` `TextEdit` inside the Voice HUD when `self.voice_ptt_active` is active, routing `Enter` to `self.submit_command(&voice_cmd)`.

---

### `[P1-APP-04]` `GlStateGuard` Clobbers `egui_glow` Premultiplied Blend Factors (`glBlendFuncSeparate`) Without Restoring Them, and GPU Translucent Glazing Lacks Back-to-Front Depth Sorting

- **File & Lines**: `crates/mrarch-app/src/viewport_gl.rs:378-401`, `480`, `502-510`, `647-741`
- **Severity**: **P1 (Bug — violates `ADR-001` §2 `egui_glow` GL state save/restore & breaks multi-pane glazing alpha order)**
- **Reproduction & Proof**:
  1. **Incomplete OpenGL blend state restore (`viewport_gl.rs:480`, `647-741`)**:
     Line `480` executes `gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA)` inside `egui::PaintCallback`. `egui_glow` paints premultiplied-alpha UI meshes (`ONE, ONE_MINUS_SRC_ALPHA` RGB; `ONE_MINUS_DST_ALPHA, ONE` Alpha), yet `GlStateGuard` saves only `gl.is_enabled(glow::BLEND)` and **never saves or restores `BLEND_SRC_RGB`, `BLEND_DST_RGB`, `BLEND_SRC_ALPHA`, `BLEND_DST_ALPHA`, `BLEND_EQUATION_RGB`, or `BLEND_EQUATION_ALPHA`**.
  2. **Unsorted translucent glazing triangles on GPU (`viewport_gl.rs:378-401`, `502-510`)**:
     Unlike `mrarch-render/src/raster.rs:121`, `ViewportGlRenderer::paint` pushes translucent `glass_verts` in raw `ElementId` order without sorting back-to-front by camera-space $z$ before drawing with `depth_mask(false)`, causing view-dependent tint inversion when looking through parallel glass walls.
- **Minimal Fix Patch Recommendation**:
  ```diff
  --- a/crates/mrarch-app/src/viewport_gl.rs
  +++ b/crates/mrarch-app/src/viewport_gl.rs
  @@ -661,6 +661,12 @@
       depth_func: u32,
       depth_mask: bool,
       blend: bool,
  +    blend_src_rgb: u32,
  +    blend_dst_rgb: u32,
  +    blend_src_alpha: u32,
  +    blend_dst_alpha: u32,
  +    blend_eq_rgb: u32,
  +    blend_eq_alpha: u32,
       color_mask: [bool; 4],
       cull_face: bool,
       clip_dist0: bool,
  ```
  Query those 6 integer parameters with `gl.get_parameter_i32(...) as u32` in `GlStateGuard::save` and restore via `gl.blend_func_separate(...)` and `gl.blend_equation_separate(...)` in `Drop::drop`; sort translucent triangles by `frame.world_to_camera_f64(centroid).z` ascending before building `glass_verts`.

---

### `[P1-RENDER-05]` `render_svg` Emits Malformed XML 1.0 on Control Chars & `Inf` Projections, Lacks `AlignedDims` Content `<clipPath>` (Bleeding Grid/Shadows Across Paper Margins), and Clips/Overlaps Title Block Text in PNG & SVG

- **File & Lines**: `crates/mrarch-render/src/svg.rs:82-155`, `320-354`, `388-401`; `crates/mrarch-render/src/raster.rs:1022-1097`; `crates/mrarch-render/src/camera.rs:437-440`
- **Severity**: **P1 (Bug — XML well-formedness & `AlignedDims` / Title Block clipping contract)**
- **Reproduction & Proof**:
  1. **XML 1.0 fatal parse error on C0 control chars & `Inf` coordinates**:
     - `xml_escape` (`svg.rs:388-401`) escapes `& < > " '` but copies XML 1.0 forbidden control characters (`'\x00'..='\x08'`, `'\x0B'`, `'\x0C'`, `'\x0E'..='\x1F'`, `'\u{FFFE}'`, `'\u{FFFF}'`) verbatim into `<text>`, causing browsers, Inkscape, and strict XML parsers to reject the SVG document.
     - `CameraFrame::clip_to_viewport` (`camera.rs:438`) checks `!clip.w.is_finite()` without checking `!clip.is_finite()`, allowing extreme `DirectSolid` coordinates to overflow `ndc_x` to `inf` and emit invalid `points="inf,..."` in SVG.
  2. **Missing `AlignedDims` content `<clipPath>` in `render_svg` (`svg.rs:82-318`)**:
     When non-64-multiple dimensions are requested (e.g. `1000 × 750` → `1024 × 768` canvas with `content_x = 12, content_y = 9`), `render_png` confines pixels strictly to `[12..1012] × [9..759]`, whereas `render_svg` has no `<clipPath>` around `grid`, `shadow`, `surfaces`, `poche-cut`, `creases`, or `silhouettes`, so projected ground grid lines and sun shadows bleed across the centered paper margins.
  3. **Title block text collision & margin overflow (`raster.rs:1022-1085`, `svg.rs:321-353`)**:
     - In `raster.rs`, `draw_bitmap_text` breaks only at `x + 6 >= img.width()` (`dims.canvas_w`) instead of stopping before the right-hand graphic scale bar (`bx0 - 8`) or `dims.content_x + dims.content_w`. Even the **default** 50-char label `"MR.ARCH STUDY  |  TECHNICAL PEN  |  MIST ARCHITECT"` (`300 px` wide from `x0 + 12`) overwrites the graphic scale bar for any `width <= 420` (e.g. `320×256`, `384×256`) and spills past `content_x + content_w` into the right `AlignedDims` paper border! Meanwhile, Chinese titles (`"云栖庭院茶亭"`) and common ASCII punctuation (`( ) _ , #`) hit `_ => [0x00; 7]` and render as blank gaps.
     - In `svg.rs:321-353`, unlike `raster.rs:198` (`dims.content_w >= 192 && dims.content_h >= 128`), `render_svg` draws a `28 px`-tall title block unconditionally even on tiny `content_h < 28` viewports (`y0 < vp.y`) with no horizontal text clip.
- **Minimal Fix Patch Recommendation**:
  ```diff
  --- a/crates/mrarch-render/src/svg.rs
  +++ b/crates/mrarch-render/src/svg.rs
  @@ -392,7 +392,10 @@
               '>' => out.push_str("&gt;"),
               '"' => out.push_str("&quot;"),
               '\'' => out.push_str("&apos;"),
  -            _ => out.push(c),
  +            c if matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}') => {
  +                out.push(c)
  +            }
  +            _ => out.push(' '),
           }
       }
       out
  ```
  - Check `!clip.is_finite()` in `CameraFrame::clip_to_viewport` (`camera.rs:438`).
  - Define `<clipPath id="content-clip"><rect x="{vp.x}" y="{vp.y}" width="{vp.width}" height="{vp.height}"/></clipPath>` inside `<defs>` in `svg.rs`, apply `clip-path="url(#content-clip)"` to `grid`..`annotations`, and guard `show_title_block` on `dims.content_w >= 192 && dims.content_h >= 128`.
  - Pass `max_x` (`bx0.saturating_sub(8)` when scale bar is drawn, else `x1.saturating_sub(6)`) into `draw_bitmap_text` in `raster.rs` so title text never collides with the graphic scale bar or bleeds into the `AlignedDims` margin.

---

### `[P2-RENDER-06]` Pre-Merge `cargo fmt --check` Gate Fails on PR #7, Perspective Views Draw an Inaccurate Metric Scale Bar, and `ViewportGlRenderer::paint` Re-Triangulates Every Frame

- **File & Lines**: `crates/mrarch-render/src/{lib.rs, camera.rs, raster.rs, style.rs, svg.rs, tests.rs}`; `crates/mrarch-app/src/{lib.rs, graph_drawer.rs, studio.rs, viewport_gl.rs, tests.rs}`
- **Severity**: **P2 (Quality gate & polish)**
- **Details & Recommendations**:
  1. **Mandatory formatting gate (`AGENTS.md` §4)**: `cargo fmt -p mrarch-render -p mrarch-app -- --check` currently fails across 11 files in PR #7; run `cargo fmt -p mrarch-render -p mrarch-app` before merge.
  2. **Perspective scale bar & near-clip AO seam (`raster.rs:524-542`, `1030-1054`)**: Graphic scale bars are only metrically meaningful in orthographic projections (`if frame.orthographic`); for `CameraPreset::SectionPerspective` (`!frame.orthographic`), omit the scale bar or display `"PERSPECTIVE · NTS"` instead of using the hardcoded `0.35` constant. When `clip_triangle_near_plane_f64` clips a triangle against the near plane (`raster.rs:524`), interpolate world `Z` along the clipped polygon vertices instead of falling back to flat `avg_z`.
  3. **Per-frame CPU `earcutr` allocation in live GL callback (`studio.rs:1419`, `viewport_gl.rs:369`)**: Cache `ClippedScene` on `StudioApp` keyed by `(doc.revision, doc.section_plane)` (wrapped in `Arc<ClippedScene>`) so 60/120 Hz camera orbiting only transforms cached triangles/edges instead of cloning `Vec<BodyMesh>` and re-running `earcutr` every frame.
