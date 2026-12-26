# Mr.Arch (`Projects · 2026.10`) — `v0.2.0`

> **Open-source, AI-native architectural modeling studio written in Rust.**
> **开源 AI 原生建筑建模软件（Rust 底层 · Archicad/Revit 双向 IFC4 · Teamwork 协同服务端 · 一站式 A-101 施工图 · SketchUp 单键操作 × Rhino 有理 NURBS 四视图 · 30 工具 MCP/CLI 与双语语音 · macOS / Windows / Linux 全平台）**

Initiated by **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`** · Dual-licensed under **MIT OR Apache-2.0**.

---

## Live `v0.2.0` Showcase · 实时产出展示

Every image, IFC4 BIM model, PDF/SVG/DXF/DWG drawing, and schedule below is generated deterministically by `mrarch demo-showcase --out-dir docs/showcase` (all PNGs strictly exact multiples of `64×64`):

| Rhino 4-Viewport NURBS Timber Vault (`1024×768`) | One-Stop Sheet A-101 Construction Drawing (`1536×1088`) |
| :---: | :---: |
| ![Rhino 4-Viewport NURBS Vault](docs/showcase/05-rhino-quad-nurbs.png) | ![Sheet A-101 Construction Drawing](docs/showcase/06-sheet-A101.png) |
| **Technical Pen Make2D (`1024×768`)** | **Ink & Wash AO Section Perspective (`1024×768`)** |
| ![Technical Pen Make2D](docs/showcase/01-technical-pen-iso.png) | ![Ink and Wash Section Perspective](docs/showcase/02-ink-wash-section-persp.png) |
| **Cyanotype Blueprint Plan Cut +1.50m (`1024×768`)** | **Clay Studio Massing (`1024×768`)** |
| ![Blueprint Plan Cut](docs/showcase/03-blueprint-plan-cut.png) | ![Clay Studio Massing](docs/showcase/04-clay-studio-massing.png) |

Accompanying engineering deliverables:
- **Archicad / Revit IFC4**: [pavilion.ifc](docs/showcase/pavilion.ifc) · [nurbs-vault.ifc](docs/showcase/nurbs-vault.ifc)
- **Sheet A-101 Construction Package**: [sheet-A101.pdf](docs/showcase/sheet-A101.pdf) (`%PDF-1.4`) · [sheet-A101.svg](docs/showcase/sheet-A101.svg) · [sheet-A101.dxf](docs/showcase/sheet-A101.dxf) · [sheet-A101.dwg](docs/showcase/sheet-A101.dwg)
- **Plan / Section DXF & DWG**: [pavilion-plan-1500.dxf](docs/showcase/pavilion-plan-1500.dxf) · [pavilion-plan-1500.dwg](docs/showcase/pavilion-plan-1500.dwg) · [pavilion-section.dxf](docs/showcase/pavilion-section.dxf)
- **BIM Schedules & Graphs**: [bim-schedule.csv](docs/showcase/bim-schedule.csv) · [bim-schedule.ifc.json](docs/showcase/bim-schedule.ifc.json) · [pavilion.archgraph.json](docs/showcase/pavilion.archgraph.json) · [nurbs-vault.archgraph.json](docs/showcase/nurbs-vault.archgraph.json) · [pavilion.obj](docs/showcase/pavilion.obj)

---

## What's New in `v0.2.0` · 核心能力矩阵

| Capability | Details |
| :--- | :--- |
| **Archicad & Revit Bidirectional IFC** (`mrarch-ifc`) | ISO 10303-21 STEP `IFC4` (`ReferenceView_V1.2`) export + `IFC4`/`IFC2X3` import; deterministic 22-char `GlobalId`; `IfcWall` / `IfcRelVoidsElement` / `IfcRelFillsElement` / perforated `IfcSlab` / `IfcColumn` / `IfcRoof` / `IfcStair` / `IfcSpace` / `IfcPolygonalFaceSet` (NURBS & solids); unit auto-scaling (`mm`/`m`/`cm`/`ft`/`in`); `\X2\...\X0\` UTF-16 CJK round-tripping. |
| **Teamwork Server & Client** (`mrarch-server`) | Pure-Rust HTTP/1.1 JSON `mrarch-server` binary & `TeamworkClient` (`LiveTeamworkBridge` in `mrarch-app`); atomic generation-committed disk persistence; exclusive wall + hosted-opening lock groups (`409` conflicts / `403` unauthorized); disjoint concurrent `send` rebasing with bijective `id_remap` & story remapping. |
| **One-Stop Model + Sheet A-101** (`mrarch-dwg`, `mrarch-render`) | Automated A3 sheet composer uniting Floor Plan (`+1.500m`), Section A-A, South Elevation, 3D Axonometric, structural column/wall grids with numbered bubbles, dimension chains, level markers, BIM schedule, title block, vector `%PDF-1.4`, SVG, `AC1015` DXF/DWG, and `1536×1088` PNG. |
| **SketchUp Single-Key Shortcuts** (`mrarch-app`) | `Space` Select, `L`/`W` Line/Wall, `R` Rect, `C` Circle, `A` Arc, `P` Push/Pull, `M` Move, `Q` Rotate, `S` Scale, `F` Offset, `T` Tape, `E` Eraser (cascade-safe), `B` Material, `O` Orbit, `H` Pan, `Z` Zoom (`Shift+Z` Extents), Arrow Axis Locks (`→ X`, `← Y`, `↑ Z`, `↓ Perp`), `/` Command Bar, `Alt+1..4` NPR Styles, `Cmd/Ctrl+4` 4-Viewport, focusless VCB (`2.4m`, `6000,4000`, CJK IME). |
| **Rhino NURBS Math & 4-Viewport** (`mrarch-kernel`, `mrarch-graph`, `mrarch-ai`, `mrarch-render`) | Double-precision rational `NurbsCurve3d` & `NurbsSurface3d` (exact `< 1e-12 mm` circles/arcs, `InterpCrv`, homogeneous rational `Loft`, `Sweep1`, `Revolve`, closed thickened shells, pole handling, `EdgeKind::Isocurve` silhouettes); 5 NURBS graph nodes + `preset_nurbs_vault_pavilion_graph()`; live GLSL 150 `Top | Perspective / Front | Right` split viewport with isolated scissor/clip rects, pane-aware CPlanes (`XY`/`XZ`/`YZ`), 3D raycast picking & OSnap status bar. |
| **30-Tool MCP, CLI & Bilingual Voice** (`mrarch-ai`, `mrarch-cli`) | JSON-RPC 2.0 `stdio` MCP (`2025-06-18`) with **18 core + 12 extension tools** covering modeling, graph, NPR, Rhino 4-View, DXF/DWG, Sheet A-101, IFC4 import/export, NURBS vault preset, and Teamwork sync; ZH/EN voice engine (`"生成跨度12米深8米矢高1.8米的双曲拱顶"`) + cross-platform TTS (`say` / PowerShell `System.Speech` / `spd-say`). |
| **Cross-Platform Desktop Releases** | Verified CI builds & release archives for **macOS (`arm64`)**, **Windows (`x86_64`)**, and **Linux (`x86_64`, X11/Wayland/OpenGL)**. |

---

## Downloads & Quickstart · 下载与快速开始

Grab the latest binaries from [GitHub Releases (`v0.2.0`)](https://github.com/guli-guli/Mr.Arch/releases/tag/v0.2.0):
- **macOS (Apple Silicon)**: `Mr.Arch-0.2.0-macos-arm64.zip` (`Mr.Arch.app` bundling `mrarch-app`, `mrarch`, `mrarch-server`)
- **Windows (x86_64)**: `Mr.Arch-0.2.0-windows-x86_64.zip` (`mrarch-app.exe`, `mrarch.exe`, `mrarch-server.exe`)
- **Linux (x86_64)**: `Mr.Arch-0.2.0-linux-x86_64.tar.gz` (`mrarch-app`, `mrarch`, `mrarch-server`, `mrarch.desktop`)

### Build from Source & CLI Examples

```sh
# 1. Build & test the entire 10-crate workspace
cargo test --workspace --locked

