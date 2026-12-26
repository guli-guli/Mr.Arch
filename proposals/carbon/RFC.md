# RFC-001 (Carbon): Dual-Speed Architectural UX, Parametric BIM-Lite Domain & Bilingual AI/MCP/Voice Engine

- **Project**: Mr.Arch (`Projects · 2026.10`)
- **Proposal Track**: Round 1 Architecture Competition — `Carbon`
- **Authors**: `Carbon` for **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**
- **License**: `MIT OR Apache-2.0`
- **Status**: Implementation-Ready Technical Specification
- **Canonical Geometry Invariants**: Right-handed **Z-up**, IEEE-754 double-precision **`f64`**, canonical internal unit **millimeters (`1.0 == 1.0 mm`)**, rendered PNG dimensions strictly **`64 px` integer multiples** (`W % 64 == 0 && H % 64 == 0`).

---

## 0. Architectural Thesis & Workspace Crate Topology

Existing CAD/BIM tools force architects into a false dichotomy:
1. **Direct-modeling speed without semantics** (SketchUp / Rhino): fast early massing, but walls degenerate into unlinked faces, window edits require manual boolean repair, and quantity takeoffs fail.
2. **Semantic BIM with heavy modal friction** (Revit / Archicad): rich schedules, but modal dialogs destroy creative flow and hostile binary formats block AI agents.

**Carbon's core thesis** is that **Rhino command efficiency**, **SketchUp 1-key direct manipulation**, **BIM-Lite parametric semantics**, and **AI/MCP/Voice modeling** are not four separate features—they are **four input frontends compiling into one deterministic, reversible `DomainOp` algebra** where every mutation returns an immediate **`DeltaReport`** geometric and architectural verification payload.

```mermaid
flowchart TB
    subgraph Frontends["Four Deterministic Input Frontends"]
        UX_RH["Rhino Command Bar\nAliases · @dx,dy,dz · @len<deg"]
        UX_SU["SketchUp Direct UX\n1-Key R->P · Inference · Retro VCB"]
        VOICE["Bilingual ZH/EN Voice\nPoint & Speak · Deictic Binding"]
        MCP["MCP JSON-RPC 2.0 & CLI\n24 Typed Tools · Headless / Stdio"]
    end

    subgraph CarbonCore["Carbon Core Crates (f64, Z-Up, mm)"]
        FSM["mrarch-ux\nInteractionFsm & VCB Replay"]
        DOMAIN["mrarch-domain\nBIM-Lite · Op::Batch · Takeoff & Sanity"]
        DELTA["DeltaReport Verifier\nBBox · GFA/WWR Delta · Diagnostics"]
        JSON[".mrarch.json\nAtomic Temp-Write + fsync + Rename"]
    end

    subgraph PeerSeams["Clean Peer Subsystem Seams"]
        ASTRA["Astra 6.3 Crates\nmrarch-kernel · mrarch-graph · mrarch-dxf"]
        NEON["Neon Crates\nmrarch-npr (64px Grid) · wgpu RTE Viewport"]
    end

    UX_RH --> FSM
    UX_SU --> FSM
    VOICE --> FSM
    FSM --> DOMAIN
    MCP --> DOMAIN
    DOMAIN <--> ASTRA
    DOMAIN --> DELTA
    DOMAIN --> JSON
    DOMAIN --> NEON
    JSON -. "kqueue/FSEvents (nonce-filtered)" .-> NEON
```

### Parallel-Safe Workspace Crate Ownership

| Crate | Owner | Responsibility | Key Dependencies |
| :--- | :--- | :--- | :--- |
| `mrarch-domain` | **Carbon** | BIM-Lite schema, `EntityId`, `DomainOp` / `Op::Batch` undo-redo, quantity takeoff, sanity validator, `DeltaReport`, atomic `.mrarch.json` I/O | `glam` (`DVec2`/`DVec3`), `serde`, `serde_json`, `uuid` |
| `mrarch-ux` | **Carbon** | Headless-testable `InteractionFsm`, Rhino command lexer/autocomplete, coordinate & VCB grammar, SketchUp inference & push-pull promoter, Gumball | `mrarch-domain`, `glam` |
| `mrarch-voice` | **Carbon** | Bilingual ZH/EN UTF-8 parser, Chinese numeral/unit normalizer, deictic & cardinal wall binder, clarification state, macOS STT/TTS adapters | `mrarch-domain`, `mrarch-ux`, `unicode-normalization` |
| `mrarch-mcp` | **Carbon** | MCP `2025-06-18` / `2024-11-05` JSON-RPC 2.0 server, `HeadlessDispatcher`, `StdioTransport`, 24 tools, resources, prompts, `McpExtensionHost` | `mrarch-domain`, `mrarch-ux`, `mrarch-voice`, `tokio` |
| `mrarch-cli` | **Carbon** | Unified CLI (`mrarch mcp`, `exec`, `voice`, `takeoff`, `render`, `export-dxf`) | `mrarch-mcp`, `clap` |
| `mrarch-kernel` / `graph` / `dxf` | **Astra 6.3** | `f64` B-Rep/boolean kernel, HLR `Make2D`, Grasshopper-like DAG evaluator, AutoCAD DXF writer | Consumed via Carbon's pure kernel/graph/export traits |
| `mrarch-npr` / `viewport` / `app` | **Neon** | Real-time "三渲二" NPR pipeline, `wgpu` Relative-To-Eye (`f64 -> f32`) viewport, HUD chrome, live `.mrarch.json` file watcher | Subscribes to `Arc<SceneSnapshot>` & `TransientOverlay` |

---

## 1. Dual-Speed UX: Unifying Rhino Command Efficiency + SketchUp Direct Manipulation (`mrarch-ux`)

### 1.1 Resolving the Rhino vs. SketchUp Input Paradox

A naive hybrid CAD UI immediately breaks on three classic collisions:
1. **Prefix collision**: SketchUp expects single-key `R` to draw a Rectangle on keydown *without* `Enter`, whereas Rhino expects `R` to start multi-letter aliases `REC`, `RF`, `RM`, `RO`, `REDO` committed by `Enter`/`Space`.
2. **Retroactive VCB vs. next-tool collision**: After clicking two corners of a rectangle, SketchUp accepts `6000,4000 Enter` to resize the *already-created* geometry, OR single-key `P` to switch immediately into Push-Pull, OR `300mm` where suffix `'m'` must not trigger `Move`.
3. **Arrow-key collision**: SketchUp uses `→ / ← / ↑` to lock `X / Y / Z` axes in 3D, whereas a focused Command Bar uses arrows for caret navigation and history.

Carbon solves all three deterministically inside one pure, clock-free **`InteractionFsm`**:

1. **Zero-Latency `ToolArmed(pts = 0)` + Pre-Click Alias Promotion**:
   - Pressing a 1-key direct shortcut (`R`, `P`, `L`, `M`) in `Idle` immediately transitions to `ToolArmed { tool, echo, points_picked: 0 }` (0 ms latency: hover inference and cursor preview activate on the very next frame).
   - If the user **clicks in the viewport**, Point 1 is committed immediately (`ActiveGesture`), delivering pure SketchUp 1-key speed.
   - If the user **presses `Enter` or `Space`** before clicking, `ToolArmed` confirms into `ActiveTool(tool)`—so Rhino muscle memory (`R` + `Enter`, `M` + `Enter`) works identically.
   - If the user **types a second alphabetic character** *before* clicking Point 1 (e.g., `R` followed by `E`, `F`, `M`, or `O`; `M` followed by `A`), `ToolArmed(pts = 0)` has committed zero state and **deterministically promotes** to `CommandTyping { buffer: "RE" }`, showing autocomplete hints (`REC`, `REDO`) in the persistent top Command Bar.
2. **Digit-Gated `RetroVcbReady` Post-Commit State**:
   - Completing a parametric gesture (`Rect`, `PushPull`, `Wall`, `Box`, `Move`, `Rotate`, `Offset`) commits an `Op::Batch` tagged with a `RetroToken` and enters `RetroVcbReady { token, schema }`.
   - Any **numeric lead character** (`0..=9`, `+`, `-`, `.`) transitions into `RetroVcbTyping`, where unit suffixes (`mm`, `cm`, `m`, `deg`) are parsed inside the VCB lexer (so trailing `m` in `2.4m` or `300mm` never leaks to `Move`). Pressing `Enter` atomically rolls back `token` and re-executes the operation with exact dimensions—repeatable arbitrarily many times as a single undo entry.
   - Any **alphabetic lead character** (e.g., `P` after `R`, or `W` for `WA`) when the VCB buffer is empty immediately seals `token` and transitions straight to `ToolArmed(PushPull)` or `CommandTyping("W")`.
3. **Explicit Focus Arbitration for Arrow Keys**:
   - Arrow keys route to text caret/history **only** when `CommandBarFocused` was entered via explicit click/`Cmd+K`/`/` or multi-letter `CommandTyping`. During any 3D point pick or gesture (`ToolArmed`, `ActiveTool`, `ActiveGesture`, `GumballDrag`), `→ / ← / ↑ / ↓` unconditionally lock 3D inference axes.

### 1.2 Deterministic `InteractionFsm` State Diagram & Rust Definition

