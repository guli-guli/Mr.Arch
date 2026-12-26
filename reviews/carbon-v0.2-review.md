# Round 2 Adversarial Rust Code Review (v0.2.0) — Carbon (`gemini-4-carbon`)

- **Reviewer**: **Carbon** (Round 2 v0.2.0 Adversarial Rust Code Audit)
- **Attribution & License**: **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** · `MIT OR Apache-2.0`
- **Audited Pull Requests & Crate Scope**:
  - **PR #10 (`Astra 6.3`)**: `crates/mrarch-kernel/**`, `crates/mrarch-graph/**`, `crates/mrarch-dwg/**`
  - **PR #12 (`Neon`)**: `crates/mrarch-render/**`, `crates/mrarch-app/**`
- **Verification Harness Executed**:
  - `CARGO_TARGET_DIR=/tmp/mrarch-rev-carbon cargo test -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-render -p mrarch-app --locked` → **152 unit tests + 1 doc-test = 153 / 153 PASS** (`mrarch-kernel`: 44, `mrarch-graph`: 24 + 1 doc, `mrarch-dwg`: 32, `mrarch-render`: 23, `mrarch-app`: 29)
  - `CARGO_TARGET_DIR=/tmp/mrarch-rev-carbon cargo clippy -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -p mrarch-render -p mrarch-app --all-targets --locked -- -D warnings` → **0 crate warnings** (only 2 workspace-manifest unused dependency warnings in root `Cargo.toml`)
  - `cargo fmt -p mrarch-kernel -p mrarch-graph -p mrarch-dwg -- --check` → **PASS**
  - `cargo fmt -p mrarch-render -p mrarch-app -- --check` → **PASS**
  - Brand naming check (`AGENTS.md` §1): **PASS** (zero forbidden 3-character abbreviations across `crates/**/*.rs`)

---

## Executive Verdict Summary

| Pull Request | Owner | Crates Audited | Findings (`P0` / `P1` / `P2`) | Verdict |
| :--- | :--- | :--- | :---: | :---: |
| **PR #10** | **Astra 6.3** | `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg` | **1 P0 · 4 P1 · 1 P2** | **Request Changes** |
| **PR #12** | **Neon** | `mrarch-render`, `mrarch-app` | **0 P0 · 5 P1 · 2 P2** | **Request Changes** |

### High-Level Assessment

Both PRs represent major v0.2.0 engineering leaps and cleanly resolved every Round 1 blocker (`WallJustification` 90° miters, edge-sharing `push_pull_face`, anchored `infer_snap`, `FileWatcher` paired `(nonce, digest)` self-save suppression, VCB `amend_last_op`, `GlStateGuard` separate blend restore, XML 1.0 escaping, and `cargo fmt` compliance):

- **PR #10 (`Astra 6.3`)** delivers an impressively concise double-precision rational NURBS kernel (Cox–de Boor `basis` with analytical 1st/2nd jets, polar-form blossoming `bezier`, `< 1e-12 mm` exact quadratic rational circles/arcs, adaptive `14`-level Gauss–Kronrod `arc_length`, inflection-aware strip refinement, and watertight thickened timber vault shells), 5 parametric NURBS DAG nodes + `preset_nurbs_vault_pavilion_graph()`, and a zero-dependency `%PDF-1.4` / `SVG` / `AC1015` A3 sheet composer whose `xref` byte offsets, 20-byte `xref` entries (`"{offset:010} 00000 n \n"`), `/Length` byte counts, and ASCII literal escaping are exact. However:
  1. **`[P0-KERNEL-01]`**: `valid_axis` and `valid_point` admit valid-schema `NurbsCurveData` / `NurbsSurfaceData` payloads (even with unit weights `1.0` on wide unclamped knot spans, or large `f64::MAX` normal weights) whose Cox–de Boor basis overflows `k[hi] - k[lo]` to `inf` (`sum(b) == 0.0`) or overflows `H.1` to `inf`, triggering a hard process panic (`assert!(self.1 > 0. && self.1.is_finite())`) during evaluation/tessellation; and `nurbs_data::interpolate` omits `is_finite()` validation on raw `[NaN, NaN]` slices.
  2. **`[P1-KERNEL-02]`**: Revolved polar surfaces (architectural domes, cones, spheres where the profile touches the revolution axis) fail `to_body_mesh` with `Err(Geometry("singular surface normal"))`; closed revolved/extruded NURBS cylinders leave seam vertex indices unwelded so `mrarch-dwg`'s `surface_silhouettes` drops their `+X` elevation silhouette; thickened shell vertical corner edges carry downward soffit normals with `normal_b: None`; and `EdgeKind::Isocurve` stride jumps discontinuously (`14` -> `7`) while omitting `0°` seam and soffit curves.
  3. **`[P1-KERNEL-03]`**: Bernstein `roots()` skips bisection whenever a derivative extremum satisfies `|eval(t)| <= eps`, shifting cubic/degree-8 inflection roots in `intersect_plane` and `closest_point` by millimeters to centimeters, while `intersect_plane` loses offset-origin tangent hits to homogeneous cancellation.
  4. **`[P1-GRAPH-01]`**: `amend_bake_to_document` calls `doc.undo()` without updating `cache.tip` whenever a dragged slider passes back through its pre-drag value—popping the drag's base snapshot off `undo_stack` and aborting the next drag frame with `GraphError::Conflict("tip is not this graph's bake")`; and `NurbsInterpCrvNode` / `NurbsLoftNode` bypass empty-list absorption and accept coincident zero-area lofts.
  5. **`[P1-DWG-01]`**: `pdf.rs` divides `0.0 / 0.0` (`NaN`) on zero-sweep / `360°` `Arc2D` and emits bare `S` strokes on `< 2`-point `Polyline2D`; `compose_architectural_sheet` overlaps 3+ closely spaced grid bubbles and pierces Y-grid bubbles with the right-hand Section `"A"` marker; and `dxf.rs` marks inner `AcDbHatch` hole loops with external flag `92 = 3`.