# 2. Launch the cross-platform Studio UI (with live Teamwork, 4-View & SketchUp keys)
cargo run --release --locked -p mrarch-app

# 3. Run a self-hosted Teamwork BIM server
mrarch-server --bind 0.0.0.0:7878 --data-dir ./teamwork-data

# 4. Generate the full v0.2.0 showcase (6 PNGs, SVGs, IFC4, Sheet A-101 PDF/SVG/DXF/DWG, NURBS vault)
cargo run --release --locked -p mrarch-cli -- demo-showcase --out-dir docs/showcase

# 5. IFC4 round-trip & one-stop A-101 construction sheet
mrarch export-ifc docs/showcase/pavilion.mrarch.json --out out.ifc
mrarch import-ifc out.ifc --out reimported.mrarch.json
mrarch sheet docs/showcase/pavilion.mrarch.json --pdf A-101.pdf --svg A-101.svg --png A-101.png --dxf A-101.dxf --dwg A-101.dwg
mrarch render-quad docs/showcase/nurbs-vault.mrarch.json --size 1024x768 --out quad.png

# 6. Teamwork CLI collaboration
mrarch teamwork publish --server http://127.0.0.1:7878 --project-id pavilion --file docs/showcase/pavilion.mrarch.json
mrarch teamwork join    --server http://127.0.0.1:7878 --project-id pavilion --user LiSixian --file local.mrarch.json
mrarch teamwork reserve --server http://127.0.0.1:7878 --project-id pavilion --user LiSixian --ids 1,2
mrarch teamwork send    --server http://127.0.0.1:7878 --project-id pavilion --user LiSixian --file local.mrarch.json
mrarch teamwork release --server http://127.0.0.1:7878 --project-id pavilion --user LiSixian

