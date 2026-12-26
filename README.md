# Mr.Arch (`Projects · 2026.10`)

> **Open-source, AI-native architectural modeling studio written in Rust.**
> **开源 AI 原生建筑建模软件（Rust 底层 · Rhino 图形效率 × SketchUp 极简操作 · 完备 MCP/CLI 与双语语音建模 · 类 GH 参数化节点图 · 三渲二实时预览 · 基础 BIM 与 AutoCAD R2000 DXF/DWG 导出）**

Initiated by **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** · Dual-licensed under **MIT OR Apache-2.0**.

---

## Live 3D-to-2D ("三渲二") Output — *Mist Courtyard Pavilion · 云栖庭院茶亭*

Every drawing below was generated deterministically by `./target/release/mrarch demo-showcase --out-dir docs/showcase` from the same parametric `.archgraph.json` + Rhino + BIM-Lite model (all PNGs strictly `1024×768`, exact multiples of `64×64`):

| Technical Pen Make2D (Isometric NE) | Ink & Wash AO (Section Perspective) |
| :---: | :---: |
| ![Technical Pen Make2D](docs/showcase/01-technical-pen-iso.png) | ![Ink and Wash Section Perspective](docs/showcase/02-ink-wash-section-persp.png) |
| **Cyanotype Blueprint (Plan Cut +1.50m)** | **Clay Studio Massing (Isometric SW)** |
| ![Blueprint Plan Cut](docs/showcase/03-blueprint-plan-cut.png) | ![Clay Studio Massing](docs/showcase/04-clay-studio-massing.png) |

Matching vector SVGs (`01..04-*.svg`), AutoCAD R2000 DXF drawings ([pavilion-plan-1500.dxf](docs/showcase/pavilion-plan-1500.dxf), [pavilion-section.dxf](docs/showcase/pavilion-section.dxf)), binary DWG ([pavilion-plan-1500.dwg](docs/showcase/pavilion-plan-1500.dwg) via LibreDWG `dxf2dwg`), Wavefront OBJ ([pavilion.obj](docs/showcase/pavilion.obj)), and BIM quantity takeoff ([bim-schedule.csv](docs/showcase/bim-schedule.csv), [bim-schedule.ifc.json](docs/showcase/bim-schedule.ifc.json)) are generated alongside every image.

---

## 7 Core Pillars · 七大核心能力

1. **Rust Native `f64` Z-Up Millimeter Kernel (`mrarch-core`, `mrarch-kernel`)**
   - Dual-representation `BodyMesh` (planar `FacePolygon` loops + `earcutr` triangulation + `FeatureEdge` with pre-resolved adjacent normals and `internal_contact` miter suppression).
   - Justified walls (`Center`/`Left`/`Right`), miter-clamped L-corners & deterministic T-junctions, multi-opening cutouts (incl. `sill=0` full-height doors & archways), courtyard slabs with holes, 24-segment smooth circular columns, gable/shed/flat roofs, Blondel stairs, push-pull, raycast & snapping.
2. **Rhino Efficiency × SketchUp Simplicity (`mrarch-app`, `mrarch-ai`)**
   - Native macOS **OpenGL 3.2 Core / GLSL 150** GPU studio (`eframe` + `glow`) with persistent top Rhino Command Bar, live alias autocomplete (`WA`, `REC`, `WIN`, `DR`, `ARCH`, `SL`, `COLGRID`, `RF`, `ST`, `RM`, `BOX`, `M`, `RO`, `DEL`, `SEL`, `SEC`, `STORY`, `UNDO`, `REDO`), `@dx,dy` / `@len<deg` coordinate grammar, SketchUp tool strip, focusless VCB (`6000,4000`, `,4000`, `2.4m`), `Alt+1..4` NPR style switching (never hijacks digits!), and content-digest 250ms live file watching.
3. **Complete MCP `2025-06-18` Server, CLI & Bilingual ZH/EN Voice (`mrarch-ai`, `mrarch-cli`)**
   - Strict line-delimited JSON-RPC 2.0 `stdio` MCP server exposing **22 typed tools** (18 core + 4 CLI extensions: `graph_evaluate`, `render_npr`, `export_dxf`, `bim_schedule`) with verified `DeltaReport` payloads.
   - UTF-8-safe ZH/EN "Point & Speak" voice engine supporting Mandarin numerals (`三点三米`, `两米四`, `两米零五`, `一米半`), deictic/cardinal binding (`这面墙`, `南墙`, `this wall`), and zero-guess clarification turns.
4. **Grasshopper-Like Parametric DAG (`mrarch-graph`)**
   - **17 typed nodes**, `Shortest` / `Longest` / `CrossReference` lacing, Kahn cycle detection, revision-based incremental caching, `.archgraph.json` persistence, idempotent `BakeManifest` baking, and built-in `preset_courtyard_pavilion_graph()`.