- **PR #12 (`Neon`)** delivers a cohesive 4-viewport Rhino/SketchUp Studio UI, full `SKETCHUP_SHORTCUTS` coverage with mid-VCB unit-suffix protection (`2.4m`, `20cm`, `10ft`), clean `Eraser` wall-to-opening cascade filtering, 2× SSAA `render_quad_viewport_png` (`1024×768`) with per-pane CPlane grids and RGB world axes, and `render_sheet_preview_png` (`1536×1088`). However:
  1. **`[P1-APP-01]`**: `screen_to_ground_xy_with_camera` intersects only `z = story_elevation(1)`, where `ray_d.z == 0.0` in **`Front` and `Right` (2 of the 4 Rhino viewports)**—completely disabling cursor coordinates, selection, eraser, and drawing clicks in both elevation panes; double-clicking any `[Top]`/`[Front]`/`[Right]` pill clicks through into the underlying pane tool first; and `"fit"` / file-load camera framing is overwritten by `quad_cameras` in `QuadFourView`.
  2. **`[P1-APP-02]`**: Every live Teamwork UI button (`Join`, `Reserve`, `Send & Receive`, `Release All`) discards errors via `let _ =` while `teamwork_*` exits via `?` before updating `status_message`; empty-selection `Reserve` silently locks arbitrary element `#1`; multi-select offline `Reserve` partially mutates `doc.reservations` before erroring; and `TeamworkUiBridge` lacks `project_id` and pending `Op` delta plumbing.
  3. **`[P1-APP-03]`**: `StudioApp::update` processes all `Event::Key` events in a frame before any `Event::Text` event, dropping same-frame VCB digits typed right before `Enter`/`Backspace`; and `delete_selected_elements` rolls back if `active_selection` contains duplicate element IDs.
  4. **`[P1-RENDER-01]`**: `extract_structural_grid_axes` mixes slab vertices with columns/walls and, whenever `xs.len() > 6` (which triggers on **both** built-in pavilion presets!), discards all real column/wall coordinates in favor of 5 synthetic equal divisions (`3750 mm` / `3825 mm` fake bays instead of `4000 mm` / `3150 mm`); narrow/short custom sheet sizes overflow `tb_x + tb_w` outside both sheet borders into `AlignedDims` margins and collide with the footer; and `BIM QUANTITIES` reports `ROOFS: 0` for `BimElement::NurbsSurface`.
  5. **`[P1-RENDER-02]`**: `EdgeKind::Isocurve` ignores `normal_a` back-face orientation (bleeding across the underside of open `thickness_mm == 0` NURBS canopies and grazing convex horizons) and double-blends translucent segment caps (`0.52` → `0.77` beaded knots) across PNG, SVG (`stroke-opacity` vs group `opacity`), and OpenGL.

---

## Part 1 — Audit of PR #10 (`Astra 6.3`: `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`)

### `[P0-KERNEL-01]` Validated `NurbsCurve3d` / `NurbsSurface3d` Inputs Trigger Hard `assert!` Panics in `H::point()` via Wide Unclamped Knot Spans (Even With Unit Weights `1.0`) or `f64::MAX` Weights, and `nurbs_data::interpolate` Emits `NaN` Curves

- **File & Lines**:
  - `crates/mrarch-kernel/src/nurbs_data.rs:6-19`, `124-135`
  - `crates/mrarch-kernel/src/nurbs.rs:16-46`, `55-61`
- **Severity**: **P0 (Crash / DoS panic reachable from deserialized `.mrarch.json` and `.archgraph.json` payloads that pass `valid_curve` / `valid_surface`)**
- **Reproduction & Mathematical Proof**:
  `H::point` (`crates/mrarch-kernel/src/nurbs.rs:55-60`) executes an unconditional `assert!`:
  ```rust
  fn point(self) -> Vec3d {
      assert!(
          self.1 > 0. && self.1.is_finite(),
          "invalid homogeneous denominator"
      );
      self.0 / self.1
  }
  ```
  Two distinct classes of inputs pass `NurbsCurve3d::new` / `NurbsSurface3d::new` (`nurbs_data::valid_curve` / `valid_surface`) and `NodeGraph::from_json`, then **panic the process** on `eval` / `to_body_mesh` / `DocumentTessellator`:
  1. **Zero-denominator panic with normal unit weights `w = 1.0` (`nurbs_data.rs:13`, `nurbs.rs:36`)**:
     `valid_axis` checks `(k[n] - k[p]).is_finite()`, forgetting that Cox–de Boor `basis()` divides by `k[hi] - k[lo]` across outer support knots `k[0..=n+p]`.
     Construct `NurbsCurveData` with `degree = 2`, `control_points = vec![Vec3d::ZERO, Vec3d::X, Vec3d::Y]`, **`weights = vec![1.0, 1.0, 1.0]`**, and `knots = vec![-1.5e308, -1.5e308, -0.5e308, 0.5e308, 1.5e308, 1.5e308]`:
     - `k[n] - k[p] = 0.5e308 - (-0.5e308) = 1.0e308` (`is_finite() == true`), so `valid_axis` returns **`true`** and `NurbsCurve3d::new` returns **`Ok`**.
     - Calling `curve.eval(0.0)` computes `k[3] - k[1] = 2.0e308 = +inf` and `k[4] - k[2] = +inf` → `inv = 0.0` → **`b = [0.0, 0.0, 0.0]`** → `h[0].1 == 0.0` → **hard `assert!` panic**!
  2. **Overflow panic on large `is_normal()` weights (`nurbs_data.rs:17-19`)**:
     `valid_point` checks `*w > 0. && w.is_normal() && (*p * *w).is_finite()`. For `degree = 2`, `control_points = [Vec3d::ZERO, Vec3d::X, Vec3d::Y]`, `weights = [f64::MAX; 3]`, `knots = [0., 0., 0., 1., 1., 1.]`, every `(p, w)` satisfies `valid_point`, so `NurbsCurve3d::new` returns `Ok`; calling `curve.eval(0.003)` overflows `h[0].1` to `+inf` and **panics** in `H::point()`.
  3. **Unchecked `NaN` in `nurbs_data::interpolate` (`nurbs_data.rs:124-135`)**:
     `if pts.len() < 2 || pts.windows(2).any(|p| p[0] == p[1])` relies on `==`, which evaluates to `false` on `NaN`, and returns `Ok(Curve)` without calling `valid_curve`—so `nurbs_data::interpolate(&[Vec3d::splat(f64::NAN), Vec3d::splat(f64::NAN)])` returns `Ok` with all-`NaN` control points.
- **Minimal Concrete Fix**:
  Bound full knot span `(k[n + p] - k[0]).is_finite()` in `valid_axis`, bound weights/coordinates to safe finite architectural magnitudes in `valid_point`, and validate `valid_curve` at the end of `interpolate`:
  ```diff
  --- a/crates/mrarch-kernel/src/nurbs_data.rs
  +++ b/crates/mrarch-kernel/src/nurbs_data.rs
  @@ -10,12 +10,13 @@
           && k.iter().all(|x| x.is_finite())
           && k.windows(2).all(|x| x[0] <= x[1])
           && k[p] < k[n]
  -        && (k[n] - k[p]).is_finite()
  +        && (k[n + p] - k[0]).is_finite()
  +        && (k[n + p] - k[0]) <= 1e18
           && (0..n).all(|i| k[i] < k[i + p + 1])
           && (p + 1..n).all(|i| k[i] == k[p] || k[i] == k[n] || k[i] > k[i - p])
   }
   fn valid_point(p: &Vec3d, w: &f64) -> bool {
  -    *w > 0. && w.is_normal() && (*p * *w).is_finite()
  +    (1e-12..=1e12).contains(w) && p.is_finite() && p.abs().max_element() <= 1e15
   }
  @@ -122,12 +123,14 @@
       if pts.len() < 2 || pts.windows(2).any(|p| p[0] == p[1]) {
           return Err("distinct consecutive interpolation points required");
       }
       let control_points = cubic_controls(pts);
  -    Ok(Curve {
  +    let c = Curve {
           degree: 3,
           weights: vec![1.; control_points.len()],
           control_points,
           knots: bezier_knots(3, pts.len() - 1),
  -    })
  +    };
  +    valid_curve(&c).then_some(c).ok_or("non-finite interpolation points")
   }
  ```