# 7. Package native releases
zsh scripts/build-macos-app.sh          # macOS arm64
bash scripts/build-linux.sh             # Linux x86_64
pwsh scripts/build-windows.ps1          # Windows x86_64
```

### MCP Server Configuration (`mrarch mcp` — 30 tools)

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

| Release | PRs | Highlights |
| :--- | :--- | :--- |
| **`v0.1.0`** | `#2`–`#8` | Competing RFCs, `mrarch-core` synthesis, 8-crate Rust studio, 22 MCP tools, LibreDWG DWG verification, macOS `.app` release |
| **`v0.2.0`** | `#10`–`#13` | Track A (`Astra 6.3`: NURBS kernel/graph + Sheet A-101 PDF/SVG/DXF), Track B (`Carbon`: IFC4/IFC2X3 + Teamwork server + Rhino NURBS cmd/voice), Track C (`Neon`: SketchUp shortcuts + Rhino 4-View GLSL + Sheet PNG), 3-way adversarial review (`reviews/*-v0.2-review.md`), full remediation, 30 MCP tools, and 3-OS CI builds |

## Verification Scope & Honest Notes

- **Live-verified**: ISO 10303-21 `IFC4`/`IFC2X3` automated round-trip tests (pavilion + NURBS vault), live multi-user TCP `TeamworkServer` concurrency/conflict/rebase/restart recovery, Core Graphics `%PDF-1.4` rendering, LibreDWG `dxf2dwg` binary `.dwg` conversion, and GitHub Actions release builds on `ubuntu-latest`, `windows-latest`, and `macos-latest`.
- **Not yet tested interactively**: Importing generated `.ifc` files inside proprietary desktop Archicad 29 / Revit GUI sessions, or running interactive GPU windows on physical Windows/Linux workstations (headless CI runs compile, clippy, test, and `--smoke-check`).

## Documentation

- [ADR-001: Cross-Model Synthesis](docs/ADR-001-CROSS-MODEL-SYNTHESIS.md)
- [Architecture Overview](docs/ARCHITECTURE.md)
- [Dual-Speed Interaction Design](docs/INTERACTION_DESIGN.md)
- [AI, MCP, CLI & Bilingual Voice Spec](docs/AI_MCP_VOICE_SPEC.md)
- [Node Graph, BIM-Lite, IFC4 & Sheet/DXF Spec](docs/GRAPH_BIM_DWG_SPEC.md)
- [Roadmap](docs/ROADMAP.md)
- [Round 2 Code Reviews (`v0.2.0`)](reviews/)

## License

Dual-licensed under **MIT** ([LICENSE-MIT](LICENSE-MIT)) OR **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)), copyright © 2026 **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**.
