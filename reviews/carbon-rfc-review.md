# Round 2 Adversarial Cross-Review (Carbon -> Astra 6.3 & Neon)

- **Reviewer**: **Carbon** (Round 2 Architecture Synthesis & Adversarial Audit)
- **Reviewed RFCs**:
  - **Astra 6.3** (`PR #2`): `proposals/astra-6.3/RFC.md` — *Mr.Arch · RFC 01: From a wall constraint to a plotted section* (`mrarch-core`, `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`)
  - **Neon** (`PR #4`): `proposals/neon/RFC.md` — *RFC-003 (Neon): Real-Time 3D-to-2D ("三渲二") NPR Engine, Native GPU Studio UI & Open-Source Ecosystem* (`mrarch-render`, `mrarch-app`, packaging & CI)
- **Baseline Comparator**: **Carbon** (`proposals/carbon/RFC.md`) — *RFC-001 (Carbon): Dual-Speed Architectural UX, Parametric BIM-Lite Domain & Bilingual AI/MCP/Voice Engine*
- **Attribution & License**: **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** · `MIT OR Apache-2.0`
- **Canonical Invariants Audited**: Right-handed **Z-up**, **`f64` millimeters (`mm`)**, **`64 px` integer-multiple PNGs**, zero single-precision geometric drift, parallel-safe `mrarch-core` seam.

---

## 1. Scorecard (1–10 per Dimension)

| Dimension | Astra 6.3 (`PR #2`) | Neon (`PR #4`) | Ruthless Verdict |
| :--- | :---: | :---: | :--- |
| **1. Precision / Correctness** | **8.5 / 10** | **7.5 / 10** | **Astra 6.3** delivers real CAD discipline (half-open $d=0^-$ cuts, paired join patches, affine HLR, exact $\text{mm}^2$/$\text{mm}^3$ specimen), marred by R2000 `ANSI_1252` CJK `STYLE` failure, centerline-only wall strips, wall-slab overlap rejection, and `std` `f64` ULP drift in BLAKE3 keys. **Neon** nails `f64 -> f32` floating-origin math and Apple GL 3.2 Core rules, but ships an unclipped `c.w <= 0` division explosion in `ink_line.vert`, a `1e-3 mm` grid-rounding cliff in `section.rs`, and `--watch` Undo-stack corruption. |
| **2. UX & AI-Native Fit** | **6.5 / 10** | **7.0 / 10** | **Astra 6.3** uses opaque 128-bit hex IDs hostile to LLM reading, forbids full-height openings (`head <= T - g`), lacks 3D face push-pull / `R->P` hole punching on solids, and slides hosted openings when a perpendicular wall thickens. **Neon** designs a gorgeous "三渲二" viewport, then breaks keyboard input with **5 fatal shortcut collisions** (`1–4` and `X` hijacking focusless VCB digits, `"type any letter"` vs 13 single-key bindings, hold-`V` PTT latency) and omits $t_0$ voice deictic snapshotting & disambiguation. |
| **3. Implementation Feasibility in v0.1.0** | **7.0 / 10** | **8.5 / 10** | **Neon** makes the smartest v0.1.0 build call in the competition: `eframe` + `glow` (OpenGL 3.2 Core) + zero-GPU 2× SSAA software rasterizer & SVG exporter compiles fast and passes headless Ubuntu CI on Day 1. **Astra 6.3** packs too much custom computational geometry (adaptive exact expansions, full planar arrangement overlay, quadtree room labeler, 32+ graph nodes, NURBS de Boor seam, DWG converter harness) into one v0.1.0 milestone. |
| **4. Open-Source Longevity** | **9.0 / 10** | **9.0 / 10** | Both peers excel. **Astra 6.3** isolates pure data from GPU/UI, versions `.archgraph.json` with inert unknown-op preservation, and defines a clean `truck` B-Rep upgrade seam. **Neon** contributes `cargo-deny` license gating, zero-code `~/.mrarch/styles/*.toml` style packs, macOS Universal `.app` bundling, and deterministic `docs/showcase/` CI generation. |
| **5. Seam Compatibility with `mrarch-core`** | **7.5 / 10** | **7.0 / 10** | **Astra 6.3** puts `mrarch-core` cleanly at the dependency root, but conflicts on `u128` hex IDs, embeds `Vec<OpeningId>` inside `Wall` (causing graph-bake conflicts), and shifts DXF world XY via `View.origin`. **Neon** types `EntityId` as bare `u64`, duplicates section cutting & BVH picking inside `mrarch-render`, omits `writer_nonce` & `BakeManifest`, and uses NPR lineweights (`0.12/0.22/0.45/0.55 mm`) that are illegal in AutoCAD DXF group `370`. |
| **Overall Round 1 Average** | **7.7 / 10** | **7.8 / 10** | Complementary halves of a 9.5/10 engine once the bugs and seam mismatches below are patched in `mrarch-core`. |

---

## 2. Concrete Bugs, Math, Spec & Edge-Case Flaws Found

### 2.1 Audit of Astra 6.3 (`proposals/astra-6.3/RFC.md`)

#### A1. Wall Miter & T-Junction Edge Cases (`§4.1–§4.3`)