---

### `[P1-KERNEL-02]` Revolved Polar Surfaces (Domes/Cones) Fail `to_body_mesh`, Closed NURBS Cylinders Drop Seam Silhouettes in `mrarch-dwg`, Thickened Shell Corner Edges Carry Wrong Normals, and `EdgeKind::Isocurve` Count/Placement Has Discontinuities

- **File & Lines**:
  - `crates/mrarch-kernel/src/nurbs.rs:519-535`, `647-729`
  - `crates/mrarch-dwg/src/slice.rs:285-311`
- **Severity**: **P1 (Geometry / NURBS tessellation & silhouette correctness)**
- **Reproduction & Proof**:
  1. **Architectural domes, cones, and spheres cannot be tessellated (`nurbs.rs:519-535`, `647-656`)**:
     Revolve a quarter-circle arc from `(3000, 0, 0)` to apex `(0, 0, 3000)` around `Vec3d::Z` via `NurbsSurface3d::revolve(&arc, Vec3d::ZERO, Vec3d::Z, TAU, 150.0)`. At `u = 1.0` (the dome apex on the revolution axis), all V control points equal `(0, 0, 3000)`, so $\partial S / \partial v = \mathbf{0}$. `dome.to_body_mesh(...)` aborts the entire mesh at line `651` with `Err(Geometry("singular surface normal"))`, and `DocumentTessellator::tessellate_document` silently drops the dome from the building.
  2. **Closed revolved/extruded NURBS surfaces lose their `+X` elevation silhouette in 2D drawings (`nurbs.rs:664-687`, `mrarch-dwg/src/slice.rs:285-311`)**:
     In `to_body_mesh`, when `closed_v == true` (e.g. `revolve(..., TAU)` or a lofted/extruded `circle`), `if boundary && closed { continue; }` suppresses seam `FeatureEdge`s while leaving seam vertices `j = 0` (`0..w`) and `j = h - 1` (`(h - 1) * w .. h * w`) as **distinct `u32` vertex indices**. Downstream, `surface_silhouettes` (`crates/mrarch-dwg/src/slice.rs:297`) keys triangle adjacency by raw vertex-index pairs `(x.min(y), x.max(y))` instead of 3D position keys—so across the `+X` seam (`v = 0 / 1`), the front-facing (`-Y`) and back-facing (`+Y`) triangles never pair, dropping the entire `+X` silhouette edge in `SouthElevation`!
  3. **Thickened shell vertical corner edges have wrong `normal_a` and missing `normal_b` (`nurbs.rs:713-728`)**:
     On open thickened shells (`solid && !closed_u && !closed_v`, including `preset_nurbs_vault_pavilion_graph()`), lines `714-716` call `feature(&mut mesh, corner, corner + top, EdgeKind::SharpCrease, None)` where `corner < count` is on the **soffit** skin (`mesh.normals[corner] = -n`, pointing downward) and `normal_b = None`. Because `classify_edge_tier` (`mrarch-render/src/raster.rs:1342`) requires `(Some(na), Some(nb))`, all 4 vertical outer corners of a thickened vault shell can never promote to `EdgeTier::Silhouette`.
  4. **`EdgeKind::Isocurve` count discontinuity, adaptive bunching, missing `0°` seam, and missing soffit curves (`nurbs.rs:685-711`)**:
     - `((limit - 1) / 8).max(1)` (`line 689`) jumps from stride `1` (`14` interior isocurves when `limit - 1 = 15`) to stride `2` (`7` isocurves when `limit - 1 = 16`), leaves an asymmetric remainder strip when `limit - 1` is not divisible by stride, and clusters isocurves into high-curvature adaptively refined regions because `pos` indexes refined grid rows rather than parameter intervals.
     - When `closed == true`, skipping both `pos == 0` and `pos == limit - 1` leaves a missing meridian gap at `0°` (`v = 0`).
     - When `solid == true`, isocurves are only emitted on the offset top skin (`x + top, y + top`), leaving the design soffit (`0..count`) with zero isocurves when viewed from underneath.
- **Minimal Concrete Fix**:
  - When `du.cross(dv).try_normalize()` is `None` at a polar boundary `u_0`/`u_max` (or `v_0`/`v_max`), evaluate the limit normal at `(u ± 1e-7 * (u_hi - u_lo)).clamp(u_lo, u_hi)` (or from adjacent non-degenerate partial cross-products).
  - Weld closed-seam vertex indices (`idx(i, h - 1) -> idx(i, 0)` when `closed_v`, `idx(w - 1, j) -> idx(0, j)` when `closed_u`) or key `surface_silhouettes` in `slice.rs:297` by quantized 3D position keys `((p / EPS).round())`.
  - Pass the two meeting vertical rim normals `(Some(n_side_u), Some(n_side_v))` to the 4 vertical corner `FeatureEdge`s, emit `pos == 0` as `EdgeKind::Isocurve` when `closed == true`, emit soffit isocurves (`feature(&mut mesh, x, y, EdgeKind::Isocurve, None)`) when `solid == true`, and select ~8 uniform parameter stations (seeded in `stations()`) for `EdgeKind::Isocurve`.

---

### `[P1-KERNEL-03]` Bernstein `roots()` Skips Bisection When a Derivative Extremum Lies Within `eps`, Shifting Inflection Roots in `intersect_plane` & `closest_point`, and `intersect_plane` Drops Distant-Origin Tangents & Duplicates Near-Knot Crossings