```mermaid
stateDiagram-v2
    [*] --> Idle: Launch / Esc

    Idle --> HoverSelect: PointerMove (sub-element hit-test)
    HoverSelect --> Idle: PointerLeave
    HoverSelect --> GumballDrag: Drag Gumball Handle
    HoverSelect --> Idle: Click (Update SelectionSet)

    Idle --> ToolArmed: 1-Key (R, P, L, M)
    HoverSelect --> ToolArmed: 1-Key (R, P, L, M)
    Idle --> CommandTyping: Non-1-Key Alpha (W, D, S, C, B, U...) or '/' or Cmd+K

    ToolArmed --> CommandTyping: 2nd Alpha Key (while pts == 0, e.g. R->RO, R->REC, M->MAKE2D)
    ToolArmed --> ActiveTool: Enter / Space (Rhino confirm)
    ToolArmed --> ActiveGesture: Viewport Click Pt 1 (SketchUp instant start)

    CommandTyping --> ActiveTool: Enter / Space (Alias match -> tool needs pts)
    CommandTyping --> Idle: Enter / Space (Immediate command: UNDO, REDO, DEL, MAKE2D)
    CommandTyping --> Idle: Esc

    ActiveTool --> ActiveGesture: Viewport Click Pt 1 or @coord Enter
    ActiveGesture --> ActiveGesture: Arrow Keys (Lock X/Y/Z/Normal) or Mid-Gesture VCB/Coord
    ActiveGesture --> RetroVcbReady: Final Click or Mid-Gesture VCB Enter (Commits Op::Batch)
    GumballDrag --> RetroVcbReady: PointerUp or Click-Handle Numeric Enter (Commits Op::Batch)

    RetroVcbReady --> RetroVcbTyping: Lead Digit / '-' / '.' (e.g. '6', '3', '2')
    RetroVcbTyping --> RetroVcbReady: Enter (Atomic Rollback + Replay Op::Batch)
    RetroVcbReady --> ToolArmed: 1-Key (e.g. R -> P instant Push-Pull!)
    RetroVcbReady --> CommandTyping: Alpha Prefix (e.g. WA, WIN)
    RetroVcbReady --> Idle: Space / Esc / Selection Click

    Idle --> VoiceCapture: Alt+Space (Hold) or Cmd+Shift+V
    HoverSelect --> VoiceCapture: Alt+Space (Snapshots Hover + Selection at t0)
    VoiceCapture --> VoiceDisambiguate: Transcript Ambiguous
    VoiceCapture --> RetroVcbReady: Transcript Unambiguous (Commits Op::Batch)
    VoiceDisambiguate --> RetroVcbReady: User Clarifies (Voice / Click / 1..N)
```

```rust
/// Deterministic, clock-free UX state machine (`crates/mrarch-ux/src/fsm.rs`).
#[derive(Debug, Clone, PartialEq)]
pub enum InteractionState {
    /// Mode-less SketchUp/Rhino selection with sub-element hover highlight & Gumball.
    Idle {
        hover: Option<HoverTarget>,
    },
    /// 1-key SketchUp tool armed at 0 picked points; promotes to `CommandTyping` on 2nd letter.
    ToolArmed {
        tool: DirectToolKind, // Rect | PushPull | Line | Move
        cmd_echo: char,
        hover_inference: Option<SnapResult>,
        axis_lock: AxisLock,
    },
    /// Persistent top Rhino Command Bar accumulating alias, command options, or coordinates.
    CommandTyping {
        buffer: String,
        caret_char_idx: usize,
        suggestions: Vec<AliasSuggestion>,
        explicit_bar_focus: bool,
    },
    /// Rhino/SketchUp tool awaiting first point or target selection.
    ActiveTool {
        tool: ToolSpecState,
        axis_lock: AxisLock,
        coord_buffer: String,
    },
    /// Multi-point or continuous drag gesture in progress (previewing transient geometry).
    ActiveGesture {
        gesture: GestureState,
        origin_mm: DVec3,
        current_mm: DVec3,
        axis_lock: AxisLock,
        inference_lock: bool, // Shift held
        vcb_buffer: String,
        preview_tx: TransactionId,
    },
    /// Rhino Gumball handle drag or click-to-type numeric transform.
    GumballDrag {
        handle: GumballHandle, // TranslateAxis(Axis3) | TranslatePlane(Plane2) | RotateArc(Axis3) | Scale(Axis3)
        anchor_mm: DVec3,
        duplicate_on_commit: bool, // Alt held
        numeric_popup: Option<String>,
        preview_tx: TransactionId,
    },
    /// Post-commit window enabling SketchUp retroactive VCB dimension entry (`300mm`, `6000,4000`).
    RetroVcbReady {
        retro_token: RetroToken,
        vcb_schema: VcbInputKind, // Length | Size2D | Size3D | AngleDeg | PitchDeg
    },
    /// Actively typing into bottom-right VCB to replay the `retro_token` transaction.
    RetroVcbTyping {
        retro_token: RetroToken,
        vcb_schema: VcbInputKind,
        buffer: String,
    },
    /// Bilingual "Point & Speak" voice capture with frozen t0 spatial context.
    VoiceCapture {
        context_t0: VoiceContextSnapshot,
        partial_transcript: String,
    },
    /// Pending 1-turn clarification when voice target or unit is ambiguous.
    VoiceDisambiguate {
        pending_intent: PendingVoiceIntent,
        options: Vec<DisambiguationCandidate>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisLock {
    None,
    CPlaneX,        // Right Arrow (→) — Red
    CPlaneY,        // Left Arrow  (←) — Green
    CPlaneZ,        // Up Arrow    (↑) — Blue
    SurfaceNormal,  // Down Arrow  (↓) cycle 1 — Magenta
    ParallelToEdge(EntityId, u32),      // Down Arrow cycle 2
    PerpendicularToEdge(EntityId, u32), // Down Arrow cycle 3
}
```

### 1.3 Complete Zero-Conflict Keyboard Shortcut & Rhino Alias Table

All aliases are **case-insensitive** (`wa` == `WA`). Single-key triggers fire only when `Modifiers == NONE` and state is `Idle` or `RetroVcbReady`.

| Input / Shortcut | Execution Mode | Target Command / Action | Conflict Resolution Rule |
| :--- | :--- | :--- | :--- |
| `R` | 1-Key Instant (`ToolArmed`) | **Rectangle** on active CPlane or hovered Face | Click commits Pt 1; typing `E`/`F`/`M`/`O` before Pt 1 promotes to `REC`/`RF`/`RM`/`RO`/`REDO`. |
| `P` | 1-Key Instant (`ToolArmed`) | **Push-Pull** face extrude / through-wall punch | Click/hover face starts normal push-pull; 2nd letter promotes to `PP`/`PLAN`. |
| `L` | 1-Key Instant (`ToolArmed`) | **Line / Polyline** drafting guide | Click commits Pt 1; typing `A` before Pt 1 promotes to `LA` (Layers). |
| `M` | 1-Key / Rhino Alias | **Move** entities (`BasePt -> TargetPt`) | Works both as 1-key `M`+Click and Rhino `M`+`Enter`; typing `A` promotes to `MAKE2D`. |
| `WA` + `Enter`/`Space` | Rhino Command Alias | **Wall** (`Wall` chain on active Story) | `'W'` enters `CommandTyping("W")`; autocomplete prioritizes `WA`, `WIN`. |
| `REC` + `Enter`/`Space` | Rhino Command Alias | **Rectangle** (2-point or 3-point) | Promoted from `ToolArmed('R')` on `'E'`, `'C'`. |
| `WIN` + `Enter`/`Space` | Rhino Command Alias | **Window** (hosted parametric opening) | Snaps along hovered `Wall` baseline with live `u_offset_mm` & sill readout. |
| `DR` + `Enter`/`Space` | Rhino Command Alias | **Door** (hosted opening, `sill = 0`) | `Tab` flips `DoorSwing` hand/side before click confirmation. |
| `ARCH` + `Enter`/`Space` | Rhino Command Alias | **Archway** (hosted cased/arched opening) | Accepts VCB `width,height,arch_rise` (e.g. `1200,2400,600`). |
| `SL` + `Enter`/`Space` | Rhino Command Alias | **Slab** (closed loop or pick-walls auto-trace) | `'S'` enters `CommandTyping("S")`; disambiguates `SL`, `ST`, `SEL`, `SEC`. |
| `COL` + `Enter`/`Space` | Rhino Command Alias | **Column** (`Rect` / `Circular` / `HSection`) | Places on Story datum; VCB accepts `600,600` section resize retroactively. |
| `RF` + `Enter`/`Space` | Rhino Command Alias | **Roof** (`Flat` / `Shed` / `Gable` / `Hip`) | Promoted from `ToolArmed('R')` on `'F'`; VCB accepts slope e.g. `30deg`. |
| `ST` + `Enter`/`Space` | Rhino Command Alias | **Stair** (Blondel-solver parametric stair) | Auto-solves optimal `riser_count` for active Story-to-Story rise. |
| `RM` + `Enter`/`Space` | Rhino Command Alias | **Room** (`AutoEnclosed` flood-fill or polygon) | Promoted from `ToolArmed('R')` on `'M'`. |
| `BOX` + `Enter`/`Space` | Rhino Command Alias | **DirectSolid::Box** (base rect + height) | VCB accepts `6000,4000,3300` 3-tuple. |
| `RO` + `Enter`/`Space` | Rhino Command Alias | **Rotate** around CPlane Z or Gumball axis | Promoted from `ToolArmed('R')` on `'O'`; VCB accepts degrees (`45`, `-90deg`). |
| `OF` + `Enter`/`Space` | Rhino Command Alias | **Offset** face loop or wall baseline | Retroactive VCB accepts offset distance (`200mm`). |
| `DEL` / `Backspace` | Key or Rhino Alias | **Delete** selected entities | Cascades cleanly to hosted openings; no-op when editing text buffer (deletes char). |
| `SEL` + `Enter`/`Space` | Rhino Command Alias | **Select** filter (`SEL WALL`, `SEL LAYER ...`) | Supports type, story, layer, and cardinal orientation predicates. |
| `SEC` + `Enter`/`Space` | Rhino Command Alias | **SectionPlane** live cut activation/gizmo | Creates or toggles live architectural plan/section cut plane. |
| `MAKE2D` + `Enter` | Rhino Command Alias | **Make2D** 3D-to-2D HLR vector projection | Projects visible, hidden, and section-cut curves onto `A-MAKE2D::*` layers. |
| `CP` / `CPLANE` | Rhino Command Alias | **CPlane** (`Top`, `Front`, `Right`, `Face`, `3Pt`) | `CP FACE` aligns CPlane instantly to any sloped roof or angled wall face. |
| `LA` + `Enter`/`Space` | Rhino Command Alias | **Layer** hierarchy command / panel focus | Toggles/creates `Parent::Child` layers. |
| `UNDO` / `Cmd+Z` | Alias or System Key | **Undo** top `Op::Batch` transaction | Reverts active preview first if mid-gesture, else pops undo stack. |
| `REDO` / `Cmd+Shift+Z` | Alias or System Key | **Redo** last undone `Op::Batch` | Cleared on any new forward `DomainOp` commit. |
| `→` / `←` / `↑` / `↓` | Axis Lock Keys | Lock **X** (`→`), **Y** (`←`), **Z** (`↑`), **Normal/Edge** (`↓`) | Active during all 3D picks/gestures; press same arrow again to unlock. |
| `Shift` (Hold) | Inference Modifier | Lock current hovered inference line/plane | Orthogonal/extension constraint hold; inside Orbit (`MMB`) pans camera. |
| `Alt` (Hold during drag) | Transform Modifier | **Copy-on-Transform** (`Move`, `Rotate`, `Gumball`) | Clones selected entities with fresh `EntityId`s inside one `Op::Batch`. |
| `Alt+Space` (Hold) / `Cmd+Shift+V` | Voice Trigger | **Point & Speak** push-to-talk / toggle listen | Zero alphanumeric hold-timers; snapshots `(hover, selection, camera)` at keydown. |
| `Cmd+K` or `/` | Focus Trigger | Explicitly focus top **Command Bar** | Enables arrow-key history/autocomplete browsing without viewport interference. |
| `Esc` | Universal Cancel | Cancel text/gesture $\to$ clear selection $\to$ `Idle` | Rolls back uncommitted `preview_tx` cleanly with zero residual state. |

