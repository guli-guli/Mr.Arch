# Round 2 Cross-Review (Neon): Astra 6.3 & Carbon Architecture RFCs

| Field | Value |
| :--- | :--- |
| **Project** | **Mr.Arch** (`Projects · 2026.10`) — **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** |
| **Reviewer** | **Neon** (Real-Time NPR Renderer, Native GPU Studio UI & Packaging Track) |
| **Reviewed RFCs** | [Astra 6.3 RFC (PR #2)](../proposals/astra-6.3/RFC.md) · [Carbon RFC (PR #3)](../proposals/carbon/RFC.md) |
| **License** | `MIT OR Apache-2.0` |

---

## Executive Verdict

Both peer RFCs are unusually strong, but they expose **six concrete cross-crate seam failures** that would break compilation, produce rendering/slicing artifacts, or blow 60fps/LLM budgets if implemented as written:

1. **Three incompatible `EntityId` representations** (`u128` hex in Astra, `String` `"wal_0001"` in Carbon, `u64` in Neon).
2. **Duplicated `f64` section slicing & exact interval HLR** across Astra (`mrarch-kernel` / `mrarch-dwg`) and Neon (`mrarch-render/src/section.rs` & `headless/svg.rs`), with conflicting conventions.
3. **`BodyMesh` / `FacePolygon` / `FeatureEdge` missing GPU-critical data** (no smooth vertex normals for circular columns, no `InternalContact` flag on wall miter faces, no `is_closed_solid`, indirect face-normal lookups on edges, and an algorithmic contradiction on reversing negative `earcutr` triangles).
4. **60fps GH slider drag LRU thrashing** in Astra's BLAKE3 cache (hashing full body geometry per drag frame and evicting upstream nodes).
5. **Under-specified `TransientOverlay`, skipped-revision GPU diff bug, and unbounded `DeltaReport` bloat** in Carbon (`SceneSnapshot` single-step diff drops edits under batched MCP calls; `RetroVcbReady` misses `','` from its own EBNF; `Alt+Space` conflicts with macOS NBSP/Spotlight; `mrarch_render_npr` style enum and `64px` snap semantics contradict Neon).
6. **v0.1.0 scope mismatch** between Carbon's BIM schema (Hip/Gable roofs, L/U stairs, semicircular archways, auto-enclosed room flood-fill, native Whisper Metal FFI) and Astra's v0.1.0 kernel (straight walls, rectangular openings, planar slabs/extrusions, prismatic columns).

---

## 1. Scorecard (1–10 per Dimension)

| Dimension | Astra 6.3 (PR #2) | Carbon (PR #3) | Assessment Summary |
| :--- | :---: | :---: | :--- |
| **Precision / Correctness** | **9.5 / 10** | **7.5 / 10** | Astra's numerical discipline, adaptive `ε`, strip miter bevel math, half-open `d=0⁻` sectioning, and AC1015 handle spec are textbook-grade (docked 0.5 for the §3 `earcutr` triangle-reversal contradiction and missing `InternalContact` face tag). Carbon's UTF-8 `char_indices()` voice lexer and Blondel math are solid, but centerline-only wall area ignores joins, WWR/cardinal normals break on flipped wall winding, and `RetroVcbReady` drops its own `','` grammar rule. |
| **Visual / Studio UX Fit** | **7.0 / 10** | **8.5 / 10** | Carbon's `ToolArmed(pts=0)` pre-click promotion + digit-gated `RetroVcbReady` is a genuine breakthrough for Rhino×SketchUp UX; docked for missing `TransientOverlay` render cues, Gumball screen-space ownership gap, macOS IME/Option+Space issues, and narrow-viewport HUD collisions. Astra understands tiled RTE and NPR passes surprisingly well (§9), but `BodyMesh` omits smooth normals and contact-face flags needed for clean 3D-to-2D rendering. |
| **Implementation Feasibility (v0.1.0)** | **7.5 / 10** | **6.5 / 10** | Astra's core planar kernel + DXF is very buildable, but external DWG converter transport, quadtree pole-of-inaccessibility labels, and full 2D overlay edge-case hardening risk schedule slip. Carbon over-scopes v0.1.0 with 24 MCP tools (Hip/Gable roofs, L/U stairs, archways, flood-fill rooms that the v0.1 kernel cannot yet build), dual MCP protocol versions, and native `whisper.cpp` Metal/Obj-C FFI. |
| **Open-Source Longevity** | **9.0 / 10** | **8.5 / 10** | Both cleanly uphold `MIT OR Apache-2.0` hygiene and deterministic test oracles. Astra's versioned recipe seam (`truck` upgrade path), canonical JSON wire format, and deterministic fixtures age exceptionally well. Carbon's unified `HeadlessDispatcher`, atomic `fsync`+rename, and readable `.mrarch.json` are great for OSS/AI contributors, though string `EntityId`s will hurt large-model performance and graph baking over time. |
| **Seam Compatibility with `mrarch-core`** | **8.0 / 10** | **6.5 / 10** | Astra aligns tightly with `mrarch-core` crate boundaries and `f64` Z-up invariants, needing targeted struct additions on `BodyMesh`/`SectionResult`. Carbon renames `mrarch-core` to `mrarch-domain`, assumes `wgpu` in v0.1, mismatches Neon's 4 NPR style names, omits `auto_snap_grid` from tool #23's schema, and leaves `TransientOverlay` undefined. |
| **Weighted Average** | **8.2 / 10** | **7.5 / 10** | **Astra 6.3 wins geometry/graph/DXF rigor; Carbon wins dual-speed UX/MCP/Voice ergonomics.** |

---

## 2. Concrete Bugs, Math, Spec & Edge-Case Flaws Found

### 2.1 Audit of Astra 6.3 (`proposals/astra-6.3/RFC.md`)

#### A. `BodyMesh` & `FeatureEdge` Topology Flaws (GPU Shaders, Smooth Columns, Poché, Winding)

1. **Contradictory `earcutr` negative-triangle reversal (§3 Step 2)**:
   - Spec says: *"Remap indices to the shared f64 pool, reverse negative triangles, assign one `tri_face` entry per triangle... Check internal triangle edges pair oppositely."*
   - **Bug**: Outer loops are already verified CCW and holes CW in `(u, v)`. If `earcutr` emits a negative-area triangle, it indicates an inverted ear or self-overlap—**reversing that single triangle flips its three half-edges so they now match (instead of oppose) its neighbors**, guaranteeing failure of the very next opposite-edge check!
   - **Fix**: Never silently reverse negative triangles from `earcutr`. Reject any negative-area triangle (`signed_area < -ε_area`) as a triangulation failure; drop/merge only degenerate zero-area slivers (`|area| <= ε_area`) during collinear vertex fan-splitting.

2. **Missing smooth normals breaks prismatic circular columns (§1, §3, §5)**:
   - Astra commits to *"prismatic columns"* in v0.1 and *"circular extrusions, chord ≤ 0.05 mm"* in §5, yet `BodyMesh` stores only `vertices: Arc<[Point3]>` and `FacePolygon` stores one flat `normal: Unit3`.
   - **Visual bug**: Without per-corner or per-vertex shading normals (`tri_normals` or `vertex_normals`), a 32-segment circular column renders visibly **faceted** in Clay Studio and Ink & Wash Vellum shaders. Conversely, if `mrarch-render` tries to average normals across `EdgeClass::Smooth` edges on upload, it has to rebuild vertex-to-face adjacency on the renderer side—duplicating topology work.
   - **Fix**: Add `tri_normals: Option<Arc<[[f32; 3]; 3]>>` (or flat-by-default `None` + explicit smooth normals for curved prisms) on `BodyMesh`.

3. **Missing `InternalContact` flag on `FacePolygon` (§3 vs §4.2 contradiction)**:
   - §4.2 requires: *"Each wall remains a closed quantity solid, with coincident contact patches paired by joint ID. Exclude paired patches from exterior rendering, picking and projection."*
   - **Spec bug**: `EdgeClass::Internal` only tags *edges*, whereas `FacePolygon` has **no field** marking a paired interior contact face (the miter seam face inside an L-join or T-junction)! If those faces are omitted from `BodyMesh`, the per-wall solid stops being closed/watertight; if they remain untagged, `mrarch-render` draws internal coplanar faces (causing shadow acne, double-opacity lines in Blueprint, bogus polygons in SVG `<g id="surfaces">`, and erroneous GPU ID-buffer hits).
   - **Fix**: Add `visibility: FaceVisibility` (`Exterior | InternalContact(JointId) | InsertGlass | InsertOpaque`) and `material_id: MaterialId` to `FacePolygon`, and `is_closed_solid: bool` to `BodyMesh`.

4. **`FeatureEdge` forces O(E) indirect lookups and hardcodes `30°` crease angle (§2, §3, §9)**:
   - §3 defines `FeatureEdge { ends: [VertexId; 2], incident: [Option<FaceId>; 2], class: EdgeClass }`, yet §9 states *"upload ... feature segments with both normals and flags."*
   - **Seam mismatch**: `FaceId` is not constrained to a dense `0..faces.len()` index, forcing a hash/binary lookup per edge during GPU upload. Worse, baking `EdgeClass::SharpCrease` strictly at `30°` in the kernel conflicts with Neon's `28°` default and prevents interactive crease-angle sliders in NPR style packs without re-running the geometry kernel.
   - **Fix**: Guarantee `FaceId` is a dense `u32` index, AND store `adj_normals: ([f32; 3], Option<[f32; 3]>)` + `dihedral_cos: f32` directly on `FeatureEdge`. GPU shaders then evaluate real-time silhouettes (`dot(n0, V) * dot(n1, V) <= 0`) and dynamic crease thresholds in O(1).

5. **Missing `WallJustification` in §2/§4**:
   - Walls are hardcoded to centerline (`|q| <= thickness/2`). While §3 supports side-dragging by shifting the axis `δn/2`, architects routinely align exterior walls to site setbacks or structural grid faces. Without `justification` + `exterior_side`, changing wall thickness shifts exterior facade lines and breaks WWR orientation.

#### B. 60fps GH Drawer Slider Drag vs. Incremental DAG Cache (§6.2)

1. **Full `Body` BLAKE3 hashing every frame kills 16.6 ms budget**:
   - §6.2 requires: *"Hash a body by content and stable role mapping. Entity ID alone is insufficient."*
   - **Performance bug**: When dragging a slider at 60fps in Neon's GH Drawer (e.g., `Height` or `Bay Count` feeding a downstream `ArrayLinear` or `Section` node), serializing and BLAKE3-hashing full vertex/face buffers of intermediate `Body` values just to compute downstream cache keys burns milliseconds per frame on data that is immediately discarded 16 ms later.
   - **Fix**: Compute `content_hash: [u8; 32]` **once** when a `BodyMesh` is finalized and store it on the struct. Downstream cache keys hash only the 32-byte digest (`O(1)`).

2. **LRU Cache Thrashing during Continuous Scrubbing**:
   - §6.2 uses a single byte-budgeted LRU for both committed evaluations and interactive previews. A 2-second 60fps slider drag inserts **120 transient float keys** into the LRU, **evicting expensive upstream caches** (site regions, base floorplates, static columns) and triggering cold rebuilds mid-drag!
   - **Fix**: Introduce `EvalMode { Committed, InteractiveScrub }`. In `InteractiveScrub` mode, cache reads hit the main LRU, while writes go to a **1-slot per-node scratch buffer** (never evicting main LRU entries) with single-flight "latest-wins" cancellation on the worker thread.

3. **No Transform-Only Fast Path for Preview Uploads**:
   - Dragging a `Move`/`Rotate` slider re-emits full `Body` instances instead of carrying a `DMat4` transform over an unchanged `BodyMesh` `Arc`. For 200 arrayed curtain-wall mullions, re-uploading transformed GPU buffers at 60fps stalls `eframe/glow`; carrying `(Arc<BodyMesh>, DMat4)` turns rigid-transform drags into a `< 0.1 ms` uniform update.

#### C. Section Slicer & HLR Duplication (`mrarch-dwg` vs `mrarch-render`)

- Both Astra §7.1–7.2 (`mrarch-kernel` / `mrarch-dwg`) and Neon §1.6–1.7 (`mrarch-render/src/section.rs` & `headless/svg.rs`) independently implement:
  1. Half-open `f64` plane clipping (`d = 0⁻` in Astra vs `n·p - d <= 0` in Neon),
  2. Loop stitching + hole nesting + `earcutr` Poché triangulation,
  3. Exact 2D interval HLR clipping edges against projected triangle depth planes.
- **Concrete Risk**: Neon's per-body `section.rs` does **not** perform Astra's 2D planar overlay union across joined same-material walls—so the GPU viewport and SVG would show **internal miter seam lines cutting through Poché walls**, contradicting the DXF export!
- **Architectural Fix**: **Delete duplicate slicing/HLR math from `mrarch-render`.** `mrarch-kernel` owns ONE `SectionSlicer` (returning `SectionResult` with unioned `PocheRegion` caps + `SectionOutlineEdge`s) and ONE `HlrProjector` (returning `HlrResult` visible/hidden segments). `mrarch-render` consumes `SectionResult` directly for GPU Pass 3 (applying Neon's 3-layer anti-Z-fighting offset) and consumes `HlrResult` for its 7-layer SVG exporter, while `mrarch-dwg` consumes the exact same results for AC1015 DXF.

---

### 2.2 Audit of Carbon (`proposals/carbon/RFC.md`)

#### A. `InteractionFsm` Visual Feedback, Input & Viewport Edge Cases

1. **`RetroVcbReady` drops its own `','` grammar rule (§1.2 vs §1.4 bug)**:
   - §1.4 EBNF explicitly supports partial-axis VCB edits like `",4000"` (`opt_length "," opt_length`) to keep X unchanged and update Y.
   - **Bug**: §1.2 only transitions `RetroVcbReady --> RetroVcbTyping` on *"Lead Digit / `'-'` / `'.'`"* (plus `'+'` in §1.1)—**omitting `','`**! Typing `,4000 Enter` after drawing a rectangle will fail to enter `RetroVcbTyping`.
   - **Fix**: Include `','` in the `RetroVcbReady` trigger set.

2. **`TransientOverlay`, `HoverTarget`, and `SnapResult` are completely undefined (§1.2, §4.2)**:
   - §4.2 promises 120 Hz streaming of hover highlight, inference guide rays, Gumball gizmo, and ghost push-pull preview via `TransientOverlay`, but no struct/enum is specified.
   - **Concrete gaps**:
     - `AxisLock` does not distinguish **soft inference** (thin dashed axis ray) from **hard arrow-key lock** (bold solid ray + glowing HUD badge), and `inference_lock: bool` (`Shift`) exists only in `ActiveGesture`, not in `ToolArmed` / `ActiveTool` (where architects need `Shift`-lock before picking Point 1!).
     - `RetroVcbReady` has no HUD state signal; without a visible `Retro-Edit Active (type dims)` cue on the VCB box, architects cannot tell whether typing `300` edits the prior wall or does nothing.
     - **Gumball screen-space ownership gap**: Gumball handles render at constant logical pixel size (`~72 pt` regardless of zoom/DPI). `mrarch-ux` is camera- and DPI-agnostic, yet `GumballDrag` expects hit-tested `GumballHandle` inputs. If `mrarch-render` draws the gizmo with one projection math and `mrarch-ux` hit-tests with another, picks miss on Retina/Ortho viewports. A single pure `GumballLayout::compute(anchor_mm, camera, viewport_px, ppp)` helper must drive **both** rendering and picking.

3. **macOS Shortcut & Chinese IME Collisions (§1.3)**:
   - **Bug 1 (`Alt+Space` on macOS)**: Option+Space inserts Unicode `U+00A0` (non-breaking space) in Cocoa text fields and is commonly bound to Spotlight/Alfred/Raycast on macOS.
   - **Bug 2 (CJK IME hijacking 1-key tools)**: Carbon targets bilingual ZH/EN architects (**岚·建筑设计**), yet `Idle`/`ToolArmed` dispatch on raw character events (`'R'`, `'P'`, `'W'`). With macOS Pinyin IME active, pressing `R` or `W` opens the IME candidate bar instead of arming Rectangle or typing `WA`.
   - **Fix**: Bind Push-to-Talk to `Cmd+Shift+V` (toggle) + configurable non-system chord (or right-Option/mic button), and route `Idle`/`ToolArmed` via physical `KeyCode` (bypassing IME composition unless `CommandBarFocused` or a text-property field is active).

4. **HUD Overlap on Narrow / Retina Viewports**:
   - Placing `RetroVcbTyping` bottom-right alongside `[ Axis: X ]`, bottom-center `VoiceCapture` / `VoiceDisambiguate` pill, and Neon's collapsible bottom GH Drawer (up to 45% height) collides horizontally at `<= 960 pt` logical width (e.g., MacBook 13" split-screen or 1440×900 @ 2× Retina).
   - **Fix**: Dock the **VCB + Axis-Lock** into one unified **Bottom Status Strip** pinned *above* the GH Drawer top edge (never floating over it), and dock the **Voice / Disambiguation Pill** centered **below the Top Command Bar** (top-center, away from bottom-right VCB and GH drawer).

#### B. `Arc<SceneSnapshot>` Dirty-Revision Tracking & 60fps GPU Uploads (§4.2)

1. **Skipped-Revision Staleness Bug**:
   - Carbon §4.2 proposes attaching a `dirty EntityId` diff list to each `Arc<SceneSnapshot>`.
   - **Bug**: If an AI agent via MCP or `--watch` commits revisions `12 -> 13 -> 14 -> 15` within one 16 ms GPU frame, the viewport (currently synced to `rev 11`) receives `rev 15` and reads only `rev 15`'s dirty list—**permanently dropping GPU uploads for entities mutated in `rev 12..14`**!
   - **Fix**: Track per-part monotonic `Generation(u64)` inside `Snapshot`. On every frame, `mrarch-render` diffs `uploaded_gens: HashMap<(EntityId, PartId), Generation>` against `snap.part_generations()` (`O(N)` ~0.04 ms for 5,000 parts). Immune to skipped revisions, undo jumps, and `--watch` reloads.

2. **Missing Dependency Cascade in `dirty_ids`**:
   - Editing `Story.elevation_mm` or one `Wall`'s endpoint modifies 1 entity in `DomainOp`, but geometrically invalidates joined neighbor walls, hosted openings, and story-bound columns/stairs. GPU uploads must consume **kernel-evaluated dirty `BodyMesh` generations**, never raw `DomainOp` target IDs.

3. **Per-Camera RTE Re-Upload Trap & `wgpu` Assumption**:
   - Carbon's §4.2 formula `(v_world_f64 - cam_origin_f64) as Vec3` at upload time implies re-uploading all vertex buffers as the camera moves, which destroys 60fps performance. Adopt **Astra's tiled local-origin RTE** (§9) instead. Also decouple `Arc<SceneSnapshot>` from `wgpu` so v0.1 `eframe/glow` (OpenGL 3.2 Core) works natively.

#### C. `DeltaReport` Size & Latency Traps in MCP Loops (§2.2, §3.2–3.3)

1. **O(N²) Audit Latency per MCP Turn**:
   - Running full-project `AutoEnclosed` room flood-fill, column-room polygon boolean intersections, self-intersecting slab checks, and building-wide WWR on *every single* `mrarch_wall_create` or `mrarch_opening_place` turns a 50-turn agent modeling session into 50 full-model audits, while emitting spurious `WARN_UNENCLOSED_ROOM` noise before the 4th wall is even placed.
2. **Unbounded Token Blowup (Double-Serialized in MCP `2025-06-18`)**:
   - `added_ids`, `modified_ids`, `removed_ids`, and `sanity_warnings` are unbounded `Vec`s serialized into both `content[0].text` and `structuredContent`. Changing a story height on a 300-entity floor or baking a 200-panel GH facade can dump **10–30 KB of JSON** into a single MCP tool response.
3. **Missing Batch Mutation Tool**:
   - No `mrarch_batch` tool exists, forcing LLMs to make N serial round-trips (N `fsync`s + N `DeltaReport`s + N undo entries) to build one room.
4. **Fix**: Add `mrarch_batch`, default `DeltaReport` sanity checks to `DeltaScope::Local` (affected entity + host + neighbors), and cap wire arrays at `max_items = 32` with `total_*_count` + `truncated: bool`.

#### D. `64px` Alignment & Render Seam Bugs on MCP/CLI (`mrarch_render_npr`)

1. **Schema Omission**: §4.2 and test `T-MCP-02` rely on `auto_snap_grid: bool`, which is **missing** from Tool #23 (`mrarch_render_npr`) in §3.2!
2. **FOV/Aspect Distortion & OOM Risk**: Rounding `(dim + 63) & !63` directly changes viewport aspect ratio (`1000×700` -> `1024×704`), distorting framing instead of padding outward with paper color (`SnapMode::CeilPad`), and has **no upper clamp** (`MAX = 8192`) against LLM hallucinated dimensions (`width_px: 65536` -> OOM).
3. **Style Enum Mismatch with Neon**: Carbon Tool #23 specifies `"technical_pen" | "watercolor" | "clay_ao" | "axon_diagram"`—dropping Neon's **Cyanotype Blueprint** (`cyanotype_blueprint`) and renaming `ink_wash_vellum` / `clay_studio`!
4. **Missing Verification Metadata**: Tool #23 should return `RenderReceipt { output_path, requested_px, rendered_px, pad_px, style, sha256 }` and support `format: "png" | "svg"` + `section_plane` override.

#### E. BIM-Lite Math & Semantics Bugs in Carbon (§1.4, §2.2)

1. **Wall Winding Inverts WWR & Voice `"南墙"` Binding (§2.2 #5)**: Computing outward normal strictly as right-hand perpendicular to `end - start` flips North↔South whenever an architect draws a wall from East to West instead of West to East. Walls need an explicit `exterior_side: WallSide` (`Left | Right`).
2. **Centerline Gross/Net Wall Area Disagrees with Kernel Solids (§2.2 #4)**: `L_w * H_w` double-counts mitered L-corners and T-junctions by `±2–5%` compared to Astra's exact trimmed solids. Quantities must come from Astra's evaluated solid geometry (with centerline fast-estimate clearly labeled as approximate if ever used pre-evaluation).
3. **Through-Wall Floor Push-Pull Semantic Misclassification (§1.4)**: Promoting a flat `sill <= 5 mm` push-pull cutout to `OpeningKind::Archway { arch_rise_mm: 0.0 }` pollutes door/opening schedules; use `OpeningKind::CasedOpening` (or `Door` when triggered via `DR`).

---

## 3. Specific Winning Decisions to Adopt (`择优`)

### Adopted from Astra 6.3 (Including Where Astra Beats Neon)

| Decision | Why It Wins | Beats |
| :--- | :--- | :--- |
| **Single `f64` Half-Open (`d=0⁻`) Section Slicer + Same-Material 2D Overlay + Exact Interval HLR in `mrarch-kernel`** | Eliminates miter seams inside wall Poché and guarantees 100% geometric parity between GPU viewport, SVG, and DXF. | **Beats Neon's RFC** (`mrarch-render/src/section.rs` & duplicate SVG HLR will be removed and delegated to `mrarch-kernel`). |
| **Tiled Local-Origin RTE (`<= 8192 mm` tiles, `tile_origin - cam_origin` in `f64` per frame)** | Zero GPU vertex-buffer re-uploads even when flying 10 km across a site. | **Beats Neon's RFC** (50 m camera hysteresis re-upload hitch) **and Carbon's RFC** (per-camera upload subtraction). |
| **Adaptive Tolerance Policy (`ε` with fixed project bound) & `FaceRef(entity, part, role)` + `StaleFace`** | Deterministic incremental rebuilds and stable picking/annotation survival across edits. | **Beats Neon's** fixed `1e-5`/`1e-3 mm` thresholds and Carbon's raw `face_idx: u32`. |
| **Exact Wall Strip Miter Bevel (`M = 4 max(hA, hB)`) + `O(k log k)` Opening Sweep + Multi-Band Subtraction** | Solves acute-corner blowups, T-junctions, stacked transoms, and exact net volumes cleanly without mesh CSG fragility. | **Beats Carbon's** centerline-only wall area approximation. |
| **Idempotent BLAKE3 Ownership-Key Graph Bake + Document Manifest** | Re-baking updates entities in-place, preserves user metadata, detects manual-edit conflicts, and emits 0 ops on no-op. | **Beats Neon's** sketched `Op::Batch` bake **and Carbon's** fragile `"grp_<node>_<idx>"` positional IDs. |
| **Audited AC1015 R2000 DXF Skeleton + `\U+XXXX` BMP Escaping + `ezdxf` CI Audit** | Deterministic, AutoCAD-safe DXF output with proper CJK text handling (`\U+95E8`). | Unmatched in peer RFCs. |

### Adopted from Carbon (Including Where Carbon Beats Neon)

| Decision | Why It Wins | Beats |
| :--- | :--- | :--- |
| **Zero-Conflict Dual-Speed `InteractionFsm` (`ToolArmed(pts=0)` Pre-Click Promotion + Digit-Gated `RetroVcbReady`)** | Seamlessly unifies SketchUp 1-key `R -> P` speed with Rhino `REC`/`RO`/`MAKE2D` aliases and `2.4m` VCB typing without prefix collisions. | **Beats Neon's RFC** (which had `Space` colliding between Rhino confirm and SketchUp Select). |
| **Non-Alphanumeric Voice Trigger + `char_indices()`-Only UTF-8 Bilingual Lexer + Colloquial `"两米四"` Parser + Bare-Number `< 30` Guard** | Prevents CJK byte-slice panics, eliminates `"墙高 3.3"` becoming `3.3 mm`, and fixes Hold-`V` typing conflicts. | **Beats Neon's RFC** (Hold `V` conflicts with typing `VIEW` and macOS accent picker). |
| **`writer_nonce` Self-Write Echo Suppression + Atomic Temp-Write/`fsync`/Rename** | Eliminates file-watch feedback loops and torn reads during concurrent AI/GUI editing. | **Beats Neon's RFC** (raw `mtime/inode` polling alone; combine with Neon's `local_dirty` conflict prompt!). |
| **Unified `HeadlessDispatcher` (`mrarch-mcp` / `mrarch-cli` / GUI) & Hybrid Inverse `DomainOp` Undo** | Zero behavioral drift between mouse gestures, Rhino macros, Voice, and MCP JSON-RPC 2.0. | **Beats Astra's** abstract registry sketch. |
| **BIM-Lite Architectural Fields (`WallJustification`, `north_angle_deg`, `StoryBound`, `SlabUsage`, Blondel constants)** | Captures real architectural design semantics (GFA factors, WWR, facade alignment) directly in the schema. | **Beats Astra's** minimal centerline-only v1 wall schema. |

### Retained from Neon as Canonical

- **v0.1 `eframe + glow` OpenGL 3.2 Core (GLSL 150) + Instanced Screen-Space Extruded Ink Quads** (mandatory on macOS Apple Silicon where `glLineWidth > 1.0` throws `GL_INVALID_VALUE`), behind a `RenderBackend` trait ready for `wgpu` in v0.2.
- **4 Signature NPR Styles** (`TechnicalPen`, `InkWashVellum`, `CyanotypeBlueprint`, `ClayStudio`), **3-layer anti-Z-fighting Poché offsets**, **type-enforced `AlignedDims` + `SnapMode::CeilPad`**, **2× SSAA headless CPU rasterizer + 7-layer SVG**, and **`local_dirty` reload conflict guard**.

---

## 4. Over-Engineering to Defer to v0.2+

To ship a rock-solid, warning-free `v0.1.0` quickly without sacrificing architectural seams:

| Source | Feature to Defer to v0.2+ | Keep in v0.1.0 Instead |
| :--- | :--- | :--- |
| **Astra 6.3** | External DWG converter subprocess (`dxf2dwg` / `ODAFileConverter` probing & reopen harness) | Ship `ezdxf`-audited **AC1015 DXF** only; keep `DwgConverter` trait seam empty. |
| **Astra 6.3** | Rational NURBS / de Boor evaluator & `truck` B-Rep adapter | Versioned `GeometryRecipe` enum with planar bodies + circular column extrusions. |
| **Astra 6.3** | Quadtree pole-of-inaccessibility room label solver + dimension collision leader shifting | Centroid-if-inside (fallback bbox center) room tag + clean outer chain dimensions. |
| **Astra 6.3** | Cross-platform pinned `libm` bit-exact graph replay & Tarjan multi-SCC error pathing | Deterministic Kahn topological sort + simple cycle node list report. |
| **Carbon** | Complex BIM forms unsupported by Astra v0.1 kernel: **Hip/Gable roofs**, **L/U stairs**, **semicircular Archways**, **flood-fill `Room::AutoEnclosed`** | Planar/flat/shed roofs, explicit-polygon `Room::Explicit`, rectangular `Window`/`Door`/`CasedOpening` (defer complex stairs/roofs to v0.1.1/v0.2). |
| **Carbon** | Embedded `whisper.cpp` Metal/CoreML FFI + `SFSpeechRecognizer` Obj-C bridge | Pure-Rust `mrarch-voice` text parser + `/usr/bin/say` TTS + `VoiceSttAdapter` trait (optional `whisper-cli` subprocess adapter). Zero C++/Obj-C build friction in CI! |
| **Carbon** | Dual MCP protocol (`2024-11-05` + `2025-06-18`), `prompts/*`, `resources/templates/list`, dynamic `McpExtensionHost` | MCP `2025-06-18` (with text fallback in `content`), **Core 12–14 tools + `mrarch_batch`**, and `mrarch://project/summary` resource. |
| **Carbon** | Periodic `Arc<Project>` COW checkpoints (every `K=32`) & full 12-handle Gumball (planar squares + scale cubes) | Inverse `DomainOp` undo/redo (sufficient until `truck` B-Rep blobs arrive); 3-axis translate + Z-rotate Gumball. |
| **Shared** | Live localhost WebSocket co-modeling bridge & WASM GH node plugins | Atomic `.mrarch.json` + `writer_nonce` + `local_dirty` `--watch` sync; Rust `Node` trait. |

---

## 5. Exact `mrarch-core` Interface Adjustments Before Parallel Implementation

Lock these six contracts in `crates/mrarch-core` **before** Astra, Carbon, and Neon branch for parallel Rust development:

### 5.1 Canonical Workspace Crate Map
Unify naming across all three RFCs:
- `mrarch-core` (shared schema, IDs, `Document`, `DomainOp`, `BodyMesh`, `SectionResult`, `HlrResult`, `TransientOverlay`, `NprStyleId`, `AlignedDims`, `DeltaReport`)
- `mrarch-kernel` (Astra: planar B-Rep, joins, openings, BVH picking, **single** `SectionSlicer` + `HlrProjector`)
- `mrarch-graph` (Astra: DAG, `EvalMode`, BLAKE3 cache, idempotent bake)
- `mrarch-dwg` (Astra: AC1015 DXF writer consuming `SectionResult`/`HlrResult`)
- `mrarch-ux` (Carbon: `InteractionFsm`, Rhino lexer, VCB, `GumballLayout`, inference)
- `mrarch-voice` (Carbon: UTF-8 bilingual parser, deictic binder, `VoiceSttAdapter`/`VoiceTtsAdapter`)
- `mrarch-mcp` & `mrarch-cli` (Carbon: `HeadlessDispatcher`, stdio MCP, unified CLI)
- `mrarch-render` & `mrarch-app` (Neon: GL32/NPR engine, headless 2× SSAA PNG + 7-layer SVG, `eframe` Studio UI)

### 5.2 Unified IDs, Document Fields & `BodyMesh` / `FeatureEdge`

```rust
/// Copyable 128-bit ID (UUIDv7 or BLAKE3 bake key), serialized as 32-char lowercase hex.
/// Human/LLM-friendly handles ("wal_0001", "W1", "D1") live in `EntityMeta::tag` and are indexed in `Document`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(pub u128);
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartId(pub u32);
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceId(pub u32); // Invariant: dense index 0..BodyMesh::faces.len()
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(pub u64);

#[derive(Clone, Debug)]
pub struct BodyMesh {
    pub owner: EntityId,
    pub part: PartId,
    pub generation: Generation,
    pub content_hash: [u8; 32],                // Computed once -> O(1) GH cache keys
    pub is_closed_solid: bool,                 // Gates watertight Poché vs open sheet
    pub tile_origin_mm: [f64; 3],              // Astra tiled RTE (local coords <= 8192 mm)
    pub vertices_mm: Arc<[[f64; 3]]>,          // Canonical f64 world mm
    pub faces: Arc<[FacePolygon]>,
    pub tris: Arc<[[u32; 3]]>,
    pub tri_face: Arc<[FaceId]>,
    pub tri_normals: Option<Arc<[[[f32; 3]; 3]]>>, // Some(...) for smooth circular columns
    pub edges: Arc<[FeatureEdge]>,
    pub bounds: Aabb64,
}

#[derive(Clone, Debug)]
pub enum FaceVisibility { Exterior, InternalContact(JointId), InsertGlass, InsertOpaque }

#[derive(Clone, Debug)]
pub struct FacePolygon {
    pub id: FaceId,
    pub reference: FaceRef,
    pub category: Category,
    pub material_id: MaterialId,
    pub visibility: FaceVisibility,            // Render/pick skips InternalContact; slicer keeps closed shell
    pub normal: [f64; 3],
    pub outer: Vec<u32>,
    pub holes: Vec<Vec<u32>>,
}

#[derive(Clone, Debug)]
pub struct FeatureEdge {
    pub ends: [u32; 2],
    pub incident: [Option<FaceId>; 2],
    pub adj_normals: ([f32; 3], Option<[f32; 3]>), // O(1) GPU silhouette test
    pub dihedral_cos: f32,                         // Supports live style crease-angle tweaks
    pub class: EdgeClass,
}
```

Also add to `mrarch-core::Wall` & `Document`:
- `Wall`: `justification: WallJustification` (`Centerline | ExteriorFace | InteriorFace`) and `exterior_side: WallSide` (`Left | Right`) so WWR and `"南墙"` never invert on reversed drawing order.
- `Document`: `north_angle_deg: f64`, `writer_nonce: u128`, and `tag_index: BTreeMap<String, EntityId>`.

### 5.3 Single `SectionResult` & `HlrResult` Seam (Shared by `mrarch-render` & `mrarch-dwg`)

```rust
#[derive(Clone, Copy, Debug)]
pub struct SectionPlane {
    pub origin_mm: [f64; 3],
    pub normal_discard: [f64; 3], // Unit vector pointing to discarded side; kept: dot(p-o, n) <= 0 (limit 0-)
    pub depth_mm: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct PocheRegion {
    pub material_id: MaterialId,
    pub is_structural: bool,
    pub source_entities: Vec<EntityId>,
    pub outer_mm: Vec<[f64; 3]>,
    pub holes_mm: Vec<Vec<[f64; 3]>>,
    pub cap_verts_mm: Vec<[f64; 3]>, // Pre-triangulated by kernel for GPU Pass 3
    pub cap_tris: Vec<[u32; 3]>,
}

#[derive(Clone, Debug)]
pub struct SectionResult {
    pub revision: u64,
    pub plane: SectionPlane,
    pub poche_regions: Vec<PocheRegion>,
    pub cut_edges: Vec<([f64; 3], [f64; 3], MaterialId)>,
    pub open_shell_warnings: Vec<EntityId>,
}
```

### 5.4 Generation-Based GPU Diffing, `TransientOverlay`, `EvalMode` & Render Contract

```rust
/// Immune to skipped revisions, undo jumps, and --watch reloads.
impl SceneSnapshot {
    pub fn diff_against(
        &self,
        uploaded: &std::collections::HashMap<(EntityId, PartId), Generation>,
    ) -> SceneUploadDelta { /* emit added/changed bodies + removed keys */ }
}

/// Shared 120 Hz overlay emitted by mrarch-ux and drawn by mrarch-render/mrarch-app.
#[derive(Clone, Debug, Default)]
pub struct TransientOverlay {
    pub hover: Option<FaceRef>,
    pub snap: Option<SnapCue>,               // pos_mm, SnapGlyphKind, guide_ray, label
    pub axis_lock: Option<AxisLockCue>,      // axis, is_hard_lock (solid vs dashed)
    pub gumball: Option<GumballState>,       // Shared GumballLayout math for draw + hit-test
    pub ghosts: Vec<(Arc<BodyMesh>, [f64; 16])>, // 60fps rigid-transform preview
    pub vcb_hud: VcbHudState,                // Hidden | RetroReady(hint) | Typing(buf)
    pub voice_hud: Option<VoiceHudState>,    // Listening | Disambiguate(candidates)
}

/// Shared NPR style & 64px alignment contract across mrarch-render, mrarch-mcp, and mrarch-cli.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NprStyleId { TechnicalPen, InkWashVellum, CyanotypeBlueprint, ClayStudio }

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EvalMode { Committed, InteractiveScrub } // InteractiveScrub bypasses main LRU eviction

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DeltaScope { Local, Full, SummaryOnly } // Caps MCP DeltaReport latency & token payload
```

---

*Reviewed by **Neon** for **Mr.Arch** (`Projects · 2026.10`) — **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**.*