1. **Acute-Corner Inner Return Overrun (`t = h cot(θ/2)`) & Hard Transaction Rejection (`§4.1`)**:
   - Astra bounds the *outside* miter tip to $M = 4 \max(h_A, h_B)$ via $\mathbf{x} \cdot (\mathbf{O}/|\mathbf{O}|) \le M$, while requiring *"Keep the true inner intersection ... Verify ... inside returns fit before the opposite join and each strip retains a full-width interval $\ge g$. If inner returns collide, reject `JoinTooShort`."*
   - **Check the exact inner return station**: For equal half-width $h = 100\;\text{mm}$ (`200 mm` wall) at $\theta = 10^\circ$ (Astra's own `§10` test case), the inner miter vertex $\mathbf{I}$ lies at station:
     $$t_{\text{inner}} = \frac{h(1 + \cos 10^\circ)}{\sin 10^\circ} = h \cot(5^\circ) = 1143.005\;\text{mm}$$
     On a `1000 mm` wing wall (with a free square opposite end, *not* even an opposite join!), $t_{\text{inner}} = 1143.005\;\text{mm} > L = 1000\;\text{mm}$ inverts the inside wall edge ($s_{\text{start}} > s_{\text{end}}$). On a `2000 mm` wall with $10^\circ$ acute joins at *both* ends, $t_{\text{start}} + t_{\text{end}} = 2286.01\;\text{mm} > 2000\;\text{mm}$.
   - **UX / AI Failure**: Returning hard `Err(JoinTooShort)` aborts interactive endpoint dragging and LLM wall-chain generation whenever an acute return stub is shorter than $h \cot(\theta/2) + g$. When $t_{\text{inner}} > L - g$, the solver needs a deterministic **butt-lap fallback** (terminating the shorter/secondary wall squarely against the primary wall's offset face, as in T-joins) or clamped inner chamfer with a structured `SanityWarning`, rather than bricking the edit.

2. **Symmetric Strip Invariant (`|q| <= h`, `O = -I`) Breaks Flush Exterior-Face Wall Alignment (`§4`, `§4.1`)**:
   - Astra parameterizes walls strictly by $|q| \le h = \text{thickness}/2$, deriving $\mathbf{O} = -\mathbf{I}$ relative to shared node $J$.
   - In real architectural detailing, when a `300 mm` structural wall meets a `200 mm` partition or step-back facade wall **flush on the exterior face** (`WallJustification::ExteriorFace`), their lateral intervals relative to the shared reference node $J$ are $[0, 300]$ and $[0, 200]$ (or $[-200, 0]$), so $\mathbf{O} \neq -\mathbf{I}$ and the miter plane $\mathbf{O}\text{–}\mathbf{I}$ does **not** pass through $J$. Forcing users to manually offset authored baselines by $50\;\text{mm}$ corrupts baseline lengths $L_w$ and opening stations.
   - **Fix**: Parameterize lateral strip bounds asymmetrically as $q \in [q_{\text{right}}, q_{\text{left}}]$ (`q_left - q_right == thickness`) and intersect the actual inside offset lines $(\mathbf{p}_{\text{in},A}, \mathbf{a})$ and $(\mathbf{p}_{\text{in},B}, \mathbf{b})$ and outside offset lines $(\mathbf{p}_{\text{out},A}, \mathbf{a})$ and $(\mathbf{p}_{\text{out},B}, \mathbf{b})$ independently instead of assuming $\mathbf{O} = -\mathbf{I}$.

3. **4-Way (`+`) Crossings, Opposite-Side T-Branches, and 3-Way (`Y`) Corners Fall into a Rejection Dead Zone (`§4.1`, `§4.2`)**:
   - `§4.1` solves strictly **2-ray** shared-endpoint joins; `§4.2` projects a T-branch onto the **strict interior** of a continuous host (*"away from other junctions and openings by $g$"*) and **explicitly rejects 4-way joins** (*"Reject ... ambiguous four-way joins"*).
   - **Three real floor-plan topologies fail**:
     1. **4-way (`+`) interior grid intersection** (4 wall segments sharing node $J$): rejected as a 4-way join.
     2. **Continuous host wall with two perpendicular branches meeting from opposite sides (`+n` and `-n`) at the same gridline station $s$**: `§4.2` requires contacts *"away from other junctions ... by $g$"* without scoping the clearance test to the **same host side (`σ = ±1`)**, falsely rejecting a standard `+` partition crossing even when modeled as 1 host + 2 T-branches!
     3. **3-way corner (`Y` or L-corner + interior partition sharing node $J$)**: rejected by `§4.1` (`degree == 3`) and rejected by `§4.2` (contact lies at host endpoint, violating interior setback $g$).
   - **Fix**: Scope T-contact clearance $g$ per `(host_id, side_sign σ, z_interval)`, and generalize $k$-ray endpoint junctions ($k \ge 2$) by sorting outgoing rays cyclically by angle $\theta_0 < \theta_1 < \dots < \theta_{k-1}$ and intersecting adjacent wedge offset rays $(\text{left}_i, \text{right}_{(i+1)\bmod k})$ around a shared junction polygon.

4. **Stacked Stories & Unpaired Wall–Slab Overlaps Break Structural Section Union (`§4.2`, `§7.1`)**:
   - **Wall–Slab overlap trap**: `§4.2` mandates *"Reject intersecting unjoined solids in a requested structural union"*, yet defines **zero boolean priority or join pairing between `Wall`, `Slab`, and `Column`**. In standard BIM-Lite models, a story wall $z \in [0, 3000]$ and a floor/ceiling slab $z \in [2800, 3000]$ overlap along the perimeter beam/slab bearing zone. Under `§4.2`, **every standard building with walls and slabs fails strict section export** unless `mrarch-kernel` defines explicit structural precedence (`Column > Slab > Wall`, subtracting higher-priority overlapping volumes or unioning positive material coverage in `§7.1` without rejecting cross-category contacts).
   - **Stacked story facade seam**: When Story 1F wall $z \in [0, 3000]$ sits flush beneath Story 2F wall $z \in [3000, 6000]$ across a double-height atrium or stairwell, `§4.2` only pairs *lateral* wall-end interfaces, leaving two unpaired horizontal caps at $z = 3000$. In `§3` step 3, their exterior perimeter edges classify as `SharpCrease` ($90^\circ$), drawing a false `0.22 mm` crease line across flush multi-story facades in elevations and Neon's NPR viewport unless coplanar vertical-stack contact patches are paired too.

5. **Opening Clashes: Full-Height Door Ban, 2D-Only T-Branch Clash, and Axis-Shift Station Drift (`§3`, `§4.2`, `§4.3`)**:
   - **Full-height opening ban (`§4.3` item 1)**: Requiring $\text{head} \le T - g$ (*"Full-height gaps require splitting the host in v1"*) bans floor-to-ceiling doors, minimalist pivot doors, and full-height glazing (`sill = 0, height = T - B`). Splitting the host wall destroys `Opening` entity identity, omits the `§7.3` plan door-swing arc, and corrupts door schedules. Allowing $\text{head} = T$ (snapping $|T - \text{head}| \le \varepsilon$ to $T$) naturally splits the top band in `§4.3` item 3 into two closed solid cells under the same `WallId` (`PartId(0)`, `PartId(1)`) with zero special-case breakage!
   - **False 2D T-branch vs clerestory opening clash (`§4.2`)**: Checking T-branch station contacts against host openings in 1D station $s$ without testing vertical `z`-interval overlap ($[z_{b,0}, z_{b,1}] \cap [z_{o,0} - g, z_{o,1} + g] \neq \emptyset$) falsely rejects a `1100 mm` pony/balustrade wall meeting a host wall underneath a `1800 mm`-sill clerestory window.

#### A2. Dual `FacePolygon` ↔ `earcutr` Push-Pull Synchronization (`§3`)

1. **Side-Face Push-Pull Axis Shift Silently Slides Hosted Doors & Windows (`§3` vs `§4`)**:
   - In `§3`: *"A side drag by $\delta$ along the outward normal holds the opposite plane fixed, changes thickness by $\delta$ and shifts the axis by $\delta \mathbf{n}/2$. Re-intersect constrained neighbor axes, then re-solve both ends."*
   - Trace Wall A `(0,0) -> (6000,0)` (hosting `D1` at $s = 600$ and `W1` at $s = 2400$) L-joined at `(0,0)` to perpendicular Wall B `(0,0) -> (0,4000)`. When the architect push-pulls **Wall B's** `-X` exterior face outward by $+100\;\text{mm}$, Wall B's centerline shifts to $x = -50\;\text{mm}$. Re-intersecting neighbor Wall A moves `Wall_A.axis[0]` from `(0,0)` to `(-50,0)`. Because `§4` measures `Opening.s` from `axis[0]` (*"measured from the authored start"*), **`D1` and `W1` on Wall A silently slide `-50 mm` along `-X`** just because Wall B changed thickness!
   - **Fix**: Either update `justification` offset instead of moving the baseline, OR whenever a join re-intersection shifts `axis[0]` along tangent $\mathbf{d}$ by $\Delta s_0$, apply compensating `opening.u_center_mm -= Δs_0` inside the same atomic transaction so world opening positions stay invariant.

2. **`earcutr` Hole-Bridge & Collinear Breakpoint Failure Aborts Valid BIM Transactions (`§3` step 2)**:
   - `§3` step 1 splits coincident edges at every T-join and `z`-band breakpoint (injecting collinear boundary vertices), and step 2 hands 2D rings to `earcutr 0.5`, claiming: *"If collinear boundary vertices were omitted, split the incident triangle edge into a fan to its opposite vertex. Reject ... collapsed triangles, crossings ... A failed ... triangulation ... publishes nothing."*
   - **Two concrete failure modes**:
     1. When `earcutr` connects a window hole to the outer wall ring via two coincident bridge diagonals (`eliminate_holes`), an omitted collinear breakpoint $B$ lying adjacent to the bridge anchor does **not** span a single output triangle edge $A \to D$—`earcutr`'s triangulation can connect across the bridge vertex, leaving a T-junction edge mismatch that triggers Astra's own *"unpaired edges exactly cover loops"* rejection and **rolls back a valid BIM wall edit**!
     2. Mapbox `earcutr` uses heuristic ear-clipping (not constrained Delaunay) and is well-known to emit zero-area or self-crossing bridge slivers when **multiple rectangular window holes share identical `X` or `Y` coordinates** (e.g., an aligned 3×3 window grid on a multi-story wall). Never let display triangulation veto a geometrically valid `FacePolygon`: skip collinear simplification inside `earcutr` (or substitute constrained Delaunay `spade` fallback when `earcutr` fails topology check).

3. **No 3D Solid Sub-Face Split or Through-Wall `R -> P` Promotion (`§3`)**:
   - `§3` supports extruding a free 2D sheet, then states *"Reject ... unsupported solid-face offsets."* Thus `DirectSolid` boxes cannot have a rectangle (`R`) drawn on one face and push-pulled (`P`) inward/outward, nor does `§3` specify SketchUp's signature **push-pull to opposing wall face $\to$ automatic promotion to hosted `Opening`**.

#### A3. `NodeGraph` Lacing, Empty-List, Cycle & Hash-Cache Invariants (`§6`)

1. **Flat-List Invariant + `Access::List` Port Makes Per-Wall Opening Hosting Impossible (`§6`, `§6.1`, `§6.3`)**:
   - `§6` decrees: *"Lists are homogeneous and flat in v1 ... Reject nested lists and implicit flattening."* Yet `§6.3` defines `AttachOpenings(wall: Item, inserts: List) -> hosted assembly` and `DivideCurve(curve: Item, count: Item) -> List<Point>` (*"require an explicit flat-map adapter carrying source keys"*).
   - **Trace 4 walls**: Feed `walls = [W1, W2, W3, W4]` (`Item` port -> mapped 4 times) and `inserts = [WinA, WinB]` (`List` port -> unmapped whole-list argument). All **4 walls receive identical copies of `[WinA, WinB]`**! You **cannot** map distinct per-wall opening lists or distinct `DivideCurve -> Polyline/Region` loops across $N$ walls without either 2-level keyed grouping (`GroupByKey` / `PartitionList` dispatch) or shallow 1-level `KeyedBuckets<K, Vec<T>>`.

2. **Undetectable Cross-Graph Read/Write Cycles via `ReadElement` & Spatial Queries (`§6.2`, `§6.4`)**:
   - `§6.4` promises *"Reject ... cross-graph read/write cycles"*, while `§6.2` allows dynamic `ReadElement(EntityId)` and spatial-region queries inside `eval()`, and `bake_to_document(doc, evaluated, selection)` persists only a write-side manifest `ownership_key -> (EntityId, generated_field_hash)`.
   - If Graph $G_1$ reads spatial region $R_A$ and bakes Wall $W_1 \in R_B$, while Graph $G_2$ reads $R_B$ and bakes Column $C_1 \in R_A$, `bake_to_document` inspects one `EvaluatedGraph` at a time with **no persisted `read_dependencies` per `GraphInstanceId` in `Document`**, so it cannot detect the $G_1 \leftrightarrow G_2$ cycle, causing endless ping-pong invalidation on reload.

3. **BLAKE3 Cache Key Non-Determinism Across OS `libm` & Provenance Over-Invalidation (`§6.2`)**:
   - Hashing raw `little-endian normalized f64 bits` while evaluating `Rotate`, `Arc3Pt`, `Degrees`, and `DivideCurve` via Rust `std` `f64::sin`/`cos`/`atan2` delegates to host C `libm` (Apple `libsystem_m` arm64 vs GNU `glibc` x86_64 vs Windows UCRT), which diverge by **1 ULP**—breaking Astra's promised *"cross-platform replay"* cache keys unless pure-Rust software `libm` (`crates.io/crates/libm`) is mandated.
   - Including `provenance` inside `port hash = BLAKE3(type, ordered canonical output + provenance)` defeats early-cutoff propagation whenever an upstream selector/mux switches branches producing bit-identical geometry (`Length(200.0)`), forcing full downstream re-evaluation. Value hash and provenance key hash must be tracked separately.

#### A4. `bake_to_document` Idempotency vs User Manual Edits (`§6.4`)

1. **Embedded `Wall.openings: Vec<OpeningId>` Triggers False Bake Conflicts on User-Added Windows (`§2` vs `§6.4`)**:
   - In Astra `§2`, `Wall` directly owns `openings: Vec<OpeningId>`. If an architect bakes a parametric structural wall grid from `mrarch-graph` and then manually places a door `D9` onto one baked wall (`wall.openings.push(D9)`), the wall entity is mutated.
   - On the next GH slider tweak (`bay_width: 6000 -> 6300`), `bake_to_document` sees either:
     - a modified owned entity (`BakeError::ManualEditConflict`), blocking live parametric iteration; or
     - if `openings` is whitelisted as user metadata, shrinking `bay_width: 6000 -> 4000` leaves `D9` at $s = 4500 > 4000$, crashing §2 transaction validation with no proportional/clamped re-hosting option.
   - **Fix**: Normalize `Opening { host_wall_id }` outside `Wall` (as in Carbon `§2.1`), hash only graph-authored fields in `BakeManifest`, and flag orphaned/out-of-span user openings in `DeltaReport.sanity_warnings` (or proportional `u_ratio` option) instead of hard-conflicting on placement.

#### A5. AutoCAD R2000 `AC1015` DXF Group Codes & Chinese Room Labels (`§8`)

1. **CRITICAL: Chinese Room Labels (`"主卧"`, `"客厅"`) Render as `???` or Break `dxf2dwg` Under `$DWGCODEPAGE = ANSI_1252` + Default `STYLE` (`§8`, `§8.1`)**:
   - Astra writes `$ACADVER = AC1015` (R2000), `$DWGCODEPAGE = ANSI_1252`, and encodes Chinese room labels via `\U+95E8` inside `TEXT` referencing *"7 defined style"* from a *"clean empty drawing"* skeleton.
   - **Why this fails in real AutoCAD & Chinese CAD offices**:
     1. In a clean empty AutoCAD R2000 drawing, the `Standard` `STYLE` table record sets primary font `3 = "txt.shx"` and BigFont `4 = ""` (empty). `txt.shx` contains **zero CJK glyphs**—so `\U+95E8` (`门`) renders as **`?`** in AutoCAD, ZWCAD (中望), and GstarCAD (浩辰)! Even Astra admits *"Flag ... missing CJK glyph coverage before export"*, which means **every bilingual Chinese floor plan either gets flagged/rejected on export or displays `???`!**
     2. R2000 (`AC1015`) predates AutoCAD's native UTF-8 switch (`AC1021` / R2007). Domestic Chinese CAD pipelines (Tianzheng 天正, SHX `gbcbig.shx` / `hztxt.shx`, and LibreDWG `dxf2dwg --as r2000` TV single-byte bitstreams) rely on `$DWGCODEPAGE = ANSI_936` (CP936 / GBK) or MIF `\M+5XXXX` when using SHX BigFonts, or TrueType extended XDATA (`1001/ACAD`, `1000/Noto Sans CJK SC` or `SimSun` + `3/simsun.ttc`) in `STYLE`.
   - **Exact Fix**:
     - Define an explicit **`MRARCH_CJK` `AcDbTextStyleTableRecord`** in `TABLES -> STYLE` with TTF font fallback (`3 / simhei.ttf` or `PingFang.ttc` + `1001 / ACAD`, `1000 / SimHei`, `1071 / 34`) *and* optional SHX BigFont profile (`3 / simplex.shx`, `4 / gbcbig.shx` under `$DWGCODEPAGE = ANSI_936`).
     - Default DXF export to **`AC1021` (AutoCAD 2007 native UTF-8)** for zero-escape modern CJK fidelity across AutoCAD 2007–2026 / Rhino / Illustrator / ezdxf, while retaining `AC1015` (`ANSI_936` + `\U+XXXX` + `MRARCH_CJK` `STYLE`) as an explicit `--dxf-version r2000` compatibility profile!

2. **Scale-Baked `DASHED` Linetype (`40/(3S)`) Breaks AutoCAD Paper Space (`PSLTSCALE = 1`) (`§8` item 3)**:
   - Astra writes `DASHED` into `TABLES -> LTYPE` with pattern length `40 / (3S)`, `49 / (2S)`, `49 / (-S)` at `$LTSCALE = 1`. At `1:100` (`S = 100`), `DASHED` is hardcoded to **`200 mm` dash / `100 mm` gap** in the linetype table itself!
   - When an architect opens that DXF in Paper Space at `1:100` (where clean AutoCAD templates default to `$PSLTSCALE = 1`), AutoCAD scales linetypes by viewport scale—turning `200 mm` table dashes into **20-meter solid lines**!
   - **Fix**: Keep `LTYPE` table `DASHED` in canonical **1:1 paper mm** (`40 / 6.0`, `49 / 4.0`, `49 / -2.0`) and write `$LTSCALE = S` (`40 / 100.0`), `$CELTSCALE = 1.0`, `$PSLTSCALE = 1` in `HEADER`.

3. **Unquantized `LAYER` Group `370` Lineweight Seam Crash (`§8` item 4 vs Neon `§1.5` & Carbon `§2.1`)**:
   - AutoCAD `AcDbLayerTableRecord` group `370` accepts **only 24 discrete enum integers** (`0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158, 200, 211`, plus `-1, -2, -3`). Astra's own 8 preset numbers (`50, 25, 18, 13`) are valid, **but** Carbon stores `Layer.lineweight_mm: f64` and Neon's 4 styles use `0.12 mm` (`12`), `0.22 mm` (`22`), `0.45 mm` (`45`), and `0.55 mm` (`55`)—**every one of which is illegal in DXF group `370`** and causes AutoCAD `Invalid lineweight` load failure unless snapped to the nearest legal enum in `mrarch-core`!

4. **Multi-Line Room Tag `TEXT` Alignment Trap (`72/1` + `73/0` + `11/21/31`) & Plan `View.origin` XY Shift (`§7`, `§8`)**:
   - `§7` projects points via `r = p - view.origin`. If `view.origin` is a non-zero gizmo center `(cx, cy, 1200)`, exported 1F and 2F plan DWGs shift away from project `(0, 0)`, **breaking AutoCAD `XREF` registration across stories**. Horizontal plans must lock projection origin XY to `(0.0, 0.0)` (or survey base) so Model Space `(X, Y)` equals canonical world `(X, Y)`.
   - Emitting 3 separate `TEXT` entities with `72/1` (Center) and `73/0` (Baseline) around a room's clearance-circle center shifts the 3-line block asymmetrically off-center; use a single `AC1015`-native `MTEXT` (`100/AcDbMText`, `71/5` Middle-Center, `\P` line breaks) or compute vertical line offsets around block mid-height.

---

### 2.2 Audit of Neon (`proposals/neon/RFC.md`)

#### N1. UI Chrome Budget Violation (`§2.1` vs Claimed `>= 82%` Canvas)

1. **Arithmetic Reality Check on a `1280 × 800 pt` Laptop Window**:
   - With the GH Drawer open at `35%–45%` (as drawn in Neon's `§2.1` diagram), plus the 2-row Top Command Bar (`~68 pt`, including duplicate `[Quick: Box][Extrude][Cut][Undo]` buttons) and `52 pt` Left Tool Strip, unobstructed canvas drops to **`44.5%–54.2%`**!
   - Even with the GH Drawer collapsed (`~32 pt` bottom header bar remaining), Neon stacks **four separate floating HUD rows** in the top-right corner (`NPR Style Pill` + `Cut Mode Pill` + `1200 mm Section Slider` + `PNG/SVG/DXF Export Bar`), plus the Voice HUD banner at bottom-center and stacked `[Axis]` + `[VCB]` pills at bottom-right—cluttering all four quadrants of the drawing sheet.
   - **Fix**: Delete the duplicate 2nd command-bar quick-button row; merge Style + Cut + Export menu into a single slim top-bar right cluster (revealing the section elevation slider **only** when `Cut != Off`); hide the collapsed GH drawer behind a compact status pill (`[GH ▾]`), recovering **`> 88%`** calm paper canvas.

#### N2. Fatal Rhino / SketchUp Keyboard Shortcut Collisions (`§2.2`)

Neon's `§2.2` shortcut table contains **five mutually destructive input bugs** because it lacks a deterministic input state machine:

1. **"Type Any Letter" Command Bar vs. 13 Single-Key Shortcuts (`L, R, P, M, Q, O, T, S, A, X, G, V`)**:
   - Row 1 states the Command Bar *"captures keystrokes automatically when no modal is open"* on *"any letter"*. Rows 2, 4, 6, 7 bind 13 bare letters (`L, R, P, M, Q, O, T, S, A, X, G, V`) to instant actions!
   - Self-contradiction in Neon's own table: Row 1 explicitly lists **`slab`**, **`section`**, and **`push`** as Command Bar autocomplete commands—yet typing **`s`** triggers SketchUp Scale (`S`) on the Left Tool Strip and typing **`p`** triggers Push-Pull (`P`), making `slab`, `section`, `stair`, `push`, `plan`, `roof`, `room`, `rotate`, `offset`, `move`, `make2d`, `layer`, `group`, and `view` **impossible to type**!
2. **`1`–`4` (NPR Style Hotkeys) & `X` (Toggle Cut) Hijack Focusless VCB Dimension Typing**:
   - Row 3 states VCB *"accepts live typing without focus click: `3600`, `6000,4500`, `@1200,0,3000`, `45deg`."* Row 4 binds bare **`1`–`4`** to NPR styles and **`X`** to toggle section cut!
   - When an architect draws a wall or drags an extrusion and types **`1200`** or **`3600`** without clicking VCB, keystrokes `1`, `2`, `3` **flash the viewport wildly across Technical Pen -> Vellum -> Cyanotype Blueprint** instead of entering `1200 mm`! Typing `6000x4500` toggles the 3D section cut mid-dimension!
   - **Fix**: Never bind bare digits `0–9`, `-`, `.`, `,` or `X` to viewport toggles. Move NPR style switching to **`Alt+1`..`Alt+4`** and section cut toggle to Rhino alias **`SEC`** (or `Alt+X`).
3. **`O` (SketchUp Orbit) vs. Rhino `Offset` (`O` / `OF`)**:
   - Binding bare `O` to a modal left-click Orbit tool steals `O`/`OF` (`Offset`, critical for wall thickness/slab overhang drafting) for a 1999 1-button-mouse mode already served universally by Middle-Mouse / Two-Finger Trackpad Orbit. Remove `O` from single-key tools; route `O` -> `CommandTyping("O")` (`OF` / `OFFSET`).
4. **`R` & `P` Prefix Collisions (`R` vs `REC`/`RO`/`RF`/`RM`/`REDO`; `P` vs `PLAN`/`PUSH`)**:
   - Binding `Q` to Rotate breaks Rhino `RO` muscle memory, while instant `R` / `P` without Carbon's `ToolArmed(pts == 0) -> CommandTyping` promotion blocks multi-letter Rhino aliases starting with `R`, `P`, `L`, `M`.
5. **Hold-`V` Push-to-Talk Collision & macOS OS Key-Repeat Bug**:
   - Holding bare `V` on macOS triggers either the macOS accent popup or OS `KeyDown` auto-repeat spam, requires a ~250 ms hold-vs-tap timer that clips the first spoken syllable (`"把..."`), blocks commands starting with `V`, and misfires when `Cmd` releases 10 ms before `V` after `Cmd+V` (Paste). Use **`Alt+Space` (Hold)** / **`Cmd+Shift+V` (Toggle)** (`0 ms` onset latency, zero letter collision).

#### N3. Voice Push-to-Talk UX & Missing Disambiguation Surface (`§2.1`, `§2.2`)

1. **No $t_0$ Spatial Context Snapshot**: Neon streams `cpal` PCM -> STT -> intent parser without capturing `(hovered_entity_id, FaceRef, hovered_point_mm, selected_ids, active_story_id, camera_basis)` at PTT keydown $t_0$. Cursor drift during a 2.5 s utterance (`"把这面墙加高 300"`) rebinds `"这面墙"` to the wrong wall or empty background at utterance end.
2. **Zero Disambiguation HUD**: Neon's own `§2.1` banner example (`"加一面3米高玻璃幕墙"`) has no target location, and ambiguous cardinal commands (`"在南墙开窗"` on an L-plan with two south walls, or bare `"墙高 3.3"` missing `米` vs `毫米`) have no 3D numbered candidate badges (`[1]` / `[2]`) or 1-turn clarification state (`VoiceDisambiguate`).

#### N4. GH Drawer Live-Editing Feedback & Duplicate-Bake Bug (`§2.1`, `§2.2`)

1. **Coplanar Z-Fighting & Triple-Bake Duplication**:
   - Neon specifies `[Auto-Eval: ON]` rendering `Preview Mesh` + `[Bake to BIM]` emitting *"one undoable `Op::Batch` to Carbon"*, with no tracking of Astra's `BakeManifest`.
   - Clicking `[Bake to BIM]`, tweaking `Bay Count: 6 -> 8`, and clicking `[Bake to BIM]` again **inserts a second curtain wall on top of the first** (corrupting GFA/WWR takeoff and Z-fighting in Pass 2)! And during slider scrubbing *after* an initial bake, both the old baked BIM meshes and the new `Preview Mesh` render simultaneously unless previously baked `EntityId`s owned by that graph instance are temporarily ghost-suppressed.
2. **Main-Thread Frame Stalls on Slider Scrub**:
   - Without an async worker channel with latest-generation cancellation (like Neon used for exports), `[Auto-Eval: ON]` runs boolean/extrusion graph evaluation synchronously on `egui`'s UI thread during 60 Hz slider drags, dropping viewport framerate below 15fps on medium facades.

#### N5. `--watch` vs. Undo/Redo Stack Corruption (`writer_nonce` Missing!) (`§2.3`)

1. **Catastrophic `Cmd+Z` Corruption After External AI Reload**:
   - Trace Neon `§2.3`: (1) Human creates `wal_0001` (`rev = 11`, pushed to `UndoStack`) and saves (`local_dirty = false`). (2) External AI via CLI/MCP hosts `win_0001` on `wal_0001` and atomically writes `rev = 12`. (3) Neon's 250 ms `--watch` sees `local_dirty == false` and hot-reloads `rev = 12`. (4) Human presses **`Cmd+Z`**!
   - If `UndoStack` was preserved as-is, top-of-stack is `rev 11 -> 10: Remove(wal_0001)`, which **deletes the host wall out from under `win_0001` (dangling `host_wall_id` panic!)** instead of undoing `rev 12 -> 11`! If `UndoStack` was wiped on reload, **every AI edit destroys the human's entire session Undo history**!
   - **Exact Fix**: Include `writer_nonce: Uuid` in `.mrarch.json` (ignoring self-write echoes when `doc.writer_nonce == app.instance_nonce`), and on genuine external reload (`local_dirty == false`), compute `diff_to_domain_ops(&old_doc, &new_doc)` and **push one synthetic `OpEntry { source: ExternalSync, ... }` onto `UndoStack`** so `Cmd+Z` cleanly undoes the AI's edit first (`rev 12 -> 11`), then the human's edit (`rev 11 -> 10`)!

#### N6. Three Additional Shader & Section-Clipper Bugs (`§1.4`, `§1.6`)

1. **`ink_line.vert` Behind-Camera Perspective Division Explosion (`§1.4`, line 253)**:
   - `vec2 s0 = (c0.xy / c0.w) * 0.5 * u_viewport_px;` divides by `c0.w` and `c1.w` **without near-plane homogeneous clipping**! Whenever a long corridor wall or ground grid line has one vertex in front of the camera (`c0.w > 0`) and one behind (`c1.w <= 0`), `c1.xy / c1.w` flips sign across infinity, shooting giant black screen-spanning triangles across the viewport. Clip segment `(c0, c1)` to `c.z + c.w >= 1e-4` in clip space *before* perspective division!
2. **Pass 1 Shadow Map Ignores `SectionPlane` + Pass 4 Clip-Plane Sign Hazard (`§1.4`, `§1.6`)**:
   - In a `Z-Plan` cutaway (`z_cut = 1200 mm`), Pass 1 renders the unclipped roof into `u_shadow_map`, submerging the entire interior floor plan in dark roof shadow instead of casting crisp sunlit wall shadows across the cutaway rooms! Enable `GL_CLIP_DISTANCE0` in Pass 1 by default for `Z-Plan` cutaways (`clip_shadows: true`).
   - In `§1.6` (line 324), offsetting `Section-Cut Ink Outlines` by `+2.0 * ε_poche * n_π` places them in the **discarded half-space ($\Pi > 0$)**—which gets clipped out completely unless `GL_CLIP_DISTANCE0` is explicitly disabled before Pass 3 & Pass 4!
3. **Duplicate `section.rs` Grid-Quantization Cliff (`1e-3 mm`) & Internal Wall-Join Cut Seams (`§1.6`)**:
   - Rounding vertices via `(x * 1000.0).round() as i64` splits two vertices $10^{-7}\;\text{mm}$ apart across a `0.0005 mm` cell boundary into different keys, breaking loop closure (`PocheSkipped`). Worse, cutting per-`BodyMesh` independently draws bold `0.50 mm` cut lines **inside** every L- and T-wall junction. Delete `mrarch-render/src/section.rs` and consume Astra's unified paired-joint `Section` loops!

---

## 3. Specific Winning Decisions to Adopt (`择优`)

Where a peer's Round 1 design is stronger than Carbon's own `RFC-001`, we explicitly adopt the peer's design into the canonical v0.1.0 architecture:

### 3.1 Adopt from Astra 6.3 (`PR #2`) — *Where Astra 6.3 Beats Carbon*

1. **Strip-Intersection Wall Join Solver + Paired Contact Patches + Open `z`-Band Overlay (`Astra §4.1–§4.3` > `Carbon §2.1`)**:
   - *Beats Carbon*: Carbon modeled walls as unjoined segments, leaving double-counted corner volumes and internal cut seams. Adopt Astra's miter/bevel/T-clip math, `z`-band footprint subtraction, and **paired joint contact patches** (excluded from rendering/picking, unioned before Poché), upgraded with Carbon's `WallJustification` lateral offsets and graceful short-arm butt fallback.
2. **`FacePolygon`-First Topology & `FaceRef(EntityId, PartId, FaceRole)` Semantic Sub-Shape Identity (`Astra §2, §3` > `Carbon §3.2 face_idx: u32`)**:
   - *Beats Carbon*: Carbon's raw `face_idx: u32` breaks whenever adding an opening re-indexes faces. Adopt Astra's planar `FacePolygon` (outer + hole loops preserved alongside `earcutr` triangles) and `FaceRef` + witness point so CPlanes, push-pull targets, dimensions, and Neon's `<g id="surfaces">` SVG polygons remain topologically stable.
3. **Deterministic Half-Open Section ($d = 0^-$) + Affine Triangle-Interval HLR (`Astra §7.1–§7.2` > `Carbon §4.1` black-box trait)**:
   - *Beats Carbon*: Carbon left HLR unspecified. Adopt Astra's $d = 0^-$ half-open cut convention and exact affine depth-root segment clipper as the single source of truth for **both** DXF drafting and Neon's live Poché + layered SVG exporter.
4. **BLAKE3 Port-Hashed DAG Cache + Document-Persisted `BakeManifest` (`Astra §6.2, §6.4` > `Carbon §4.1`)**:
   - *Beats Carbon*: Carbon only proposed `"grp_<node>_<idx>"` IDs. Adopt Astra's `.archgraph.json` v1 wire schema (with inert unknown-op preservation), pure-Rust `libm`-pinned BLAKE3 cache, and `BakeManifest` (`ownership_key -> (EntityId, generated_field_hash)`) for idempotent GH `Bake to BIM`.
5. **Pre-Allocated Handle Skeleton DXF Architecture (`Astra §8` > `Carbon §4.1`)**:
   - *Beats Carbon*: Adopt Astra's deterministic handle allocator, table/dictionary completeness, and `LWPOLYLINE`/`HATCH` emitter—upgraded to support `AC1021` UTF-8 default + `MRARCH_CJK` `STYLE` table record and `370` lineweight quantization.

### 3.2 Adopt from Neon (`PR #4`) — *Where Neon Beats Carbon*

1. **`RenderBackend` Trait with v0.1 `eframe` + `glow` (OpenGL 3.2 Core) + Zero-GPU 2× SSAA Software Rasterizer & 7-Layer Vector SVG (`Neon §1.2, §1.4, §1.7` > `Carbon §0, §4.2 wgpu-only`)**:
   - *Beats Carbon*: Carbon proposed raw `wgpu` for v0.1.0, imposing heavy dependencies and headless Linux CI headaches. Neon's `Gl32Backend` (strict Apple Silicon VAO + GLSL 150 + instanced screen-space quad lineweights) paired with a 100% CPU deterministic 2× SSAA PNG rasterizer and 7-layer vector SVG exporter ships faster, renders identically on headless CI, and keeps a clean trait boundary for `wgpu` in v0.2.
2. **Type-Enforced `AlignedDims` (`snap_dims_to_64` with `SnapMode::CeilPad` Paper Letterboxing) (`Neon §1.3` > `Carbon §3.2`)**:
   - *Beats Carbon*: Carbon rejected or naively rounded dimensions. Neon's `AlignedDims` newtype enforces `W % 64 == 0 && H % 64 == 0` at compile time while padding margins in the active archival paper color so architectural framing is never stretched or cropped.
3. **4 Signature Architectural "三渲二" Recipes + `~/.mrarch/styles/*.toml` Packs (`Neon §1.5, §3.4` > `Carbon §3.2` enum labels)**:
   - *Beats Carbon*: Adopt Neon's exact palettes, GLSL/CPU shared shading math (`Technical Pen`, `Ink & Wash Vellum` with hash-seeded endpoint overshoot, `Cyanotype Blueprint`, `Clay Studio Massing`), and 3-layer Poché depth bias (with `ink_line.vert` near-plane clip and Pass 1 `clip_shadows` patched).
4. **macOS Universal `.app` Bundle (`Mr.Arch.app` with CLI + Mic Entitlement), `cargo-deny` & `scripts/generate-showcase.sh` (`Neon §3.1, §3.3, §3.4`)**:
   - *Beats Carbon*: Adopt Neon's `Info.plist` (`NSMicrophoneUsageDescription`), `deny.toml` copyleft guard, and automated headless showcase asset pipeline.

### 3.3 Retain from Carbon (`RFC-001`) to Anchor UX, BIM Semantics & AI Parity

- **Clock-Free `InteractionFsm`** (`ToolArmed(pts=0)` 2nd-letter Rhino promotion + `RetroVcbReady` digit-gated VCB + `Alt+Space` PTT + `Alt+1..4` style switching) replacing Neon's conflicting shortcut table.
- **Rich BIM-Lite Domain + `DeltaReport` Takeoff/Sanity Engine** (`Story`, `Wall` with `WallJustification`, `Opening` incl. `Archway` & full-height doors, `Slab` GFA factors, `Column`, `Roof`, Blondel `Stair`, `Room`, `DirectSolid`, WWR by compass azimuth).
- **MCP `2025-06-18` / `2024-11-05` Server (24 tools) + $t_0$-Snapshotted Bilingual Voice Parser (`两米四`, bare-number unit guard, `VoiceDisambiguate`) + `writer_nonce` Atomic Persistence**.

---

## 4. Over-Engineering to Defer to v0.2+

To ensure v0.1.0 compiles cleanly in `< 45 s`, passes `cargo clippy --workspace --all-targets -- -D warnings`, and ships on schedule without cutting core architectural quality, defer these eight items to **v0.2+**:

| Proposed Feature (Source) | Why It Hurts v0.1.0 | Lean v0.1.0 Replacement |
| :--- | :--- | :--- |
| **1. NURBS / Rational Splines (`de Boor`) & `truck` Adapter (`Astra §5`)** | High math surface area & trim-loop edge cases with zero v0.1 BIM entities using freeform NURBS. | Keep `GeometryKernel` trait seam; ship planar polygons + analytic circular arcs (`ColumnProfile::Circular`, `OpeningKind::Archway`). |
| **2. `wgpu` / WebGPU Backend (`Neon §1.2` / `Carbon §4.2`)** | Pulls ~180 heavy crates (`naga`, `ash`, `metal`, `dx12`) and complicates headless CI. | Ship `Gl32Backend` (`eframe` + `glow`) for desktop + `HeadlessRasterBackend` (2× SSAA CPU) for CLI/CI behind `RenderBackend` trait. |
| **3. `wasmtime` + WIT Community Node Sandbox (`Neon §3.4`)** | Adds 200+ crates and ABI maintenance before built-in nodes stabilize. | Compile-time Rust `NodeRegistry` trait in `mrarch-graph` + zero-code TOML NPR style packs. |
| **4. Embedded Localhost WebSocket Daemon (`Neon §2.3`)** | Auth token lifecycle, port collisions, and concurrent mutation locking in v0.1 UI loop. | Atomic `.mrarch.json` temp-write + `fsync` + rename + `writer_nonce` + `notify`/250ms `--watch` with synthetic Undo diff (`< 20 ms` local sync). |
| **5. `CrossReference` 1M-Row Lacing & Dynamic Spatial-AABB Cache Subscriptions (`Astra §6.1–§6.2`)** | Complex reactive spatial invalidation and 32+ node sprawl. | Ship ~16 essential BIM/geometry nodes, `Shortest` + `Longest` + `KeyedGroup` lacing, and explicit `EntityId` / `LevelId` graph reads. |
| **6. Quadtree Pole-of-Inaccessibility & Multi-Leader Dimension Reflow (`Astra §7.3`)** | Non-trivial 2D layout optimization for rare extreme-concave rooms. | Polygon centroid with longest-interior-horizontal-chord fallback (20 LoC) + clean 1-tier exterior bay/overall dimension chains. |
| **7. Bundled `whisper.cpp` C++/CMake Build in Default Cargo Workspace (`Neon §2.2` / `Carbon §3.4`)** | Breaks pure-Rust `cargo test --workspace --locked` on machines without CMake/Metal SDKs. | Pure-Rust `VoiceSttAdapter` trait in default build (100% deterministic transcript CLI/MCP/tests); feature-gate native `cpal` + local STT behind `--features native-voice`. |
| **8. Windows `.msi`, Linux `.AppImage`/`flake.nix`, & External DWG Converter CI Matrix (`Astra §8.1`, `Neon §3.2`)** | External non-MIT converter binaries (`ODA`, `LibreDWG`) and OS installers stall CI setup. | Pure-Rust verified DXF (`AC1021` + `AC1015`) + optional `--dwg-converter <bin>` CLI hook; ship macOS `Mr.Arch.app` bundle script + cross-OS `cargo test` matrix. |

---

## 5. Exact `mrarch-core` Interface Adjustments Before Parallel Rust Implementation

Before Astra 6.3, Carbon, and Neon branch into parallel Rust crates, we must freeze **`crates/mrarch-core`** (`dependencies: serde, serde_json, uuid, glam, blake3`) with the following **six canonical Workspace & Type Adjustments** so every crate compiles cleanly together on first merge.

### 5.1 Unified Workspace Crate Topology

```text
crates/
├── mrarch-core/     # Shared IDs, Mm(f64), BIM-Lite Document, DomainOp, BakeManifest,
│                    # BodyMesh/FacePolygon/FeatureEdge, SectionCut, AlignedDims, DxfLineweight, traits
├── mrarch-kernel/   # [Astra 6.3] Planar B-Rep, strip/T wall joins, BVH ray-pick, half-open section & HLR
├── mrarch-graph/    # [Astra 6.3] .archgraph.json DAG, libm-pinned BLAKE3 cache, idempotent bake planner
├── mrarch-dxf/      # [Astra 6.3] Deterministic AC1021 (UTF-8) & AC1015 (CJK STYLE) DXF + optional DWG CLI
├── mrarch-ux/       # [Carbon] Clock-free InteractionFsm, Rhino/VCB/CPlane grammar, inference & R->P promoter
├── mrarch-voice/    # [Carbon] UTF-8 ZH/EN parser ("两米四"), t0 VoiceContextSnapshot, disambiguation & STT/TTS traits
├── mrarch-mcp/      # [Carbon] MCP 2025-06-18 / 2024-11-05 JSON-RPC server, 24 typed tools, DeltaReport
├── mrarch-render/   # [Neon] RenderBackend trait, GL32 (GLSL 150), 2x SSAA headless PNG (64px), 7-layer SVG
├── mrarch-cli/      # [Carbon + Neon] Unified `mrarch` binary (mcp, exec, voice, takeoff, render, export-dxf)
└── mrarch-app/      # [Neon + Carbon] eframe desktop studio wiring InteractionFsm + GL32 + GH drawer + --watch
```

### 5.2 Exact Reconciled Rust Signatures for `crates/mrarch-core`

```rust
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Canonical `mrarch-core` seam reconciling Astra 6.3, Carbon, and Neon.

use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

// ── 1. Unified EntityId: Copy + u64 GPU Pick Key + Human/LLM Prefix Serialization ──
// Reconciles Carbon ("wal_0001"), Astra (Copy deterministic bake hash), and Neon (u64 GPU IDs).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EntityKindTag {
    Story = 1, Layer = 2, Wall = 3, Opening = 4, Slab = 5,
    Column = 6, Roof = 7, Stair = 8, Room = 9, DirectSolid = 10, Join = 11,
}

/// Bit-packed 64-bit ID: top 8 bits = `EntityKindTag`, bit 55 = `is_graph_baked`,
/// low 55 bits = sequential counter (`wal_0001`) or 55-bit BLAKE3 digest (`wal_b0195c8d27f40`).
/// Serializes to/from human-readable prefixed strings in JSON/MCP while giving Neon `to_raw_u64()`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(u64);

impl EntityId {
    pub const fn to_raw_u64(self) -> u64 { self.0 }
    pub const fn from_raw_u64(raw: u64) -> Option<Self> { /* validates tag 1..=11 */ Some(Self(raw)) }
}

// ── 2. Canonical Units, 64px PNG Guard & Legal DXF Group-370 Lineweight Quantizer ──
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Mm(pub f64); // Validated finite, |v| <= 1e9, -0.0 canonicalized to +0.0

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapMode { CeilPad, FloorCrop, Nearest }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignedDims { width: u32, height: u32 } // Invariant: 64 <= w,h <= 8192 && % 64 == 0
pub fn snap_dims_to_64(w: u32, h: u32, mode: SnapMode) -> AlignedDims { /* Neon §1.3 */ todo!() }

/// Maps arbitrary `lineweight_mm` (e.g. Neon's 0.12, 0.22, 0.45, 0.55) to the nearest legal
/// AutoCAD `AcDb::LineWeight` group-370 integer (`0,5,9,13,15,18,20,25,30,35,40,50,53,...,211`).
pub fn snap_mm_to_dxf_370(lineweight_mm: f64) -> i16 { /* prevents corrupt AC1015/AC1021 DXF */ todo!() }

// ── 3. Normalized Wall/Opening Schema + Nonce-Guarded Document + BakeManifest ──
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WallJustification { Centerline, ExteriorFace, InteriorFace }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wall {
    pub id: EntityId,
    pub story_id: EntityId,
    pub layer_id: EntityId,
    pub start_mm: DVec2,
    pub end_mm: DVec2,
    pub thickness_mm: Mm,
    pub justification: WallJustification, // Enables q in [q_right, q_left] without shifting start_mm!
    pub base_offset_mm: Mm,
    pub height_spec: HeightSpec,
    pub is_exterior: bool,
    pub structural: bool,
    // NOTE: NO `openings: Vec<EntityId>` here! Decoupled so manual window placement
    // never triggers a false ManualEditConflict against graph-baked walls.
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opening {
    pub id: EntityId,
    pub host_wall_id: EntityId,
    pub layer_id: EntityId,
    pub u_center_mm: Mm,     // Canonical center station; `span_mm() -> [u - w/2, u + w/2]`
    pub sill_height_mm: Mm,  // 0.0 allowed; `sill + height == wall_height` allowed for full-height doors!
    pub width_mm: Mm,
    pub height_mm: Mm,
    pub spec: OpeningKind,   // Window | Door | Archway { arch_rise_mm }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakeRecord {
    pub entity_id: EntityId,
    pub generated_fields_blake3: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphManifest {
    pub instance_id: Uuid,
    pub owned_rows: BTreeMap<String, BakeRecord>, // key: canonical (node, port, row_key, role)
    pub read_dependencies: Vec<EntityId>,         // Detects cross-graph read/write cycles!
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub schema_version: String,      // "1.0.0"
    pub revision: u64,
    pub writer_nonce: Uuid,          // Suppresses self-write echoes in Neon `--watch`
    pub name: String,
    pub north_angle_deg: f64,
    pub active_story_id: EntityId,
    pub stories: BTreeMap<EntityId, Story>,
    pub layers: BTreeMap<EntityId, Layer>,
    pub wall_joins: BTreeMap<EntityId, WallJoinSpec>,
    pub entities: BTreeMap<EntityId, BimEntity>,
    pub graph_manifests: BTreeMap<Uuid, GraphManifest>,
}

// ── 4. Zero-Copy Geometry Snapshot Seam (Astra `mrarch-kernel` -> Neon `mrarch-render` & Carbon UX) ──
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FaceRef {
    pub entity: EntityId,
    pub part_idx: u16,
    pub role: FaceRole, // SideLeft | SideRight | StartCap | EndCap | Top | Bottom | JambStart(EntityId) | ...
}

#[derive(Debug, Clone)]
pub struct FacePolygon {
    pub face_id: u32,
    pub reference: FaceRef,
    pub material_layer: EntityId,
    pub normal: [f64; 3],
    pub outer: Vec<u32>,       // Indices into BodyMesh::vertices_mm
    pub holes: Vec<Vec<u32>>,  // Direct polygonal loops for Neon SVG <g id="surfaces"> & push-pull
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeClass { Boundary, SectionCut, SharpCrease, GridLine, Smooth, PairedJointInternal }

#[derive(Debug, Clone, Copy)]
pub struct FeatureEdge {
    pub ends: [u32; 2],                     // Indices into BodyMesh::vertices_mm
    pub incident_faces: [Option<u32>; 2],
    pub adj_normals_f32: [[f32; 3]; 2],     // Direct O(1) GPU silhouette test: dot(n0,V)*dot(n1,V) <= 0
    pub has_second_normal: bool,
    pub class: EdgeClass,                   // `PairedJointInternal` skipped by Pass 4 & HLR!
}

#[derive(Debug, Clone)]
pub struct BodyMesh {
    pub owner: EntityId,
    pub part_idx: u16,
    pub generation: u64,
    pub is_closed_solid: bool,
    pub aabb_mm: [[f64; 3]; 2],
    pub vertices_mm: Arc<[[f64; 3]]>,
    pub faces: Arc<[FacePolygon]>,
    pub tris: Arc<[[u32; 3]]>,
    pub tri_face: Arc<[u32]>,               // Maps triangle -> FacePolygon::face_id
    pub edges: Arc<[FeatureEdge]>,
}

/// Unified section output produced ONCE by `mrarch-kernel` and consumed by BOTH
/// Neon (Pass 3 Poché caps + Pass 4 cut outlines + SVG) and Astra (`mrarch-dxf`).
#[derive(Debug, Clone)]
pub struct SectionCutOutput {
    pub plane_origin_mm: [f64; 3],          // Locked to (0,0,z_cut) for Plans so DXF XREF XY is preserved!
    pub plane_normal: [f64; 3],
    pub poche_regions: Vec<PocheRegion>,    // Paired-joint-unioned outer + hole loops + earcut cap tris
    pub cut_outlines_3d: Vec<([f64; 3], [f64; 3], EntityId)>,
}

// ── 5. Kernel & History Seams (Fixing `--watch` Undo Stack & Live GH Ghost Preview) ──
pub trait GeometryEvaluator: Send + Sync {
    fn evaluate_delta(
        &self,
        doc: &Document,
        dirty_ids: &[EntityId],
        prev: Option<&SceneSnapshot>,
    ) -> Result<Arc<SceneSnapshot>, KernelDiagnostics>;

    fn cut_section(
        &self,
        snap: &SceneSnapshot,
        plane: &SectionPlaneSpec,
    ) -> Result<SectionCutOutput, KernelDiagnostics>;

    fn ray_pick(
        &self,
        snap: &SceneSnapshot,
        ray_origin_mm: DVec3,
        ray_dir: DVec3,
    ) -> Option<RayPickHit>;
}

/// Transient 60/120 Hz viewport overlay so GH slider scrubs, R->P ghost extrusions,
/// and voice disambiguation badges `[1]`/`[2]` never mutate `Document` or Z-fight baked entities.
#[derive(Debug, Clone, Default)]
pub struct TransientOverlay {
    pub suppressed_baked_ids: Vec<EntityId>, // Hides stale baked entities during live GH slider scrub!
    pub ghost_meshes: Vec<BodyMesh>,
    pub inference_guides: Vec<InferenceGuide3D>,
    pub disambiguation_badges: Vec<(EntityId, String, DVec3)>,
}
```

### 5.3 Five Non-Negotiable Pre-Implementation Agreements

1. **Single Section & HLR Engine (`mrarch-kernel`)**: Neon deletes `mrarch-render/src/section.rs` and consumes `GeometryEvaluator::cut_section` so paired wall joints never draw internal cut seams and `1e-3 mm` grid cliffs cannot occur.
2. **Single Input State Machine (`mrarch-ux`)**: `mrarch-app` routes all keyboard, mouse, VCB, and PTT events through Carbon's `InteractionFsm` (`Alt+1..4` for NPR styles, `SEC` / `Alt+X` for section toggle, `Alt+Space` / `Cmd+Shift+V` for voice, `ToolArmed(pts=0)` for 1-key SketchUp $\leftrightarrow$ multi-letter Rhino promotion).
3. **`ink_line.vert` Near-Plane Clip & Pass 1 Section Clip**: `mrarch-render` clips line instances against `c.z + c.w >= 1e-4` before dividing by `w`, enables `GL_CLIP_DISTANCE0` in Pass 1 when `section.clip_shadows` is true, and disables `GL_CLIP_DISTANCE0` in Passes 3 & 4.
4. **External `--watch` Reloads Push Synthetic `OpEntry` to Undo Stack**: Whenever `.mrarch.json` changes with `new_doc.writer_nonce != app.instance_nonce` and `local_dirty == false`, `HistoryManager::ingest_external_document` diffs `old_doc -> new_doc` into one reversible `OpEntry` so `Cmd+Z` / `Cmd+Shift+Z` remains 100% consistent across human + AI co-modeling.
5. **DXF CJK & Lineweight Guarantee (`mrarch-dxf`)**: Default to `AC1021` (UTF-8) + `MRARCH_CJK` `STYLE` table record (with `--dxf-version r2000` emitting `AC1015` + `ANSI_936` / `\U+XXXX` + `MRARCH_CJK`), canonical 1:1 `DASHED` table with `$LTSCALE = S`, world-XY-preserving plan projection, and mandatory `snap_mm_to_dxf_370()` quantization.

---

*Reviewed by **Carbon** for **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** (`MIT OR Apache-2.0`).*