### 1.4 Coordinate Grammar, VCB Dimension Grammar & Through-Wall Hole Punching

#### Formal EBNF Input Grammar (Canonical Output: `f64` `mm` in Right-Handed Z-Up)

```ebnf
input_expr     := coord_expr | vcb_expr ;

(* Rhino Coordinate Grammar — resolved in active CPlane unless prefixed with 'w'/'W' *)
coord_expr     := world_prefix? scalar "," scalar ("," scalar)?          (* Absolute XYZ or XY, z=0 *)
                | "@" scalar "," scalar ("," scalar)?                    (* Relative Cartesian @dx,dy[,dz] *)
                | "@" length "<" angle_deg ("," scalar)? ;               (* Relative Polar @len<deg[,dz] *)
world_prefix   := "w" | "W" ;

(* SketchUp VCB Dimension Grammar — scalar, 2D pair, 3D triple, or slope/angle *)
vcb_expr       := length                                                 (* e.g. 300mm, 2.4m, -150 *)
                | opt_length "," opt_length ("," opt_length)?            (* e.g. 6000,4000 or ,4000 keep-X *)
                | number ("deg" | "°" | "%") ;                           (* Roof pitch / rotation angle *)

opt_length     := length? ;
scalar         := signed_number unit_suffix? ;
length         := signed_number unit_suffix? ;
angle_deg      := signed_number ("deg" | "°")? ;
unit_suffix    := "mm" | "cm" | "dm" | "m" ;                             (* Default unit when omitted: mm *)
```

- **CPlane Transform**: Every `CPlane` stores double-precision `{ origin: DVec3, x_axis: DVec3, y_axis: DVec3, z_axis: DVec3 }` with `z_axis = x_axis.cross(y_axis)` orthonormalized to $< 10^{-12}$. Relative `@dx,dy,dz` evaluates to:
  $$\mathbf{p}_{\text{world}} = \mathbf{p}_{\text{last}} + \Delta x\,\hat{\mathbf{u}}_x + \Delta y\,\hat{\mathbf{u}}_y + \Delta z\,\hat{\mathbf{u}}_z$$
  Relative polar `@L<θ,dz` evaluates $\Delta x = L \cos(\theta \cdot \frac{\pi}{180})$, $\Delta y = L \sin(\theta \cdot \frac{\pi}{180})$ in `f64`.

#### Command Bar Autocomplete, Mode-less Hover & SketchUp Inference Snap Engine

- **Persistent Top Command Bar Autocomplete**: Every keystroke in `ToolArmed` or `CommandTyping` ranks `AliasRegistry` entries in $< 0.05\;\text{ms}$ by tuple `(exact_alias_match, alias_prefix_match, command_name_prefix, recent_mru_rank, lexicographical)`, rendering inline ghost completion + top-5 pill hints (`WA -> Wall`, `WIN -> Window`). `Tab` accepts the top completion without executing; `Enter`/`Space` executes.
- **Mode-less Hover & Inference Snap Priority** (screen-space pick radius `8.0 px`, DPI-scaled, `Shift` locks active inference):
  1. `Endpoint` / `Corner` (`0.0 mm` exact vertex) & `OpeningCenter`
  2. `Midpoint` ($t = 0.5$) & `ArcCenter`
  3. `VirtualIntersection` (2D/3D ray-ray intersection of active CPlane or hovered reference guides; `400 ms` hover-dwell registers up to 2 temporary `FromPoint` reference pins)
  4. `AxisAligned` (`+X` Red, `+Y` Green, `+Z` Blue) & `Parallel` / `Perpendicular` to last hovered wall/edge (Magenta)
  5. `OnEdge` $\to$ `OnFace` (auto-orienting temporary drawing plane for `R`, `WIN`, `DR`) $\to$ `CPlaneGrid`.

#### SketchUp `R` $\to$ `P` Face-Normal Push-Pull & Semantic Through-Wall Hole Punching

When the user draws a rectangle (`R`) on a `Wall` face $\mathcal{F}_{\text{front}}$ and push-pulls (`P`) inward along $-\hat{\mathbf{n}}_{\text{front}}$ by signed travel $d$:
1. **Inference Magnetic Snap**: The inference engine automatically adds a high-priority snap target at $d = T_{\text{wall}}$ (the opposing parallel face $\mathcal{F}_{\text{back}}$ of `host_wall`).
2. **Through-Wall Semantic Promotion (`|d - T_wall| <= 0.05 mm`)**:
   - Instead of shattering the parametric `Wall` into an uneditable triangle mesh, Carbon projects the 2D rectangle $[u_{\min}, u_{\max}] \times [z_{\min}, z_{\max}]$ onto `host_wall`'s local baseline frame:
     - $W = u_{\max} - u_{\min}$, $H = z_{\max} - z_{\min}$, $u_{\text{center}} = \frac{u_{\min} + u_{\max}}{2}$, $\text{sill} = z_{\min} - Z_{\text{wall\_base}}$.
   - **Rule**: If $\text{sill} \le 5.0\;\text{mm}$, promotes to a parametric hosted **`OpeningKind::Archway { arch_rise_mm: 0.0 }`** (`sill = 0.0`); if $\text{sill} > 5.0\;\text{mm}$, promotes to a hosted **`OpeningKind::Window`** (or cased wall opening) on `host_wall_id`!
   - If applied to a `DirectSolid` (non-BIM massing block) where opposing face $\mathcal{F}_{\text{back}}$ has $\hat{\mathbf{n}}_{\text{front}} \cdot \hat{\mathbf{n}}_{\text{back}} \le -1.0 + 10^{-7}$ and $|d - d_{\text{opposite}}| \le 0.05\;\text{mm}$, dispatches `GeometryKernel::boolean_subtract_prism` with `eps_overcut = 0.1 mm` to punch a clean manifold 2-manifold hole with zero coplanar z-fighting slivers.

---

## 2. BIM-Lite Semantic Domain Schema (`mrarch-domain`)

### 2.1 Core Rust Entity Schema (`f64`, Z-Up, `mm`)

Zero legacy IFC bloat: 10 concrete domain concepts cover 95% of schematic-to-DD architectural design while keeping every coordinate directly inspectable by humans and LLMs.