- **File & Lines**: `crates/mrarch-kernel/src/nurbs.rs:248-296`, `346-389`
- **Severity**: **P1 (NURBS root-finding & plane-intersection accuracy)**
- **Reproduction & Proof**:
  1. **Skipped bisection near flat inflections (`nurbs.rs:372-385`)**:
     ```rust
     let (l, r) = (eval(last), eval(t));
     if l.abs() > eps && r.abs() > eps && l.signum() != r.signum() {
         // 55-step bisection ...
     }
     if r.abs() <= eps {
         out.push(t)
     }
     ```
     Consider a `10,000 mm` cubic curve with $z(t) = 10\,000\,(2t - 1)^3 + 1.9 \times 10^{-10}\;\text{mm}$ (`scale = 10_000`, `eps = 2e-10`) intersected with $z = 0$: `roots(&d)` returns inflection $t_1 = 0.5$ where `r = eval(0.5) = +1.9e-10 <= eps` while `l = eval(0.0) = -10_000`. Because `r.abs() > eps` is `false`, bisection on `[0.0, 0.5]` is **skipped** and `0.5` is emitted instead of the true crossing $t = 0.499867$—a **`1.33 mm` positional error** (and up to **`> 100 mm`** on the degree-$3p-1 = 8$ stationarity polynomial inside `closest_point`!).
  2. **Catastrophic cancellation on distant-origin tangent planes (`nurbs.rs:278-281`)**:
     `plane.normal.dot(h.0 - plane.origin * h.1)` multiplies `control_points[i] * w_i` before subtracting `plane.origin * w_i`. For a `R = 2500 mm` circle at survey offset `o = (1_000_000., 0., 0.)` and tangent plane `Plane3d::new(o + n * 2500., n)` (`n = Vec3d::new(1., 2., 0.).normalize()`), cancellation leaves residual `~2.2e-10 mm > eps (5e-11 mm)` with constant negative sign, returning **0 hits** instead of 1.
  3. **Zero-normal plane, near-knot duplicate hits, and exact `==` seam dedup (`nurbs.rs:277-294`)**:
     - Struct-literal `Plane3d { origin, normal: Vec3d::ZERO }` yields `scale == 0.0` and falsely returns every knot endpoint `[0., 1.]`.
     - A single plane crossing `1e-11 mm` from an interior knot where Span 0 has `scale = 10_000` (`eps = 2e-10`, snapping to `t = 1.0`) and Span 1 has `scale = 10` (`eps = 2e-13`, bisecting to `u = knot + 1e-9`) exceeds `1e-12 * (hi - lo)` and emits **2 duplicate hits**.
     - Seam dedup checks `hits[0].0 == lo && hits.last().unwrap().0 == hi` with exact float equality instead of parameter tolerance.
- **Minimal Concrete Fix**:
  - Normalize `let Some(n) = plane.normal.try_normalize() else { return vec![]; };` in `intersect_plane`, and compute shifted homogeneous coordinates `n.dot((cp - plane.origin) * w)` directly on `(control_points[i] - plane.origin)` before blossoming into Bezier form to eliminate survey-coordinate cancellation.
  - In `roots()`, bisect whenever `(l < -eps && r > eps) || (l > eps && r < -eps)`, and when `r.abs() <= eps` while `l.abs() > eps && l.signum() != r.signum()`, still bisect `[last, t]` to `eval(mid) == 0` tolerance before falling back to `t` for true same-sign tangencies.

---

### `[P1-GRAPH-01]` `amend_bake_to_document` Corrupts Undo Stack & Fails Mid-Drag When a Slider Crosses Its Pre-Drag Value; `NurbsInterpCrvNode` & `NurbsLoftNode` Bypass Empty-List Lacing & Accept Coincident/Overshooting Lofts

- **File & Lines**:
  - `crates/mrarch-graph/src/lib.rs:427-446`, `607-622`
  - `crates/mrarch-graph/src/nodes.rs:108-118`, `199-238`
  - `crates/mrarch-kernel/src/nurbs_data.rs:137-179`
- **Severity**: **P1 (Broken live slider-amendment transaction state & NURBS node validation)**
- **Reproduction & Proof**:
  1. **Mid-drag failure & popped `undo_stack` in `amend_bake_to_document` (`crates/mrarch-graph/src/lib.rs:607-622`)**:
     ```rust
     let report = if ops.is_empty() {
         if amend_base.is_some() {
             doc.undo()?
         } else {
             doc.build_report(vec![], vec![], vec![])
         }
     } else {
         ...
         self.cache.borrow_mut().tip = Some((doc.revision, removed));
         result
     };
     ```
     Reproduce with `preset_nurbs_vault_pavilion_graph()`:
     - Initial bake at `eave = 3300.0` (`rev = 1`, `undo_stack = [snap_empty]`).
     - Start slider drag: `set_slider(1, 3500.0)` → `bake_to_document` (`rev = 2`, `undo_stack = [snap_empty, snap_3300]`, `tip = Some((2, {}))`).
     - Drag tick 1: `set_slider(1, 3600.0)` → `amend_bake_to_document(&mut doc, 2)` (`rev = 3`, `tip = Some((3, {}))`).
     - Drag tick 2 (user scrubs back across `3300.0` while still dragging): `set_slider(1, 3300.0)` → `amend_bake_to_document(&mut doc, 3)`. Diff against `amend_base` (`snap_3300`) produces **`ops.is_empty() == true`**, executing `doc.undo()?`:
       1. `doc.undo()` **pops `snap_3300` off `doc.undo_stack`** (pushing `snap_3600` onto `redo_stack`),
       2. increments `doc.revision` to `4`, and
       3. skips `self.cache.borrow_mut().tip = Some((doc.revision, removed))` (leaving `tip` at `3`)!
     - Drag tick 3 (`set_slider(1, 3400.0)` → `amend_bake_to_document(&mut doc, 4)`): **immediately fails with `Err(GraphError::Conflict("tip is not this graph's bake"))`**!
  2. **Missing empty-list absorption on `NurbsInterpCrvNode("points")` & `NurbsLoftNode("curves")` (`nodes.rs:108-118`)**:
     Line `108` only guards `kind == Polygon2D` before stripping `["holes", "points", "curves"]` out of `lace_inputs`. Wiring `LinearArray(count = 0)` → `NurbsCircleNode` (`V::List(vec![])`) → `NurbsLoftNode("curves")` fails the graph with `Err(GraphError::Input("loft needs at least two sections"))` instead of returning `Ok(V::List(vec![]))` per `lace_inputs`'s empty-list contract (`lib.rs:191`).
  3. **Coincident zero-area lofts & cubic weight overshoot (`nurbs_data.rs:137-179`)**:
     - `NurbsLoftNode` accepts `[circle_z0, circle_z0]` (identical coincident profiles), baking a degenerate `BimElement::NurbsSurface` with $\partial S / \partial v \equiv \mathbf{0}$ that later fails `DocumentTessellator::try_tessellate_document`.
     - For 4+ valid rational sections with varying positive weights (e.g. `[10.0, 0.1, 10.0, 10.0]`), applying unconstrained natural cubic interpolation `w = cubic_controls(&w)` (`line 158`) overshoots control weights negative (`-0.56`), rejecting valid positive-weight curves.