5. **Real-Time 3D-to-2D ("三渲二") NPR Preview (`mrarch-render`, `mrarch-app`)**
   - 4 signature architectural styles (*Technical Pen*, *Ink & Wash AO*, *Cyanotype Blueprint*, *Clay Studio*), smooth-column view-silhouette filtering, `f64` software depth buffer, watertight `earcutr` Poché section caps, clipped sun shadows, `AlignedDims::snap_to_64` guard, 2× SSAA PNG & 8-layer `<clipPath>` vector SVG.
6. **BIM-Lite Domain Model (`mrarch-core`, `mrarch-dwg`)**
   - Zero-bloat `Project → Story → Wall / Opening / Slab / Column / Roof / Stair / Room / DirectSolid` with void-deducted GFA, net room area, gross/net wall area, directional WWR (excluding `Archway` voids), and Blondel stair check (`2R + T ∈ [590, 650] mm`).
7. **AutoCAD R2000 (`AC1015`) DXF & DWG Export (`mrarch-dwg`)**
   - Exact group `370` integer lineweights (`snap_mm_to_dxf_370`), `100 / AcDbEntity` & `100 / AcDbPolyline` subclass markers, exact vertex counts `90`, CJK `STYLE` table, world `(0,0)` XREF coordinates, door-swing & window triple-line plan symbols, and LibreDWG `dxf2dwg` / `ODAFileConverter` bridge.

---

## Quickstart · 快速开始

```sh
# 1. Build & test the entire 8-crate workspace
cargo test --workspace --locked

# 2. Generate the Mist Courtyard Pavilion showcase (PNG / SVG / DXF / DWG / OBJ / BIM)
cargo run --release --locked -p mrarch-cli -- demo-showcase --out-dir docs/showcase

# 3. Launch the native macOS GPU Studio
cargo run --release --locked -p mrarch-app

# 4. Headless Rhino & Chinese voice modeling
mrarch new villa.mrarch.json --name "Courtyard House"
mrarch cmd villa.mrarch.json "REC 0,0 12000 8000 thick=240mm h=3300mm"
mrarch voice villa.mrarch.json "在南墙正中开一扇2.4米宽、2.1米高的落地窗，窗台高150毫米"
mrarch export-dxf villa.mrarch.json --cut-z 1500 --out plan.dxf --dwg plan.dwg
mrarch render villa.mrarch.json --style ink-ao --view iso-ne --size 1024x768 --out render.png --svg render.svg

# 5. Bundle & ad-hoc sign release/Mr.Arch.app (macOS Apple Silicon)
zsh scripts/build-macos-app.sh
```

### MCP Server Configuration (`mrarch mcp`)

```json
{
  "mcpServers": {
    "mrarch": {
      "command": "/path/to/mrarch",
      "args": ["mcp", "--project", "/path/to/model.mrarch.json"]
    }
  }
}
```

---

## Multi-Model Engineering Provenance (`Astra 6.3 × Carbon × Neon`)

Built through a 4-round competing RFC, adversarial cross-review, parallel Rust implementation, and remediation workflow tracked transparently on GitHub PRs:

| Round | Artifact | Outcome |
| :--- | :--- | :--- |
| **Round 1** | Competing RFCs (`PR #2`, `PR #3`, `PR #4`) | Kernel/DAG/DXF (`Astra 6.3`), UX/BIM/MCP/Voice (`Carbon`), NPR/GPU/OSS (`Neon`) |
| **Round 2** | 3-Way Cross-Review & [ADR-001](docs/ADR-001-CROSS-MODEL-SYNTHESIS.md) | Caught P0 math/spec flaws pre-implementation; locked `mrarch-core` contract |
| **Round 3** | Parallel Rust Crates (`PR #5`, `PR #6`, `PR #7`) | Disjoint tracks implemented simultaneously with isolated `CARGO_TARGET_DIR`s |
| **Round 4** | Adversarial Code Review & Remediation (`PR #5`–`#7`) | Fixed all P0/P1/P2 findings + added 52 regression tests; merged into `main` |

## Documentation

- [ADR-001: Cross-Model Synthesis](docs/ADR-001-CROSS-MODEL-SYNTHESIS.md)
- [Architecture Overview](docs/ARCHITECTURE.md)
- [Dual-Speed Interaction Design](docs/INTERACTION_DESIGN.md)
- [AI, MCP, CLI & Bilingual Voice Spec](docs/AI_MCP_VOICE_SPEC.md)
- [Node Graph, BIM-Lite & R2000 DXF/DWG Spec](docs/GRAPH_BIM_DWG_SPEC.md)
- [Roadmap](docs/ROADMAP.md)
- [Repository Guidelines (`AGENTS.md`)](AGENTS.md)

## License

Dual-licensed under **MIT** ([LICENSE-MIT](LICENSE-MIT)) OR **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)), copyright © 2026 **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**.