```rust
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Strongly-typed, deterministic prefix IDs (e.g. "sty_1f", "wal_0001", "win_0004") for LLM readability.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EntityId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StoryId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LayerId(pub String);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: String, // "1.0.0" (SemVer)
    pub revision: u64,
    pub writer_nonce: Uuid,     // Self-write suppression token for live file-watch
    pub name: String,
    pub north_angle_deg: f64,   // CCW from +Y; 0.0 => +Y=North, +X=East, -Y=South, -X=West
    pub stories: Vec<Story>,    // Sorted ascending by elevation_mm
    pub active_story_id: StoryId,
    pub layers: Vec<Layer>,     // Hierarchical via parent_id ("A-WALL::EXTERIOR")
    pub active_cplane: CPlane,
    pub named_cplanes: BTreeMap<String, CPlane>,
    pub section_planes: Vec<SectionPlane>,
    pub entities: BTreeMap<EntityId, BimEntity>, // BTreeMap guarantees canonical Git diffs
    #[serde(default, flatten)]
    pub forward_compat_extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Story {
    pub id: StoryId,
    pub name: String,                  // e.g. "1F", "2F", "RF"
    pub elevation_mm: f64,             // Z datum relative to Project ±0.000
    pub floor_to_floor_height_mm: f64, // e.g. 3300.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String, // Leaf segment; full path resolved via parent_id ("A-WALL::EXTERIOR")
    pub parent_id: Option<LayerId>,
    pub visible: bool,
    pub locked: bool,
    pub color_srgba: [u8; 4],
    pub lineweight_mm: f64, // AutoCAD DXF plot thickness (e.g. 0.35 for cut walls, 0.18 glazing)
    pub linetype: String,   // "CONTINUOUS", "HIDDEN", "DASHED", "CENTER"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BimEntity {
    Wall(Wall),
    Opening(Opening),
    Slab(Slab),
    Column(Column),
    Roof(Roof),
    Stair(Stair),
    Room(Room),
    DirectSolid(DirectSolid),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HeightSpec {
    /// Parametric datum link: top Z = top_story.elevation_mm + top_offset_mm
    /// (if top_story_id is None, uses host story's elevation_mm + floor_to_floor_height_mm + top_offset_mm).
    StoryBound { top_story_id: Option<StoryId>, top_offset_mm: f64 },
    Fixed { height_mm: f64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wall {
    pub id: EntityId,
    pub story_id: StoryId,
    pub layer_id: LayerId,
    pub start_mm: DVec2,
    pub end_mm: DVec2,
    pub thickness_mm: f64,
    pub justification: WallJustification, // Centerline | ExteriorFace | InteriorFace
    pub base_offset_mm: f64,
    pub height_spec: HeightSpec,
    pub is_exterior: bool,
    pub structural: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opening {
    pub id: EntityId,
    pub host_wall_id: EntityId, // Parametric dependency on Wall
    pub layer_id: LayerId,
    pub u_offset_mm: f64,       // Distance along host wall baseline from start_mm to opening center
    pub sill_height_mm: f64,    // Relative to host wall base Z (0.0 for Door / floor Archway)
    pub width_mm: f64,
    pub height_mm: f64,
    pub spec: OpeningKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "opening_type", rename_all = "snake_case")]
pub enum OpeningKind {
    Window { frame_width_mm: f64, mullion_cols: u8, mullion_rows: u8 },
    Door { swing: DoorSwing, glazed_fraction: f64 }, // SingleLeft | SingleRight | Double | Sliding
    Archway { arch_rise_mm: f64 },                   // 0.0 = flat cased opening; width/2 = semicircular
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slab {
    pub id: EntityId,
    pub story_id: StoryId,
    pub layer_id: LayerId,
    pub outer_loop_mm: Vec<DVec2>,      // CCW planar polygon
    pub void_loops_mm: Vec<Vec<DVec2>>, // CW interior openings (stairwells, shafts)
    pub top_offset_mm: f64,             // Top surface Z = story.elevation_mm + top_offset_mm
    pub thickness_mm: f64,              // Extruded downward [-thickness_mm, 0]
    pub usage: SlabUsage,               // Floor | Balcony { gfa_factor: f64 } | Canopy { counts_in_gfa: bool }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Column {
    pub id: EntityId,
    pub story_id: StoryId,
    pub layer_id: LayerId,
    pub center_mm: DVec2,
    pub rotation_deg: f64,
    pub profile: ColumnProfile, // Rect { width_mm, depth_mm } | Circular { diameter_mm } | HSection { .. }
    pub base_offset_mm: f64,
    pub height_spec: HeightSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Roof {
    pub id: EntityId,
    pub story_id: StoryId,
    pub layer_id: LayerId,
    pub footprint_mm: Vec<DVec2>,
    pub base_offset_mm: f64,
    pub thickness_mm: f64,
    pub overhang_mm: f64,
    pub form: RoofForm, // Flat { slope_pct } | Shed { slope_deg, low_edge } | Gable { slope_deg, ridge_edge } | Hip { slope_deg }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stair {
    pub id: EntityId,
    pub base_story_id: StoryId,
    pub top_story_id: Option<StoryId>,
    pub explicit_total_rise_mm: Option<f64>,
    pub layer_id: LayerId,
    pub origin_mm: DVec2,
    pub direction_deg: f64,
    pub layout: StairLayout, // Straight | LShaped { landing_mm, turn } | UShaped { landing_mm, gap_mm, turn }
    pub flight_width_mm: f64,
    pub riser_count: u32,
    pub tread_depth_mm: f64,
    pub waist_thickness_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: EntityId,
    pub story_id: StoryId,
    pub layer_id: LayerId,
    pub number: String,
    pub name: String,
    pub program: String, // "living", "bedroom", "office", "circulation", "bath", ...
    pub boundary: RoomBoundary, // AutoEnclosed { seed_mm: DVec2 } | Explicit { outer_mm: Vec<DVec2>, holes_mm: Vec<Vec<DVec2>> }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectSolid {
    pub id: EntityId,
    pub story_id: Option<StoryId>,
    pub layer_id: LayerId,
    pub tag: Option<String>,
    pub geom: DirectSolidGeom, // Extrusion { cplane, outer_mm, voids_mm, depth_mm } | Box { cplane, size_mm } | KernelBRep { asset_id }
}
```

### 2.2 Exact Quantity Takeoff Formulas & Architectural Sanity Checks

All geometric accumulations execute in **`f64` $\text{mm}^2$** and convert to $\text{m}^2$ strictly by multiplying by $10^{-6}$ at report generation.

1. **Planar Polygon Net Area (Shoelace Formula)**:
   For simple polygon $P = [(x_0, y_0), \dots, (x_{n-1}, y_{n-1})]$:
   $$A_{\text{loop}}(P) = \frac{1}{2}\left|\sum_{i=0}^{n-1}\left(x_i y_{(i+1)\bmod n} - x_{(i+1)\bmod n} y_i\right)\right|\quad[\text{mm}^2]$$
   With interior void loops $\{V_1, \dots, V_m\}$:
   $$A_{\text{poly}}\left(P, \{V_k\}\right) = \max\!\left(0.0,\; A_{\text{loop}}(P) - \sum_{k=1}^{m} A_{\text{loop}}(V_k)\right)$$

2. **Gross Floor Area (GFA / 总建筑面积)**:
   For each story $s \in \text{Stories}$ and its slabs $\mathcal{S}_s$:
   $$\text{GFA}_s = 10^{-6} \sum_{\sigma \in \mathcal{S}_s} \alpha_{\text{gfa}}(\sigma)\cdot A_{\text{poly}}\!\left(\sigma.\text{outer\_loop},\; \sigma.\text{void\_loops}\right)\quad[\text{m}^2], \qquad \text{GFA}_{\text{total}} = \sum_{s} \text{GFA}_s$$
   where $\alpha_{\text{gfa}}(\text{Floor}) = 1.0$, $\alpha_{\text{gfa}}(\text{Balcony}\{f\}) = f$ (default `0.5` covered / `1.0` enclosed), and $\alpha_{\text{gfa}}(\text{Canopy}\{\text{false}\}) = 0.0$.

3. **Net Room Area (室内净面积) & Space Efficiency**:
   Given room $r$'s resolved interior wall-face polygon $P_r$ on story $s$ and structural columns $\mathcal{C}_s$:
   $$A_{\text{room,net}}(r) = 10^{-6}\left(A_{\text{poly}}(P_r) - \sum_{c \in \mathcal{C}_s} A_{\text{boolean\_intersect}}\big(P_r,\; \text{Footprint}(c)\big)\right)\quad[\text{m}^2]$$
   Building area efficiency ratio: $\eta = \left(\sum_r A_{\text{room,net}}(r)\right) / \text{GFA}_{\text{total}}$.

4. **Opening Exact Area, Gross Wall Area & Net Wall Area**:
   For wall $w$ with baseline length $L_w = \|\mathbf{p}_{\text{end}} - \mathbf{p}_{\text{start}}\|_2$ and resolved height $H_w$:
   - Rectangular `Window` or `Door` ($h_{\text{arch}} = 0$): $A_{\text{open}}(o) = W_o \cdot H_o$.
   - `Archway` with circular segmental arch rise $h_{\text{arch}} \in (0,\; W_o/2]$ and chord $W_o$: radius $r = \frac{h_{\text{arch}}}{2} + \frac{W_o^2}{8 h_{\text{arch}}}$, rectangular jamb height $H_{\text{jamb}} = H_o - h_{\text{arch}}$:
     $$A_{\text{open}}(o) = W_o H_{\text{jamb}} + \left[r^2 \arcsin\!\left(\frac{W_o}{2r}\right) - \frac{W_o}{2}(r - h_{\text{arch}})\right]$$
   - Clipped against wall bounds $[0, L_w] \times [0, H_w]$:
     $$A_{\text{wall,gross}}(w) = 10^{-6}\,L_w H_w,\qquad A_{\text{wall,net}}(w) = 10^{-6}\max\!\left(0.0,\; L_w H_w - \sum_{o \in \mathcal{O}_w} A_{\text{open}}^{\text{clipped}}(o)\right)\quad[\text{m}^2]$$

5. **Window-to-Wall Ratio (WWR / 窗墙比)** (Per Cardinal Orientation $d \in \{\text{N, E, S, W}\}$ & Global):
   Each exterior wall's outward unit normal $\hat{\mathbf{n}}_{\text{out}}$ (right-hand perpendicular to `end - start` adjusted for justification) is transformed by `north_angle_deg` into compass azimuth $\psi \in [0^\circ, 360^\circ)$ and bucketed into $\text{N } [315^\circ,45^\circ)$, $\text{E } [45^\circ,135^\circ)$, $\text{S } [135^\circ,225^\circ)$, $\text{W } [225^\circ,315^\circ)$:
   $$\text{WWR}_d = \frac{\sum_{w \in \mathcal{W}_{\text{ext},d}} \sum_{o \in \mathcal{O}_w} \gamma_{\text{fen}}(o)\,A_{\text{open}}(o)}{\sum_{w \in \mathcal{W}_{\text{ext},d}} L_w H_w}$$
   where $\gamma_{\text{fen}}(\text{Window}) = 1.0$, $\gamma_{\text{fen}}(\text{Door}\{f_{\text{glaze}}\}) = f_{\text{glaze}}$, $\gamma_{\text{fen}}(\text{Archway}) = 0.0$. Both envelope opening `wwr` and net glass `visible_glazing_area_m2` (deducting `frame_width_mm`) are reported.