- **Minimal Concrete Fix**:
  - In `crates/mrarch-graph/src/lib.rs:607-622`, replace `doc.undo()?` on an empty-diff amendment with `doc.amend_last_op(doc.revision, Op::Batch { ops: vec![] })?` and update `self.cache.borrow_mut().tip = Some((doc.revision, removed));` so `undo_stack` retains `snap_3300`, `redo_stack` stays clean, and live dragging continues seamlessly.
  - Extend `nodes.rs:108` empty-list absorption to `(matches!(kind, Polygon2D | NurbsInterpCrvNode) && matches!(inputs.get("points"), Some(V::List(l)) if l.is_empty())) || (kind == NurbsLoftNode && matches!(inputs.get("curves"), Some(V::List(l)) if l.is_empty()))`.
  - In `nurbs_data::loft`, reject adjacent identical section control rows (`curves.windows(2).any(|w| w[0].control_points == w[1].control_points)`), and fall back to monotone piecewise-linear (or Fritsch–Carlson monotone cubic) weight interpolation whenever `cubic_controls(&w)` produces any weight `<= 0.0`.

---

### `[P1-DWG-01]` `%PDF-1.4` Emits `NaN` / Bare `S` Operators on Zero-Sweep or `360°` `Arc2D` and `< 2`-Point `Polyline2D`; `compose_architectural_sheet` Overlaps 3+ Close Grid Bubbles & Collides Section `"A"` Callouts With Y-Grid Bubbles; DXF `AcDbHatch` Sets External Flag `92 = 3` on Inner Holes

- **File & Lines**:
  - `crates/mrarch-dwg/src/pdf.rs:57-89`, `113-133`
  - `crates/mrarch-dwg/src/sheet.rs:264-288`, `304-319`, `528-551`, `701-711`
  - `crates/mrarch-dwg/src/dxf.rs:245-256`
- **Severity**: **P1 (PDF/SVG/DXF edge-case validity & A3 sheet annotation collisions)**
- **Reproduction & Proof**:
  *(Note: On well-formed `Sheet2D` geometry, `export_sheet_pdf` nails `%PDF-1.4` byte accounting: `ascii()` guarantees single-byte ASCII streams, `String::len()` gives exact byte `/Length` and `xref` offsets, and `writeln!(pdf, "{offset:010} 00000 n ")` emits exact 20-byte `SP LF` entries.)*
  1. **Zero-sweep / `360°` `Arc2D` & `< 2`-point `Polyline2D` in PDF & SVG (`pdf.rs:57-60, 76-89, 113-133`; `sheet.rs:701-711`)**:
     - In `pdf.rs:130`, `(a.end_deg - a.start_deg).rem_euclid(360.)` evaluates to `0.0` both when `start_deg == end_deg` and for a full-circle `360°` arc (`start_deg = 0.0, end_deg = 360.0`). Inside `arc()` (`line 58`), `count = (0.0 / 90.0).ceil() as usize = 0` and `step = 0.0 / 0.0 = f64::NAN`, dropping full `360°` arcs to a degenerate `"x y m\nS\n"` (and in `export_sheet_svg` at `sheet.rs:705`, `p == q` in `M p A r r 0 0 1 p` renders nothing per SVG 1.1 §F.6.2). Non-finite `Arc2D`/`Polyline2D`/`Line2D` coordinates write `"NaN"` into the PDF stream, and an empty `Polyline2D` emits `"0.18 w\nS\n"` (`S` without a current point, illegal per PDF 1.4 §4.4.2).
  2. **A3 sheet grid-bubble overlap & right section-marker collision (`sheet.rs:264-288`, `304-319`, `528`)**:
     - In `grid()` (`lines 265-273`), `prev` is updated only when `stagger == 0.0`. Whenever 3+ parallel walls/columns lie within `< 5.6 mm` on paper (`560 mm` at `1:100`, e.g. paper `x = 100, 102, 104`), axes 2 and 3 **both** receive `stagger = 5.0` and draw overlapping `r = 2.4 mm` bubbles (`2.0 mm < 4.8 mm`) on top of each other.
     - When `size.y / scale` reaches the `102 mm` vertical plan budget (`line 528`), `hi.y = 270.0 mm` and staggered top bubbles reach `y = 282.4 mm`, colliding with `"01 / Floor Plan"` at `y = 282.0 mm` (`line 604`).
     - `section_line()` (`line 306`) places the right section callout stem and arrow at `(hi.x + 3.0, cut_y)`, directly inside the right-hand Y-grid bubble (`center = (hi.x + 5.0, y_grid)`, `r = 2.4` → `x ∈ [hi.x + 2.6 .. hi.x + 7.4]`) whenever `section_y_mm` aligns with a structural Y-grid line (reproduced in `tests::sheets::sample()` at `y = 2100 mm`).
  3. **DXF `AcDbHatch` inner hole loop flags & duplicate closing point (`dxf.rs:245-256`)**:
     `write_drawing` writes `92 = 3` (`External | Polyline`) for **every** loop in `group` instead of `92 = 3` on outer loops and `92 = 2` (`Polyline` island) on enclosed void loops (`group[1..]`), and omits the `if p.len() > 2 && p.first() == p.last()` duplicate-closing-vertex strip applied to `LWPOLYLINE` at `line 263`.
- **Minimal Concrete Fix**:
  - In `pdf.rs` (and `export_sheet_svg`), skip non-finite primitives and polylines with `< 2` finite points; compute `let raw_sweep = a.end_deg - a.start_deg; let sweep = if raw_sweep.abs() >= 360.0 - 1e-9 { 360.0 } else { raw_sweep.rem_euclid(360.0) };` and skip `sweep <= 1e-9`.
  - In `sheet.rs:265`, track `prev_per_row: [f64; 3]` across stagger rows `[0.0, 5.0, 10.0]`, reduce vertical plan fit denominator from `102.` to `94.` so staggered bubbles clear `y = 282.`, and move the right `section_line` callout outboard of the Y-grid bubbles (`hi.x + 10.5`).
  - In `dxf.rs:245`, strip duplicate closing vertices on hatch loops and emit `92 = 3` for outer boundary loops and `92 = 2` for inner hole loops.

---

### `[P2-GRAPH-02]` Cross-Crate `#[path = "../../mrarch-kernel/src/nurbs_data.rs"]` Include Breaks Standalone `cargo package`, Plus PDF `[label]` CJK Transliteration & DXF ASCII `%` CIF Escape Polish

- **File & Lines**:
  - `crates/mrarch-graph/src/lib.rs:30-31`
  - `crates/mrarch-dwg/src/pdf.rs:7-31`
  - `crates/mrarch-dwg/src/dxf.rs:30-43`
