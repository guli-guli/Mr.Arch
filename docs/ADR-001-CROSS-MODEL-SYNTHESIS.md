# ADR-001: Cross-Model Architecture Synthesis (`Astra 6.3 × Carbon × Neon`)

- **Status**: Accepted for `Mr.Arch v0.1.0` (`Projects · 2026.10`)
- **Provenance**:
  - PR #2: [proposals/astra-6.3/RFC.md](../proposals/astra-6.3/RFC.md) (`gpt-6.3-astra`)
  - PR #3: [proposals/carbon/RFC.md](../proposals/carbon/RFC.md) (`gemini-4-carbon`)
  - PR #4: [proposals/neon/RFC.md](../proposals/neon/RFC.md) (`gemini-4-neon`)
  - Cross-reviews: [astra-6.3-rfc-review.md](../reviews/astra-6.3-rfc-review.md), [carbon-rfc-review.md](../reviews/carbon-rfc-review.md), [neon-rfc-review.md](../reviews/neon-rfc-review.md)
- **Initiators**: **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**

## 1. Round 2 Peer Review Scorecard Summary

| RFC Proposal | Primary Focus | Astra Review | Carbon Review | Neon Review | Synthesis Role |
|---|---|---|---|---|---|
| **Astra 6.3** (PR #2) | Kernel, Node Graph, DXF/DWG | — | 7.7 / 10 | 8.2 / 10 | Geometric & DAG/CAD authority |
| **Carbon** (PR #3) | Dual-Speed UX, BIM-Lite, MCP/Voice | 5.8 / 10 (avg) | — | 7.5 / 10 | Interaction, BIM-Lite & AI/MCP/Voice authority |
| **Neon** (PR #4) | 3D-to-2D NPR, GPU Studio, OSS | 6.2 / 10 (avg) | 7.8 / 10 | — | Presentation, 64px PNG/SVG & macOS Studio authority |

*Note: Low numeric scores reflect ruthless adversarial review catching real P0 math/spec flaws before a single line of Rust was written.*

## 2. Winning Decisions Adopted (`择优`)

| Subsystem | Winning Source | Decision Locked for `v0.1.0` |
|---|---|---|
| **Coordinate & Unit Core** | Shared (all 3) | Right-handed Z-up, double-precision `f64`, internal canonical millimeters (`mm`), radians. |
| **Dual `BodyMesh` & Topology** | **Astra 6.3** + Neon fix | Planar `FacePolygon` loops + triangulated render buffer + classified `FeatureEdge` with optional adjacent normals (`normal_a`, `normal_b`), `internal_contact: bool` flag so wall-miter internal faces are excluded from rendering/picking, and smooth normals for circular columns. |
| **Wall Join & Opening Rules** | **Astra 6.3** + Carbon/Astra fixes | L-corner miter with hard ratio clamp (`miter_ratio > 2.5` or wing overflow → clean butt fallback), `WallJustification` (`Center`, `Left`, `Right`), explicit `exterior_side_left: bool` for WWR orientation, `sill_height_mm >= 0.0` allowing full-height doors/archways, and `Archway` excluded from glazing area. |
| **Parametric DAG & Bake** | **Astra 6.3** + Carbon/Neon fixes | Typed `PortValue`, Shortest/Longest/CrossRef lacing, Kahn cycle check, content-hash incremental cache, idempotent `bake_to_document` tracked via `Document.bake_manifest`. |
| **Dual-Speed Interaction & Shortcuts** | **Carbon** + Astra/Neon fixes | Pre-click alias promotion (`ToolArmed(pts=0) -> CommandTyping`), digit-gated `RetroVcbReady` accepting leading comma (`,4000`) & unit suffixes (`2.4m`, `300mm`). Bare `1`–`4` style keys and `X` **banned** from stealing numeric/command typing; styles use `Alt+1..4` and clickable pill. |
| **Revision-Safe History & Sync** | **Astra 6.3** + Carbon fix | Monotonic `Document.revision: u64` + `writer_nonce: u64`. `amend_last_op` verifies matching `expected_revision` before rewriting the tip transaction — never pops unrelated intervening MCP edits. Atomic temp-write + `sync_all` + POSIX `rename` persistence. |
| **MCP, CLI & Bilingual Voice** | **Carbon** + Astra fix | Strict line-delimited MCP `2025-06-18` JSON-RPC 2.0 (`-32700`..`-32603`; domain/geometry errors return `result.isError = true`; zero stdout log pollution). UTF-8-safe `.char_indices()` ZH/EN voice parser with Mandarin numerals (`"两米四"`, `"两米零五"`, `"一米半"`, `"三点三米"`), deictic/cardinal binding, and zero-guess clarification turns. |
| **3D-to-2D NPR & 64px Guard** | **Neon** + Astra fix | Single `AlignedDims::snap_to_64(w, h)` guard (`1..=4096`, `w % 64 == 0 && h % 64 == 0`, preserving aspect ratio via centered content rect). 4 architectural styles (*Technical Pen*, *Ink & Wash AO*, *Blueprint*, *Clay Studio*) rendered via both CPU 2× SSAA PNG + layered SVG and desktop GLSL 150. |
| **macOS OpenGL 3.2 Core Safety** | **Neon** + Astra fix | `#version 150`, explicit live VAO, `bind_frag_data_location` before link, **6 expanded triangle vertices per thick line segment** (zero reliance on `glVertexAttribDivisor`), near-plane clip (`w > eps`) *before* perspective divide, RTE view math `R * (p - eye)`, and full `egui_glow` GL state save/restore. |
| **AutoCAD R2000 `AC1015` DXF** | **Astra 6.3** + Carbon fix | Exact `snap_mm_to_dxf_370()` group `370` integer lineweights, `100 / AcDbEntity` & `100 / AcDbPolyline` subclass markers, exact vertex count `90`, world `(0,0)` XREF coordinates, CJK-compatible `STYLE` table, architectural door swing & window triple-line plan symbols, plus optional `dxf2dwg` / `ODAFileConverter` bridge. |

## 3. P0/P1 Cross-Review Bugs Eliminated Before Implementation

1. **Retroactive VCB clobbering intervening MCP edits** → Guarded by `expected_revision` check on `Document::amend_last_op`.
2. **Archway voids inflating WWR glazing ratio** → `OpeningKind::Archway` excluded from `glazing_area_m2`; explicit `exterior_side_left` stored on `Wall`.
3. **GLSL 150 thick-line crash on strict GL 3.2 Core & eye-crossing streaks** → Replaced instanced divisors with 6-vertex CPU-expanded quads and mandatory near-plane clipping before `/ w`.
4. **Wrong floating-origin sign (`R(p-O) + ...`)** → Corrected to `R * (p - O) - R * (eye - O)` computed in `f64` before packing `f32`.
5. **Reversed Poché winding & fixed NDC bias bleeding hidden lines** → Directed cut edges along `n_cut × n_face`; exact cut geometry + unbiased opaque depth test.
6. **R2000 DXF float lineweights, missing `100` markers, & broken CJK `Standard` style** → Enforced `snap_mm_to_dxf_370`, strict subclass markers, and CJK TTF style entry.
7. **Bare `1`–`4` keys hijacking VCB numeric input** → Moved NPR style switching to `Alt+1..4` and HUD pill.
8. **Blind mtime polling missing same-stat rewrites** → Added content digest tracking alongside mtime and `writer_nonce` echo suppression.

## 4. Deferred to `v0.2+`
- Full `wgpu`/WebGPU backend and WASM plugin runtime (`wasmtime`).
- Exact NURBS / B-Rep (`truck`) curve & freeform surface authoring.
- Live localhost WebSocket collaborative server & embedded Metal `whisper.cpp` FFI (v0.1 ships transcript JSON + macOS `say` / external Whisper CLI adapter).
- Full perspective analytical HLR (v0.1 uses depth-buffered silhouette/crease PNG + orthographic/painter-ordered layered vector SVG).