6. **Blondel Stair Comfort & Code Rules**:
   With story-to-story total rise $H_{\text{tot}}$ and riser count $N_R \ge 2$, individual riser height is $R = H_{\text{tot}} / N_R$ and tread depth is $T$:
   $$B_{\text{Blondel}} = 2R + T \in [590.0,\; 650.0]\;\text{mm}\quad(\text{optimal target } 620.0\;\text{mm})$$
   Enforced architectural limits:
   - Comfort riser/tread: $R \in [140.0,\; 175.0]\;\text{mm}$ (hard error outside $[100.0,\; 200.0]\;\text{mm}$), $T \in [260.0,\; 340.0]\;\text{mm}$ (hard error $< 220.0\;\text{mm}$), flight clear width $W_{\text{flight}} \ge 900.0\;\text{mm}$.
   - Auto-Blondel solver (`auto_blondel: true`): picks $N_R = \operatorname{argmin}_{n \ge 2} |(2 H_{\text{tot}}/n + T_{\text{pref}}) - 620.0|$ subject to $H_{\text{tot}}/n \le 175.0\;\text{mm}$, then solves $T = \operatorname{clamp}(620.0 - 2R,\; 260.0,\; 320.0)$.

7. **Deterministic Sanity Validator Rules** (run automatically on every commit into `DeltaReport.sanity_warnings`):
   - `ERR_OPENING_WIDER_THAN_WALL`: $u_o - W_o/2 < -10^{-4}$ or $u_o + W_o/2 > L_w + 10^{-4}$.
   - `WARN_OPENING_NARROW_JAMB`: remaining wall nib $< 100.0\;\text{mm}$ from corner.
   - `ERR_OPENING_TALLER_THAN_WALL`: $\text{sill}_o + H_o > H_w + 10^{-4}$.
   - `ERR_OPENINGS_OVERLAP`: $|u_1 - u_2| < (W_1 + W_2)/2 - 10^{-4}$ and $\max(z_{1,\min}, z_{2,\min}) < \min(z_{1,\max}, z_{2,\max}) - 10^{-4}$ on same `host_wall_id`.
   - `WARN_STAIR_BLONDEL` / `WARN_STAIR_RISER_TREAD`: $2R + T \notin [590, 650]\;\text{mm}$ or $R, T$ out of range.
   - `ERR_STAIR_STORY_ELEVATION_DRIFT`: $|H_{\text{tot}} - (Z_{\text{top}} - Z_{\text{base}})| > 0.5\;\text{mm}$.
   - `WARN_HIGH_FACADE_WWR`: $\text{WWR}_d > 0.70$.
   - `ERR_SELF_INTERSECTING_SLAB` / `WARN_UNENCLOSED_ROOM`.

### 2.3 Minimal `.mrarch.json` Format, Atomic Persistence & Undo/Redo Strategy

#### Minimal `.mrarch.json` Wire Example

```json
{
  "schema_version": "1.0.0",
  "revision": 12,
  "writer_nonce": "0195c8d2-7f40-7b1a-9a12-4c8a91e03f21",
  "name": "Courtyard Studio — 岚·建筑设计",
  "north_angle_deg": 0.0,
  "active_story_id": "sty_1f",
  "stories": [
    { "id": "sty_1f", "name": "1F", "elevation_mm": 0.0, "floor_to_floor_height_mm": 3300.0 },
    { "id": "sty_rf", "name": "RF", "elevation_mm": 3300.0, "floor_to_floor_height_mm": 3000.0 }
  ],
  "layers": [
    { "id": "lay_wall", "name": "A-WALL", "parent_id": null, "visible": true, "locked": false, "color_srgba": [30,30,30,255], "lineweight_mm": 0.35, "linetype": "CONTINUOUS" },
    { "id": "lay_wall_ext", "name": "EXTERIOR", "parent_id": "lay_wall", "visible": true, "locked": false, "color_srgba": [20,20,20,255], "lineweight_mm": 0.50, "linetype": "CONTINUOUS" },
    { "id": "lay_win", "name": "A-GLAZ", "parent_id": null, "visible": true, "locked": false, "color_srgba": [56,142,210,255], "lineweight_mm": 0.18, "linetype": "CONTINUOUS" }
  ],
  "active_cplane": { "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "y_axis": [0.0, 1.0, 0.0], "z_axis": [0.0, 0.0, 1.0] },
  "named_cplanes": {},
  "section_planes": [],
  "entities": {
    "wal_0001": {
      "kind": "wall",
      "id": "wal_0001",
      "story_id": "sty_1f",
      "layer_id": "lay_wall_ext",
      "start_mm": [0.0, 0.0],
      "end_mm": [6000.0, 0.0],
      "thickness_mm": 240.0,
      "justification": "Centerline",
      "base_offset_mm": 0.0,
      "height_spec": { "StoryBound": { "top_story_id": "sty_rf", "top_offset_mm": 0.0 } },
      "is_exterior": true,
      "structural": true
    },
    "win_0001": {
      "kind": "opening",
      "id": "win_0001",
      "host_wall_id": "wal_0001",
      "layer_id": "lay_win",
      "u_offset_mm": 3000.0,
      "sill_height_mm": 900.0,
      "width_mm": 2400.0,
      "height_mm": 1500.0,
      "spec": { "opening_type": "window", "frame_width_mm": 60.0, "mullion_cols": 2, "mullion_rows": 1 }
    }
  }
}
```

#### Atomic Temp-Write + `fsync` + Rename Persistence

To prevent half-written files during concurrent live file-watch by Neon's GPU viewport or power loss:
1. Validate `schema_version` (`major == 1`; preserve unknown minor fields in `forward_compat_extra`).
2. Normalize `-0.0_f64` to `0.0_f64` (reject `NaN` / `±Inf` with `PersistError::NonFiniteFloat`).
3. Write pretty UTF-8 JSON to sibling `<parent>/.<stem>.<pid>.<uuid>.mrarch.tmp`, call `file.sync_all()`, atomically `std::fs::rename(&tmp, &dest)`, and `File::open(parent)?.sync_all()`.

#### Hybrid Inverse-Op + Periodic Structural COW Snapshot Undo/Redo

- **Primary Representation (`Op::Batch`)**: Every user gesture, retroactive VCB replay, voice utterance, or MCP tool call compiles into one `OpEntry { tx_id: Uuid, retro_token: Option<RetroToken>, label: String, ops: Vec<DomainOp> }` where `DomainOp` (`InsertEntity`, `ReplaceEntity { id, before, after }`, `RemoveEntity { id, before }`, `UpsertStory { before, after }`, `UpsertLayer { before, after }`) has a closed-form exact `inverse(&self) -> DomainOp`.
- **Why Hybrid?**: Parametric BIM entities (`Wall`, `Opening`, `Slab`, `Stair`) are $\le 512$ bytes each, making inverse-op memory $< 2\;\text{KB}$ per undo step and undo execution $< 0.1\;\text{ms}$. For heavy `DirectSolid::KernelBRep` boolean chains where Astra's kernel B-Rep assets accumulate, the history manager stores an `Arc`-shared structural COW (`Arc<Project>`) checkpoint every $K = 32$ commits so arbitrary jump-to-revision or crash recovery stays $O(1)$ bounded without duplicating unchanged entities.

---

## 3. Complete AI-Native Interface: MCP JSON-RPC 2.0 + CLI + Bilingual Voice (`mrarch-mcp`, `mrarch-voice`, `mrarch-cli`)

### 3.1 Spec-Compliant MCP Server Architecture (`2025-06-18` & `2024-11-05`)

- **Protocol Negotiation**: Advertises `"2025-06-18"` (supporting typed `structuredContent` + `outputSchema` + tool `annotations`). If an MCP host requests `"2024-11-05"` in `initialize`, `McpSession` locks to `"2024-11-05"` and serializes `DeltaReport` cleanly inside `content: [{ "type": "text", "text": "<json>" }]`.
- **Method Surface**: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`, `resources/templates/list`, `prompts/list`, `prompts/get`.
- **Resources & Prompts**:
  - Resources: `mrarch://project/summary`, `mrarch://project/document`, `mrarch://project/selection`, `mrarch://project/takeoff`, `mrarch://project/layers`, `mrarch://entity/{id}`.
  - Prompts: `architectural_massing_from_brief`, `facade_wwr_study`, `blondel_stair_solver`, `bim_sanity_audit`.
- **Transport Separation**:
  - `HeadlessDispatcher`: Pure Rust state machine taking `JsonRpcMessage` $\to$ `Option<JsonRpcResponse>` with zero I/O sockets—enabling deterministic unit/integration tests at $>10,000$ RPCs/sec.
  - `StdioTransport`: Strict NDJSON over `stdin`/`stdout`; `stdout` is locked exclusively by the RPC writer while all diagnostics go to `stderr`.
  - **Protocol Error vs. Tool Execution Error**: Malformed JSON / unknown method / missing required JSON-Schema key returns JSON-RPC `error` (`-32700`, `-32601`, `-32602`). Architectural domain violations (e.g., placing a `3000 mm` window on a `2000 mm` wall when `strict: true`, or referencing non-existent `wal_9999`) return JSON-RPC `result` with `isError: true` and actionable remediation hints so the LLM agent self-corrects on the next turn.

#### Unified `mrarch-cli` Contract (Zero-Divergence Dispatch over `McpDispatcher`)