- **Severity**: **P2 (Packaging portability & interchange polish)**
- **Details & Fix Guidance**:
  1. **Cross-crate `#[path]` module (`mrarch-graph/src/lib.rs:30`)**: `rustc` normalizes `/` in `#[path = "../../mrarch-kernel/src/nurbs_data.rs"]` across macOS, Linux, and Windows inside a full monorepo checkout, so cross-OS workspace builds succeed. However, reaching outside `crates/mrarch-graph/` breaks `cargo package -p mrarch-graph` and compiles `nurbs_data.rs` twice. Because `nurbs_data.rs` depends exclusively on `mrarch_core` types, relocate it to `mrarch_core::nurbs` once crate-boundary locks lift.
  2. **PDF non-preset CJK fallback (`pdf.rs:24-27`)**: Standard Type 1 `/Helvetica` (`/WinAnsiEncoding`) cannot encode arbitrary CJK glyphs without a Type0 CIDFont dictionary, so user-authored Chinese room names outside the 5 preset replacements render as `"[label]  24.00 m2"`. Document this limitation or emit an optional `/KozMinPro-Regular` / `/STSong-Light` (`UniGB-UCS2-H`) CIDFont object when CJK text remains.
  3. **DXF `%` / `\` CIF escaping (`dxf.rs:33`)**: Escaping ASCII `'%'` (`37`) as `\U+0025` works in AutoCAD 2007+ Unicode parsers, whereas strict R2000 MBCS third-party readers (LibreCAD/QCAD) prefer literal `%` (or `%%%` when `%%` control codes appear) and BMP-only codepoints.

---

## Part 2 — Audit of PR #12 (`Neon`: `mrarch-render`, `mrarch-app`)

### `[P1-APP-01]` Rhino 4-Viewport `Front` & `Right` Panes Completely Drop Picking & Cursor Coordinates (`ray_d.z == 0`), Double-Clicking Any Viewport Pill Clicks Through Into the Active 3D Tool, and `"fit"` / File-Open Camera Framing Ignores `quad_cameras`

- **File & Lines**:
  - `crates/mrarch-app/src/studio.rs:2931-2984`, `2987-3009`, `3138-3163`
  - `crates/mrarch-app/src/studio.rs:3890-3918`, `3946-3950`, `3973-4005`
  - `crates/mrarch-app/src/studio.rs:2010-2016`, `2909-2911`
- **Severity**: **P1 (Broken active-pane picking in 2 of 4 Rhino viewports & double-click maximize side effects)**
- **Reproduction & Proof**:
  1. **Zero picking or cursor coordinates in `Front` and `Right` (`studio.rs:2940-2984`)**:
     `screen_to_ground_xy_with_camera` intersects the camera ray exclusively with the horizontal plane `z = story_elevation(1)`:
     ```rust
     if ray_d.z.abs() < 1e-6 {
         return None;
     }
     let t = (ground_z - ray_o.z) / ray_d.z;
     ```
     In `ViewportPane::Front` (`CameraPreset::SouthElevation`, orthographic `forward = +Y`) and `ViewportPane::Right` (`CameraPreset::EastElevation`, orthographic `forward = -X`), **`ray_d.z == 0.0` for every pixel**! Consequently, hovering or primary-clicking anywhere in `Front` or `Right` **always returns `None`**—freezing `cursor_world_mm` and making `Select`, `Eraser`, `Wall`, `Column`, and `Circle` completely non-functional in half of the 4 viewports. Even in `Perspective`, `Select` and `Eraser` (`lines 2990-3009, 3138-3163`) only test the ground-plane `z = 0` hit against 2D XY bounding boxes, missing elevated roofs, upper walls, and windows clicked above grade.
  2. **Double-clicking `[Top]`/`[Front]`/`[Right]` pill leaks primary tool clicks (`studio.rs:3891-3918` vs `3974-4001`)**:
     `resp = ui.interact(rect, ...)` covers the entire pane (including `pill_rect` at `rect.min + (8, 8)`) and executes `handle_viewport_primary_click` at line `3914` *before* `pill_resp = ui.interact(pill_rect, ...)` is registered at line `3978`. Double-clicking `[Top]` while `Circle` or `Column` is active spawns **two unwanted columns** at the top-left of the model (or plants an accidental wall/slab start anchor in `Wall`/`Rect`, or clears selection in `Select`) while maximizing the pane!
  3. **`"fit"` command & `load_file_path` ignored in `QuadFourView` (`studio.rs:2012`, `2910`, `3949`)**:
     Both update only `self.camera`, which is immediately overwritten on the next frame in `QuadFourView` by `self.camera = self.quad_cameras[pane.index()]` (`line 3949`).
- **Minimal Concrete Fix**:
  - Intersect each pane's ray with its active CPlane (`Top`/`Perspective` → horizontal `z = ground_z`; `Front` → vertical XZ plane `y = target.y`; `Right` → vertical YZ plane `x = target.x`), and for `Select` / `Eraser`, raycast 3D `cached_meshes` triangles/bboxes directly along `(ray_o, ray_d)` so elevated elements and elevation views pick accurately.
  - Register `pill_resp` *before* handling `resp.clicked_by(Primary)` and guard tool clicks with `&& !pill_rect.contains(pointer)`.
  - Route `"fit"` and `load_file_path` through `self.zoom_extents()` so both `self.camera` and `self.quad_cameras` stay synchronized.

---

### `[P1-APP-02]` Teamwork Bar Silently Swallows All Bridge & Conflict Errors (`let _ =`), Reserves Arbitrary Element `#1` on Empty Selection, Partially Mutates Offline Reservations Before Erroring, and Lacks `project_id` / Pending-Op Delta Plumbing

- **File & Lines**: `crates/mrarch-app/src/studio.rs:355-383`, `2519-2625`, `3692-3704`
- **Severity**: **P1 (Teamwork UI error handling & `TeamworkUiBridge` contract completeness)**
- **Reproduction & Proof**:
  1. **All live bridge & reservation errors silently dropped in UI (`studio.rs:2520-2609`, `3692-3704`)**:
     In `teamwork_join`, `teamwork_reserve_selected`, `teamwork_send_and_receive`, and `teamwork_release_all`, every live bridge call uses `?` *before* updating `self.status_message`, and the Teamwork bar buttons (`lines 3692-3704`) write:
     ```rust
     if ui.small_button("Join").clicked() {
         let _ = self.teamwork_join();
     }
     ```
     (and identically `let _ =` on `Reserve`, `Send & Receive`, `Release All`). Any server connection error, `ReservationConflict` (colleague holds lock), `UnauthorizedReservation`, or `RebaseConflict` produces **zero UI feedback**, leaving stale `"OK"` / `"Connected"` status text on screen.
  2. **Empty-selection `Reserve` locks arbitrary element & multi-select conflict is non-atomic (`studio.rs:2543-2567`)**:
     - When `active_selection` is empty, `self.doc.elements.keys().copied().take(1)` (`line 2546`) silently reserves whichever unrelated element happens to have the smallest ID!
     - In offline mode (`lines 2557-2566`), selecting `[1, 2]` where `#2` is reserved by `"Lin"` inserts `#1 -> current_user` into `doc.reservations` *before* returning `Err` on `#2` (non-atomic partial mutation, whose `Err` is also swallowed by `let _ =`).
  3. **Post-sync state desync & `mrarch-server` contract gap (`studio.rs:355-383`, `2520-2590`)**:
     - After `bridge.join` or `bridge.send_and_receive` mutates `self.doc`, `StudioApp` does not reconcile `active_selection`, refresh `section_mode` / `last_vcb_amend`, or update `saved_content_digest` / `dirty`.
     - Compared against `mrarch-server::TeamworkClient`, `TeamworkUiBridge::join` lacks a `project_id` input (when `doc.teamwork_project_id` is `None`), lacks selective `release(&[ElementId])`, and `StudioApp` neither blocks local edits (`Eraser` / `DEL` / VCB) on elements reserved by other teammates nor tracks committed `Op` deltas since `last_sync_revision` for `SendRequest { base_revision, ops }`.
- **Minimal Concrete Fix**:
  - Surface every `Err(e)` from `teamwork_*` into `self.status_message = format!("Teamwork error: {e}")` (both inside the methods and at button call sites).
  - Return `Err("Select one or more elements to reserve".into())` when `active_selection.is_empty()`, pre-validate all `ids` before mutating `doc.reservations` in offline mode, and reconcile selection/section/dirty digest after `join` and `send_and_receive`.
  - Add `project_id: Option<&str>` (plus a Project ID field in the Teamwork bar) and selective `release` to `TeamworkUiBridge`.

---

### `[P1-APP-03]` Two-Pass Keyboard Event Loop Drops Same-Frame VCB Digits Typed Before `Enter`/`Backspace`, and `Eraser` (`delete_selected_elements`) Rolls Back on Duplicate Selection IDs

- **File & Lines**:
  - `crates/mrarch-app/src/studio.rs:3452-3489`
  - `crates/mrarch-app/src/studio.rs:2464-2501`
- **Severity**: **P1 (VCB numeric corruption under fast typing & `Eraser` batch rollback)**
- **Reproduction & Proof**:
  1. **Out-of-order `Event::Key` vs `Event::Text` execution (`studio.rs:3452-3489`)**:
     `StudioApp::update` runs all `egui::Event::Key` events across `&events` in Pass 1 (setting `shortcut_consumed_text = true` if any hotkey fires), and only runs `egui::Event::Text` in Pass 2 when `!shortcut_consumed_text`. If `vcb_input` holds `"600"` and a single 16.6 ms frame receives `[Event::Key(Num0), Event::Text("0"), Event::Key(Enter)]`, Pass 1 executes `Enter` *before* `Text("0")` is appended—committing **`600 mm` instead of `6000 mm`** and discarding `"0"` because `shortcut_consumed_text` skips Pass 2!
  2. **Duplicate IDs in `active_selection` break `delete_selected_elements` (`studio.rs:2464-2486`)**:
     `Document::apply_op(Op::SetSelection { ids })` (`SEL 1 1`) does not deduplicate `ids`. While `delete_selected_elements` rightly strips hosted openings whose `host_wall_id` is in `selected`, it does not deduplicate `ids`: when `active_selection == vec![1, 1]`, pressing `E` dispatches `Op::Batch { ops: [RemoveElement(1), RemoveElement(1)] }`, failing on the second removal with `CoreError::ElementNotFound(1)` and rolling back the deletion.
- **Minimal Concrete Fix**:
  - Process `for ev in &events` in a **single chronological pass**, tracking a per-key suppress flag only for the `Event::Text` immediately generated by a consumed shortcut letter (e.g. `"l"`, `"r"`, `"/"`), never suppressing numeric `Event::Text` before `Enter` or `Backspace`.
  - Collect `selected` into a `BTreeSet<ElementId>` (or call `ids.sort_unstable(); ids.dedup();`) in `delete_selected_elements`.

---

### `[P1-RENDER-01]` `render_sheet_preview_png` Fabricates Synthetic Equal-Step Grid Dimensions When `xs.len() > 6` (Triggered by Both Pavilion Presets!), Overflows Sheet Borders & `AlignedDims` Margins on Narrow/Short Custom Sizes, and Reports `ROOFS: 0` for `NurbsSurface`

- **File & Lines**:
  - `crates/mrarch-render/src/sheet.rs:256-306`, `647-700`, `732-789`, `923-1122`
- **Severity**: **P1 (False architectural dimensions on construction sheets & narrow-size bounds overflow)**
- **Reproduction & Proof**:
  1. **Fabricated structural dimensions on both built-in pavilion presets (`sheet.rs:661-665`, `689-699`)**:
     `extract_structural_grid_axes` pushes every `BimElement::Slab.outer_loop` corner alongside columns and walls, and then executes:
     ```rust
     if xs.len() > 6 {
         let first = xs[0];
         let last = *xs.last().unwrap();
         let step = (last - first) / 4.0;
         xs = (0..=4).map(|i| first + f64::from(i) * step).collect();
     }
     ```
     - On `preset_courtyard_pavilion_graph()` (`-1500..13500` slab + `-500, 12500` walls + `0, 4000, 8000, 12000` columns = 8 X-coords `> 6`), this **discards all real column and wall positions** and plots 5 fake grid lines labeled **`3750 | 3750 | 3750 | 3750`** (missing every actual `4000 mm` structural bay!).
     - On `preset_nurbs_vault_pavilion_graph()` (`-650..14650` slab + 5 column lines = 7 X-coords `> 6`), it plots **`3825 mm`** bays instead of the actual **`3150 mm`** cedar colonnade!
  2. **Narrow / short custom size title-block overflow (`sheet.rs:268-286`, `1027-1121`)**:
     `outer_w` uses `.max(128)`, `tb_w` uses `.clamp(140, 252)`, and `draw_w` uses `.max(64)`. Requesting `SheetPreviewOptions { width: 220, height: 180, .. }` (`AlignedDims`: `256×192`, `content_x = 18, content_w = 220`, `inner_x = 31, inner_w = 194`) sets `tb_x = 105, tb_w = 140` → **`tb_x + tb_w = 245 > content_x + content_w (238)`**, painting the title block right outside both archival sheet borders and into the `AlignedDims` outer margin. For `height < 360` (e.g. `512×320`), `draw_sheet_title_block` lacks a vertical clip before `foot_y = y + h - 32`, drawing the `GRAPHIC SCALE` bar and `BIM QUANTITIES` header directly over the `"MR.ARCH V0.2.0"` footer.
  3. **Grid bubble collisions & `ROOFS: 0` on NURBS roofs (`sheet.rs:733-789`, `1079-1091`)**:
     Axes `< 18 px` apart draw overlapping `r = 9 px` bubbles; off-margin skipped axes leave gaps in bubble numbering (`idx + 1`); and `BimElement::NurbsSurface` is omitted from `roofs` in `BIM QUANTITIES`.