`mrarch-cli` wraps the exact same `HeadlessDispatcher` used by MCP, emitting machine-readable JSON (`--json`, returning `DeltaReport` on stdout) or human summaries:
- `mrarch mcp --project <file.mrarch.json>` — starts stdio JSON-RPC 2.0 MCP server (`2025-06-18` / `2024-11-05`) with atomic auto-save on every committed `Op::Batch`.
- `mrarch exec --project <file> "<Rhino macro>" [--json]` — executes Rhino command scripts headlessly (e.g. `mrarch exec -p site.mrarch.json "WA 0,0 @6000,0 @0,4000 C"`).
- `mrarch voice --project <file> "<ZH/EN transcript>" [--listen] [--tts]` — executes one-shot transcript or interactive local macOS Whisper + `say` voice loop.
- `mrarch tool --project <file> <tool_name> --args '<json>'` — invokes any of the 24 MCP tools directly from shell/CI scripts.
- `mrarch takeoff --project <file> [--format json|md]` / `mrarch render` (`64px` grid enforced) / `mrarch export-dxf`.
- **Exit Codes**: `0` success, `2` CLI/schema argument error, `3` architectural sanity violation (under `--strict`), `4` clarifications needed (voice), `5` I/O or atomic lock error.

### 3.2 Full Catalog of 24 Typed MCP Tools & `McpExtensionHost` Trait

Every mutating tool (`Mut = Yes`) commits one `Op::Batch` and returns a **`DeltaReport`**.

| # | Tool Name | Mut | Key Typed JSON-Schema Parameters (Units: `mm`, `deg`) | Description |
| :- | :--- | :-: | :--- | :--- |
| 1 | `mrarch_project_manage` | Yes* | `action: "new"\|"open"\|"save"\|"set_north"\|"undo"\|"redo"`, `path?`, `north_angle_deg?` | Lifecycle, atomic file save/load, site North, undo/redo. |
| 2 | `mrarch_story_upsert` | Yes | `story_id`, `name`, `elevation_mm`, `floor_to_floor_height_mm` | Create/update Story datum; re-solves story-bound walls/columns/stairs. |
| 3 | `mrarch_layer_upsert` | Yes | `path` (`"A-WALL::EXTERIOR"`), `visible?`, `locked?`, `color_srgba?`, `lineweight_mm?`, `linetype?` | Create/update hierarchical CAD/Rhino layers. |
| 4 | `mrarch_cplane_set` | Yes | `preset?: "top"\|"front"\|"right"`, `from_face?: {entity_id, face_idx}`, `three_point?: [p0,px,py]` | Align active working CPlane to world or sloped face. |
| 5 | `mrarch_wall_create` | Yes | `story_id`, `points_mm: [[x,y],...]`, `thickness_mm`, `height_mm?`, `top_story_id?`, `justification?`, `is_exterior?`, `closed?` | Create single wall or closed/open multi-segment wall chain. |
| 6 | `mrarch_opening_place` | Yes | `host_wall_id`, `kind: "window"\|"door"\|"archway"`, `u_offset_mm?`, `u_ratio?`, `width_mm`, `height_mm`, `sill_height_mm?`, `swing?`, `arch_rise_mm?` | Parametrically host Window, Door, or Archway on a Wall. |
| 7 | `mrarch_slab_create` | Yes | `story_id`, `outer_loop_mm`, `void_loops_mm?`, `thickness_mm`, `top_offset_mm?`, `usage?` | Create floor/balcony/canopy slab with optional stairwell voids. |
| 8 | `mrarch_column_place` | Yes | `story_id`, `centers_mm: [[x,y],...]`, `profile`, `rotation_deg?`, `height_spec?` | Place single or structural-grid batch of columns. |
| 9 | `mrarch_roof_create` | Yes | `story_id`, `footprint_mm`, `form: "flat"\|"shed"\|"gable"\|"hip"`, `slope_deg`, `overhang_mm`, `thickness_mm` | Generate parametric flat or pitched roof over footprint. |
| 10 | `mrarch_stair_create` | Yes | `base_story_id`, `top_story_id?`, `origin_mm`, `direction_deg`, `layout`, `flight_width_mm`, `auto_blondel?`, `riser_count?`, `tread_depth_mm?` | Create Straight/L/U stair with Blondel comfort solver. |
| 11 | `mrarch_room_define` | Yes | `story_id`, `name`, `number`, `program`, `seed_point_mm?`, `outer_loop_mm?` | Define room via flood-fill wall enclosure or explicit boundary. |
| 12 | `mrarch_entity_modify` | Yes | `entity_id`, `patch: object` | Type-safe parametric field patch on any existing BIM entity. |
| 13 | `mrarch_solid_create` | Yes | `mode: "extrude"\|"box"`, `cplane?`, `outer_loop_mm?`, `depth_mm?`, `size_mm?`, `story_id?`, `layer_path?` | Direct massing extrusion or box primitive. |
| 14 | `mrarch_face_push_pull` | Yes | `entity_id`, `face_selector` (`"+x"\|"-y"\|"top"\|face_idx`), `distance_mm`, `cutout_rect_uv_mm?` | SketchUp face push-pull & semantic through-wall hole punch. |
| 15 | `mrarch_entity_transform` | Yes | `entity_ids`, `translate_mm?`, `rotate?: {origin_mm, axis, angle_deg}`, `mirror_plane?`, `copy?: bool` | Move, rotate, mirror, or array-copy entities (`f64`). |
| 16 | `mrarch_entity_delete` | Yes | `entity_ids: [string]` | Delete entities and cascade hosted openings cleanly. |
| 17 | `mrarch_rhino_command` | Yes | `script: string` (e.g. `"WA 0,0 @6000,0 @0,4500 C"`) | Execute raw Rhino command/alias macro through `mrarch-ux`. |
| 18 | `mrarch_voice_execute` | Yes* | `transcript: string`, `locale_hint?: "zh"\|"en"\|"auto"`, `context?: VoiceContextSnapshot`, `clarification_choice?: string` | Execute bilingual "Point & Speak" command or resolve clarification. |
| 19 | `mrarch_scene_query` | No | `story_id?`, `kinds?`, `cardinal_facade?`, `aabb_mm?`, `ids?` | Read-only spatial, semantic, and cardinal-facade query. |
| 20 | `mrarch_bim_takeoff` | No | `story_id?`, `include_room_breakdown?: bool`, `include_sanity_audit?: bool` | Exact GFA, net room areas, wall gross/net, WWR, Blondel & sanity report. |
| 21 | `mrarch_graph_evaluate` | Yes* | `graph_path` or `graph_json`, `inputs: BTreeMap<String, Value>`, `commit_mode: "bake"\|"bind"\|"preview"` | Evaluate Astra 6.3 node graph into BIM/DirectSolid entities. |
| 22 | `mrarch_section_set` | Yes | `plane_origin_mm`, `plane_normal`, `active: bool`, `cut_elevation_preset_mm?` | Configure live 3D architectural section/plan cut (`1200 mm` plan default). |
| 23 | `mrarch_render_npr` | No | `output_path`, `width_px` (`%64==0`), `height_px` (`%64==0`), `style: "technical_pen"\|"watercolor"\|"clay_ao"\|"axon_diagram"`, `camera` | Render Neon "三渲二" NPR PNG enforcing `64 px` multiple dimensions. |
| 24 | `mrarch_export_dxf` | No | `output_path`, `mode: "plan_cut"\|"make2d_view"\|"3d_bim"`, `story_id?`, `cut_height_mm?` | Export AutoCAD DXF (`INSUNITS=4` mm, hierarchical AIA layers). |

#### Pluggable `McpExtensionHost` Trait

```rust
pub trait McpExtensionTool: Send + Sync {
    fn descriptor(&self) -> ToolDescriptor; // name (namespaced "ext_<vendor>_<tool>"), JSON Schema, annotations
    fn call(&self, args: serde_json::Value, ctx: &mut ExtensionExecutionContext<'_>) -> Result<ExtensionOutput, DomainToolError>;
}

pub trait McpExtensionHost: Send + Sync {
    fn register(&mut self, tool: Box<dyn McpExtensionTool>) -> Result<(), ExtensionConflictError>;
    fn list_descriptors(&self) -> Vec<ToolDescriptor>;
}
```
Because `ExtensionExecutionContext` exposes `&Project` for read-only inspection and `&mut TransactionBuilder` for mutations, **any third-party plugin tool that mutates the model automatically participates in `Op::Batch` undo/redo and emits a verified `DeltaReport`**.