- **Minimal Concrete Fix**:
  - Prioritize structural `Column` centers first, falling back to `Wall` centerlines only when `< 2` column axes exist (never polluting structural grids with terrace `Slab` vertices, and subsampling *actual* structural coordinates rather than inventing `(last - first) / 4.0`).
  - Clamp `outer_w`, `inner_w`, and `tb_w` strictly within `dims.content_w` (omitting or collapsing the side title block when `inner_w < 320` and guarding every title-block section against `cy + section_h < foot_y - 8`), number visible bubbles sequentially, stagger bubbles `< 20 px` apart, and count `BimElement::NurbsSurface` under `ROOFS / SHELLS`.

---

### `[P1-RENDER-02]` `EdgeKind::Isocurve` Ignores `normal_a` Back-Face Orientation and Double-Blends Segment Caps (`0.52 -> 0.77` Beaded Knots) Across PNG, SVG, and OpenGL

- **File & Lines**:
  - `crates/mrarch-render/src/raster.rs:1335-1340`, `1463-1536`
  - `crates/mrarch-render/src/svg.rs:426-445`
  - `crates/mrarch-app/src/viewport_gl.rs:459-467`, `731-745`
- **Severity**: **P1 (NURBS `EdgeKind::Isocurve` depth/visibility & translucent alpha compositing)**
- **Reproduction & Proof**:
  1. **Back-face & horizon bleed (`raster.rs:1339`, `viewport_gl.rs:459`)**:
     `mrarch-kernel` populates `edge.normal_a = Some(surface_normal)` on every `EdgeKind::Isocurve`, yet neither `classify_edge_tier` nor `build_gl_line_segments` checks `na.dot(view_dir)`. On zero-thickness (`thickness_mm == 0.0`) concave NURBS canopies viewed from underneath, chordal isocurve segments shortcut *in front* of the curved triangles and render across the back side; on thickened convex vaults, back-facing top-skin isocurves near the grazing silhouette horizon fall within `base_tol = 1.2e-5 + slope * (dist + 1.0)` and bleed onto the rim.
  2. **Compound-alpha beading at polyline vertices (`raster.rs:1503-1535`, `svg.rs:429`, `viewport_gl.rs:733`)**:
     Each curved `Isocurve` is emitted as 16–64 connected segments. `draw_depth_tested_capsule` blends each round-capped segment directly into `color_buf` at `alpha ≈ 0.52`, compounding overlapping start/end caps at every interior vertex (and U/V crossing) to $1 - (1 - 0.52)^2 \approx \mathbf{0.77}$ opacity. Likewise, `svg.rs:429` sets `stroke-opacity="0.52"` on `<g id="isocurves">` (inherited per `<line>` rather than group-isolated `opacity="0.52"`), producing the same `0.77` dark beads at every vector segment joint.
- **Minimal Concrete Fix**:
  - For `EdgeKind::Isocurve` on closed solids (`edge.normal_a == Some(na)` when `edge.normal_b.is_none()`), cull back-facing top-skin isocurves when `na.dot(frame.view_dir_toward_camera(mid)) < -0.05` (once `mrarch-kernel` also emits soffit isocurves with `-n`).
  - In `raster.rs`, accumulate `EdgeTier::Isocurve` coverage into a per-pixel `max_cov` buffer before compositing `palette.isocurve_rgb` once at `max_cov * palette.isocurve_alpha`; in `svg.rs:429`, replace `stroke-opacity="{:.2}"` with group-level `opacity="{:.2}"`.

---

### `[P2-RENDER-03]` `QuadViewportOptions::title` Is Unused, Narrow `render_quad_viewport_png` Badges Spill Past `AlignedDims` Content Bounds, and Live GL `QuadFourView` Lacks Vertical `FrontXZ` / `RightYZ` CPlane Grids

- **File & Lines**:
  - `crates/mrarch-render/src/sheet.rs:33`, `92-218`, `1152-1178`
  - `crates/mrarch-app/src/viewport_gl.rs:403-453`, `647`
- **Severity**: **P2 (4-Viewport rendering polish)**
- **Details & Fix Guidance**:
  1. `QuadViewportOptions.title` (`sheet.rs:33`) is never read in `render_quad_viewport_png_with_dims`; either render an optional compact header/footer strip when `!opts.title.is_empty()` or document its role.
  2. In `draw_viewport_badge` (`sheet.rs:179, 1152`), `"PERSPECTIVE"` (`79 px` wide at `pane.x + 10`) overflows `dims.content_x + dims.content_w` into the right `AlignedDims` paper margin when `opts.width < 180`; clamp badge `max_x` and rect width to `(pane.x + pane.w).saturating_sub(2)`.
  3. While `render_quad_viewport_png` draws vertical `FrontXZ` and `RightYZ` CPlane grids/axes in `Front` and `Right`, live OpenGL `QuadFourView` (`viewport_gl.rs:403-453`) always draws the horizontal `WorldXY` grid (which collapses to a single horizontal line in `Front` and `Right`). Pass `ViewportPane` CPlane orientation into `ViewportFrameData`.

---

### `[P2-APP-04]` 12 of 22 `ActiveTool` Modes Have Shortcut Activation Only Without Interactive Canvas Click/Drag Gestures

- **File & Lines**: `crates/mrarch-app/src/studio.rs:2348-2351`, `2987-3182`
- **Severity**: **P2 (UX scope / interactive tool polish)**
- **Details & Fix Guidance**:
  All 16 SketchUp single-key shortcuts (`Space`, `L`, `R`, `C`, `A`, `P`, `M`, `Q`, `S`, `F`, `T`, `E`, `B`, `O`, `H`, `Z`), `Shift+Z`, arrow axis locks, `Alt+1..4`, `/`/`:`/`Cmd+K`, and `Cmd/Ctrl+4` activate their modes cleanly with zero VCB digit or unit-suffix collisions. Currently, interactive viewport click/drag handlers are wired for 7 modeling modes (`Select`, `Wall`, `Rect`, `Slab`, `Circle`, `Column`, `Eraser`) + 3 camera modes (`Orbit`, `Pan`, `Zoom`), while `Arc`, `PushPull` (canvas click), `Move`, `Rotate`, `Scale`, `Offset`, `TapeMeasure`, `PaintBucket`, `Window`, `Door`, `Roof`, and `Section` fall through to `_ => {}` on canvas click. Adding a brief status hint on click (e.g. `"Select an element and type distance in VCB, or use Cmd bar"`) avoids silent no-ops until interactive gizmos land.