### 3.3 `DeltaReport` Geometric Verification Contract & Wire JSON-RPC Example

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaReport {
    pub revision_before: u64,
    pub revision_after: u64,
    pub transaction_id: Uuid,
    pub op_summary: String,
    pub added_ids: Vec<EntityId>,
    pub modified_ids: Vec<EntityId>,
    pub removed_ids: Vec<EntityId>,
    pub affected_bbox_mm: Option<[[f64; 3]; 2]>, // [[min_x,min_y,min_z], [max_x,max_y,max_z]]
    pub scene_bbox_mm: Option<[[f64; 3]; 2]>,
    pub metrics_delta: MetricsDelta,
    pub sanity_warnings: Vec<SanityDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsDelta {
    pub gfa_before_m2: f64,
    pub gfa_after_m2: f64,
    pub gfa_delta_m2: f64,
    pub glazing_before_m2: f64,
    pub glazing_after_m2: f64,
    pub glazing_delta_m2: f64,
    pub net_wall_delta_m2: f64,
}
```

#### Concrete JSON-RPC 2.0 `tools/call` Request & Verified `DeltaReport` Response

```json
// --> Request (stdin NDJSON)
{"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"mrarch_opening_place","arguments":{"host_wall_id":"wal_0001","kind":"window","u_offset_mm":3000.0,"width_mm":2400.0,"height_mm":1500.0,"sill_height_mm":900.0}}}

// <-- Response (stdout NDJSON)
{"jsonrpc":"2.0","id":42,"result":{"isError":false,"content":[{"type":"text","text":"Placed Window win_0001 on Wall wal_0001 (2400×1500 mm, sill 900 mm). Glazing +3.600 m², South WWR 0.182."}],"structuredContent":{"revision_before":11,"revision_after":12,"transaction_id":"0195c8d8-11a0-7e20-831a-90b4f21c0012","op_summary":"Place Window win_0001 on wal_0001","added_ids":["win_0001"],"modified_ids":["wal_0001"],"removed_ids":[],"affected_bbox_mm":[[1800.0,-120.0,900.0],[4200.0,120.0,2400.0]],"scene_bbox_mm":[[0.0,-120.0,0.0],[6000.0,4120.0,3300.0]],"metrics_delta":{"gfa_before_m2":24.0,"gfa_after_m2":24.0,"gfa_delta_m2":0.0,"glazing_before_m2":0.0,"glazing_after_m2":3.6,"glazing_delta_m2":3.6,"net_wall_delta_m2":-3.6},"sanity_warnings":[]}}}
```

### 3.4 Bilingual (ZH/EN) "Point & Speak" Voice Modeling Engine (`mrarch-voice`)

#### 1. UTF-8-Safe Lexing, Chinese Numerals & Unit Normalization
- **Zero Byte-Slice Panic Invariant**: Input transcripts pass through Unicode NFC normalization (`unicode_normalization::UnicodeNormalization::nfc`) and full-width folding (`０..=９ -> 0..=9`, `．-> .`, `，-> ,`, `× / ＊ -> x`). All tokenization iterates strictly over `str::char_indices()`—never indexing `&s[idx..]` at computed byte offsets.
- **Chinese & Colloquial Architectural Numeral Parser**:
  - Parses standard positional Chinese numerals (`零/〇, 一, 二/两, 三, 四, 五, 六, 七, 八, 九` with multipliers `十=10, 百=100, 千=1000, 万=10000` and decimal `点`, plus `"半"` $= 0.5$):
    - `"三点三米"` $\to 3.3 \times 1000.0 = 3300.0\;\text{mm}$
    - `"十二米"` $\to 12.0 \times 1000.0 = 12000.0\;\text{mm}$
    - `"三百五十毫米"` $\to 350.0\;\text{mm}$
  - **Colloquial Implicit Sub-Unit Rule** (essential for real Mandarin design speech): `<Int><Unit><1-2 Chinese/Arabic digits>` without trailing unit scales the trailing digits as decimal fractions of `<Unit>`:
    - `"两米四"` $\to (2 + 0.4)\;\text{m} = 2400.0\;\text{mm}$
    - `"一米五"` $\to (1 + 0.5)\;\text{m} = 1500.0\;\text{mm}$
    - `"三米六五"` $\to (3 + 0.65)\;\text{m} = 3650.0\;\text{mm}$
  - **Canonical Unit Table**: `毫米`/`公厘`/`mm` ($\times 1.0$), `厘米`/`公分`/`cm` ($\times 10.0$), `分米`/`dm` ($\times 100.0$), `米`/`公尺`/`m` ($\times 1000.0$), `度`/`°`/`deg` (`AngleDeg`).
  - **Bare-Number Safety Guard**: In architectural span slots (wall height/length, window width), a bare number $\ge 50$ defaults to `mm` (`"加高 300"` $\to 300\;\text{mm}$), whereas a bare small number in $(0, 30)$ without a unit (`"墙高 3.3"`) **never silently creates a `3.3 mm` wall**—it triggers a 1-turn `UnitClarification` (`"请问 3.3 是指 3.3 米 (3300 mm) 还是 3.3 毫米？"`).

#### 2. Deictic & Cardinal Selection Binding (`VoiceContextSnapshot`)
Captured atomically at Push-to-Talk onset $t_0$:
1. **Hover-Demonstrative Pronouns** (`"这面墙"`, `"这个窗"`, `"这块板"`, `"这里"`, `"this wall"`, `"this window"`, `"this face"`):
   - Binds to `context_t0.hovered_entity_id` if its domain type matches (or its `host_wall_id` if hovering a wall sub-face).
   - Fallback if cursor is in empty space: binds to `context_t0.selected_ids` **iff** `matching_selected.len() == 1`.
2. **Selection Pronouns** (`"当前墙"`, `"选中的墙"`, `"这些柱子"`, `"selected wall"`, `"current selection"`):
   - Filters `context_t0.selected_ids` by semantic type; allows plural batch operations (`"把选中的柱子旋转四十五度"`).
3. **Cardinal & View-Relative Descriptors** (`"南墙"`, `"北侧外墙"`, `"左边那面墙"`, `"south wall"`, `"east facade"`):
   - Cardinal terms (`东/南/西/北`, `east/south/west/north`) filter walls on `context_t0.active_story_id` (preferring `is_exterior == true`) whose outward normal azimuth matches within $\pm 45^\circ$ relative to `project.north_angle_deg`.
   - View-relative terms (`左边/右边/前面`, `left/right/front`) project entity centroids onto `context_t0.camera_right` / `camera_forward`.
4. **Deterministic Disambiguation & Clarification Flow**:
   - Whenever candidate count $== 0$ or $\ge 2$ for a singular target (e.g., two exterior south walls `wal_0001` and `wal_0005`), the engine **refuses to guess** and transitions to `InteractionState::VoiceDisambiguate`, highlighting candidates `[1]` / `[2]` in the viewport, speaking a concise prompt, and storing `PendingVoiceIntent` so `"第一面"` / `"长的那面"` / `"the 6 meter one"` / clicking the wall executes immediately.

#### 3. macOS Local STT/TTS Adapter Architecture & JSON Transcript Contract

```rust
#[async_trait::async_trait]
pub trait VoiceSttAdapter: Send + Sync {
    async fn transcribe_utterance(&self, pcm_16khz_mono: &[f32], hotwords: &[&str]) -> Result<VoiceTranscriptEnvelope, VoiceError>;
}

#[async_trait::async_trait]
pub trait VoiceTtsAdapter: Send + Sync {
    async fn speak(&self, text: &str, lang: LocaleTag) -> Result<(), VoiceError>;
    async fn stop(&self);
}
```
- **Local macOS STT**: Primary `WhisperMetalAdapter` (`whisper.cpp` Metal/CoreML `large-v3-turbo` with bilingual architectural hotword prompt `"墙,窗,门,楼板,柱,屋顶,楼梯,毫米,米,CPlane,Make2D,GFA,WWR"` for zero-cloud mixed ZH/EN code-switching); fallback `AppleSpeechOnDeviceAdapter` (`SFSpeechRecognizer` with `requiresOnDeviceRecognition = true`).
- **Local macOS TTS (`MacOsSayAdapter`)**: Spawns `tokio::process::Command::new("/usr/bin/say")` with discrete `.args(["-v", voice, "-r", "210", "--", sanitized_text])` (`"Tingting"` for `zh-CN`, `"Samantha"` for `en-US`)—strictly array-passed with `--` terminator so user room/layer labels can never inject shell tokens.

```json
{
  "utterance_id": "0195c8df-4020-7c11-90aa-118293a4bc01",
  "detected_locale": "zh-CN",
  "raw_transcript": "把这面墙加高三百毫米，再居中开一扇两米四乘一米五的窗",
  "confidence": 0.94,
  "context_t0": {
    "active_story_id": "sty_1f",
    "hovered_entity_id": "wal_0001",
    "hovered_point_mm": [2840.5, 0.0, 1450.0],
    "selected_ids": []
  },
  "parsed_intents": [
    { "op": "modify_wall_height_delta", "target": "wal_0001", "delta_mm": 300.0 },
    { "op": "place_opening_centered", "host_wall_id": "wal_0001", "kind": "window", "width_mm": 2400.0, "height_mm": 1500.0, "sill_height_mm": 900.0 }
  ],
  "resolution": "executed",
  "tts_feedback": "已将南墙 wal_0001 加高 300 毫米，并居中布置 2.4×1.5 米窗。"
}
```

---

## 4. Compact Integration Notes (Astra 6.3 & Neon Seams)

### 4.1 Seam with Astra 6.3 (`mrarch-kernel`, `mrarch-graph`, `mrarch-dxf`)

Carbon isolates geometric kernel, node-graph evaluation, and DXF serialization behind three pure `f64` traits in `mrarch-domain::ports`:

```rust
pub trait GeometryKernel: Send + Sync {
    /// Generates watertight f64 B-Rep + display mesh buffers for a BIM entity (including hosted Opening boolean cuts).
    fn build_entity_body(&self, entity: &BimEntity, ctx: &StoryLookup<'_>) -> Result<TessellatedBodyF64, KernelError>;
    /// Executes face push-pull or through-solid prism subtraction on DirectSolid B-Reps.
    fn push_pull_solid(&self, asset: KernelSolidId, face_idx: u32, delta_mm: f64, cutout: Option<PlanarLoop2D>) -> Result<TessellatedBodyF64, KernelError>;
    /// Computes 2D section cut loops + HLR visible/hidden projected curves for Make2D & plan cuts.
    fn project_make2d(&self, bodies: &[KernelSolidId], view: &ProjectionFrameF64, section: Option<&SectionPlane>) -> Result<Make2DVectorSetF64, KernelError>;
}
```
- **Node Graph (`mrarch-graph`)**: Evaluating a Grasshopper-like DAG produces `Vec<ParametricOutput>` tagged with stable `(node_id, branch_path, item_idx)` deterministic `EntityId`s (`"grp_<node>_<idx>"`), enabling re-evaluation slider drags to update existing BIM entities in-place and collapse slider releases into one `Op::Batch`.
- **AutoCAD DXF (`mrarch-dxf`)**: Carbon supplies resolved full layer paths (`A-WALL::EXTERIOR` $\to$ DXF table name `A-WALL$EXTERIOR` or `A-WALL-EXTERIOR`), ACI/TrueColor, `lineweight_mm`, and exact `f64` 2D/3D curves with `$INSUNITS = 4` (`mm`), guaranteeing zero `f32` drift in AutoCAD.

### 4.2 Seam with Neon (`mrarch-npr`, `wgpu` Viewport & Live File-Watch)

1. **Lock-Free Snapshot + 120 Hz Transient Overlay**:
   - Committed mutations publish an immutable `Arc<SceneSnapshot>` keyed by `RevisionId` containing dirty `EntityId` diff sets so Neon uploads only modified `wgpu` mesh buffers.
   - 120 Hz interactive states (hover highlight, inference guide rays, Gumball gizmo, ghost push-pull preview) stream via `TransientOverlay` without bumping `RevisionId` or polluting undo history.
2. **Relative-To-Eye (`RTE`) `f64 -> f32` GPU Boundary**:
   - All domain and kernel vertices remain `DVec3` (`f64`, `mm`). At the `wgpu` upload seam, Neon subtracts the camera eye `cam_origin_f64: DVec3` in double precision first:
     $$\mathbf{v}_{\text{gpu,f32}} = \texttt{((v\_world\_f64 - cam\_origin\_f64) as Vec3)}$$
     eliminating single-precision vertex jitter even at large site coordinates ($> 10^8\;\text{mm}$).
3. **Strict 64-Pixel NPR Render Grid Enforcement**:
   - `mrarch_render_npr` validates `width_px >= 64 && height_px >= 64 && width_px % 64 == 0 && height_px % 64 == 0` (e.g., `1024×768`, `768×768`, `1280×896`); when `auto_snap_grid: true` is passed by CLI/voice, dimensions round up via `(dim + 63) & !63` before invoking Neon's "三渲二" offscreen render pass.
4. **Nonce-Filtered Live `.mrarch.json` Synchronization**:
   - When an external MCP client or CLI edits `.mrarch.json` via atomic temp-write + rename, Neon's `FSEvents`/`kqueue` watcher observes the atomic rename event, reads `"writer_nonce"`, ignores echoes matching the running GUI's own `instance_nonce`, diffs entity hashes, and hot-swaps dirty GPU buffers in $< 16\;\text{ms}$ while keeping camera, NPR style, and selection intact.

---

## 5. Failure Modes, Edge Cases & Concrete Test Matrix

### 5.1 Failure Modes & Edge-Case Mitigations

| Failure Category | Concrete Edge Case | Deterministic Mitigation in Carbon |
| :--- | :--- | :--- |
| **MCP Protocol vs. Domain Errors** | Client calls `tools/call` before `initialize`; invalid JSON; unknown tool; or window wider than host wall (`3000 mm` on `2000 mm` wall). | Pre-init returns `-32002`; bad JSON `-32700`; unknown method/tool `-32601`; JSON-Schema type failure `-32602`. Domain rule failure returns `result: { isError: true }` + `DeltaReport` diagnostics so MCP transport stays alive and the LLM self-corrects. |
| **Malformed UTF-8 & Multibyte CJK Voice** | Truncated multi-byte UTF-8 sequence on stdio; mixed CJK + emoji + full-width `"把「南墙①🏠」往外推２．４米"`; zero-width joiners. | Transport rejects invalid UTF-8 frames with `-32700` without panic; voice lexer uses NFC + `.char_indices()` exclusively (**zero byte-offset slicing**), tested under `cargo test` fuzzing. |
| **Ambiguous Deictic / Cardinal References** | `"把这面墙删掉"` with 0 hovered and 3 selected walls; `"在南墙开窗"` on L-shaped plan with 2 south walls; deleting a wall with 4 hosted windows. | Zero blind guessing: emits `VoiceDisambiguate` listing candidate IDs + lengths + viewport badges. Wall deletion cascades hosted openings into `DeltaReport.removed_ids` atomically so `UNDO` restores wall + all 4 windows together. |
| **Shortcut & VCB Prefix Collisions** | `R` (1-key Rect) vs `REC`/`RF`/`RM`/`RO`/`REDO`; `M` vs `MAKE2D`; typing `2.4m` in VCB triggering `M` (`Move`); `R` $\to$ `6000,4000` $\to$ `P`. | `ToolArmed(pts=0)` promotes to `CommandTyping` on 2nd alpha before Pt 1 click; `RetroVcbReady` routes lead digits to `RetroVcbTyping` (consuming `m`/`mm`/`cm` inside lexer) and lead alphas (`P`) straight to next tool. |
| **Unit Mismatches & Scale Traps** | User says `"墙高 3.3"` (omitting `米`) or passes `"10ft"` in VCB, or renders `1000×750` (not `% 64 == 0`). | Bare span $\in (0, 30)$ triggers `UnitClarification` (`3.3m vs 3.3mm`) instead of creating a `3.3 mm` wall; unsupported imperial units return explicit conversion hint (`3048 mm`); `mrarch_render_npr` rejects non-64px multiples unless `auto_snap_grid: true`. |

### 5.2 Concrete Automated Test Matrix (`cargo test --workspace --locked`)

| Test ID | Crate | Scenario & Input | Exact Expected Assertion |
| :--- | :--- | :--- | :--- |
| `T-UX-01` | `mrarch-ux` | Key sequence `['R']`, `Click(0,0)`, `Click(5000,3000)`, keys `"6000,4000\n"`, key `'P'`, `ClickFace`, keys `"300mm\n"`, `Cmd+Z`, `Cmd+Z` | Creates `6000×4000×300 mm` solid (`volume = 7.200 m³`); undo stack has **exactly 2** `Op::Batch` entries (retroactive VCB did not add duplicate entry); 2 undos restore empty scene. |
| `T-UX-02` | `mrarch-ux` | Key sequence `['R', 'O', '\n']` vs `['R', 'E', 'C', '\n']` vs `['M', 'A', 'K', 'E', '2', 'D', '\n']` | Zero premature rectangle commits; `RO` enters `Rotate`, `REC` enters `Rect`, `MAKE2D` triggers vector projection. |
| `T-UX-03` | `mrarch-ux` | Wall `wal_01` (`6000×240×3300 mm`); draw `R` (`1200×2100` from `z=0`) on front face; `P` push `-240.0 mm` | Auto-promotes through-wall cut into hosted `OpeningKind::Archway` on `wal_01` (`sill = 0.0`); `A_wall_net = (19.80 - 2.52) = 17.28 m²`. |
| `T-UX-04` | `mrarch-ux` | Rotated `CPlane` ($30^\circ$ around $+Z$); input `"WA 0,0,0 @6000,0,0 @4000<90\n"` | Segment 1 end $= (3000\sqrt{3},\; 3000,\; 0)\;\text{mm}$ within $10^{-9}\;\text{mm}$; segment 2 orthogonal in CPlane ($L = 4000.0\;\text{mm}$). |
| `T-BIM-01` | `mrarch-domain` | `10000×8000 mm` slab with `2400×2600 mm` stairwell void + `6000×1800 mm` balcony (`factor=0.5`); story height `3300 -> 3600 mm` | `GFA = (80.0 - 6.24) + 0.5 * 10.8 = 79.160 m²`; story update raises story-bound walls to `3600 mm` and triggers `ERR_STAIR_STORY_ELEVATION_DRIFT` until stair re-solves. |
| `T-BIM-02` | `mrarch-domain` | Stair total rise `3300 mm`: (a) `auto_blondel=true`, (b) forced `riser_count=15, tread=230 mm` | (a) Picks `N_R = 20`, $R = 165.0\;\text{mm}$, $T = 290.0\;\text{mm}$, $2R+T = 620.0\;\text{mm}$ (0 warnings); (b) emits `WARN_STAIR_RISER_TREAD` ($R=220$) & `WARN_STAIR_BLONDEL` ($2R+T=670$). |
| `T-BIM-03` | `mrarch-domain` | Two windows on `wal_01` (`L=4000`): `win_a` (`u=1500, W=1600`), `win_b` (`u=2500, W=1600`) | Overlap interval $[1700, 2300]$ detected; `DeltaReport.sanity_warnings` contains `ERR_OPENINGS_OVERLAP` referencing `["win_a", "win_b"]`. |
| `T-MCP-01` | `mrarch-mcp` | JSON-RPC sequence: pre-init `tools/list` $\to$ `initialize("2024-11-05")` $\to$ `initialize("2025-06-18")` $\to$ invalid schema `tools/call` | Pre-init returns `-32002`; both protocol versions negotiate cleanly; missing required `thickness_mm` returns `-32602`; `stdout` contains 100% valid NDJSON. |
| `T-MCP-02` | `mrarch-mcp` | `mrarch_render_npr` called with `width_px: 1000, height_px: 750` (`auto_snap_grid: false` vs `true`) | `false` returns `isError: true` citing 64px multiple rule; `true` snaps to `1024×768` (`1024 % 64 == 0`, `768 % 64 == 0`). |
| `T-VOX-01` | `mrarch-voice` | Multibyte CJK + colloquial decimals: `"把「这面墙①」加高三百毫米，再居中开一扇两米四乘一米五的窗"` with `hovered = wal_0001` | Zero UTF-8 slice panics; parses `delta = +300.0 mm`, `W = 2400.0 mm`, `H = 1500.0 mm`; executes 1 `Op::Batch` and returns verified `DeltaReport`. |
| `T-VOX-02` | `mrarch-voice` | `"在南墙开一扇两米宽的窗"` on story with 2 exterior south walls (`wal_s1`, `wal_s2`), followed by `"第一面"` | Turn 1 mutates 0 entities and returns `ClarificationRequired` with `["wal_s1", "wal_s2"]`; Turn 2 binds `wal_s1` and places `2000 mm` window. |
| `T-VOX-03` | `mrarch-voice` | Arbitrary random byte & Unicode fuzz corpus (`10,000` inputs including lone surrogates/emoji/full-width digits) | `0` panics; every output is a typed `VoiceParseOutcome` (`Intent` \| `Clarification` \| `RejectedUtterance`). |
