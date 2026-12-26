# Mr.Arch Roadmap

## `v0.1.0` — Released (`Projects · 2026.10`)
- [x] Multi-model RFC competition (`Astra 6.3` × `Carbon` × `Neon`, PRs #2–#4) & 3-way cross-review
- [x] Locked `mrarch-core`, `mrarch-kernel`, `mrarch-graph`, `mrarch-dwg`, `mrarch-ai`, `mrarch-render`, `mrarch-app`, `mrarch-cli`
- [x] 4 NPR "三渲二" styles, 22 MCP tools, LibreDWG DWG verification, macOS `Mr.Arch.app` release

## `v0.2.0` — Current Release (`Projects · 2026.10`)
- [x] Bidirectional ISO 10303-21 STEP **`IFC4` export & `IFC4`/`IFC2X3` import** (`mrarch-ifc`) for Archicad & Revit
- [x] **`mrarch-server` Teamwork BIM server & client** with atomic WAL commit, exclusive wall+opening lock groups, and disjoint concurrent `send` rebasing + `LiveTeamworkBridge` in Studio UI
- [x] **One-stop A-101 construction sheet** (`%PDF-1.4`, SVG, `AC1015` DXF/DWG, `1536×1088` PNG)
- [x] **Exact SketchUp single-key shortcuts** (`Space/L/R/C/A/P/M/Q/S/F/T/E/B/O/H/Z`, arrow axis locks, IME-safe VCB)
- [x] **Rational NURBS kernel/graph/commands** (`CIRCLE`, `ARC`, `INTERPCRV`, `LOFT`, `VAULT`, `EdgeKind::Isocurve`) & **Rhino 4-Viewport (`Top | Perspective / Front | Right`)** GLSL 150 UI + `1024×768` PNG
- [x] **30-tool MCP server**, expanded CLI subcommands & Round 2 adversarial review (`reviews/*-v0.2-review.md`)
- [x] Cross-platform packaging & GitHub Actions CI for **macOS (`arm64`)**, **Windows (`x86_64`)**, and **Linux (`x86_64`)**

## `v0.3.0` — Planned
- Real-time interactive 3D gizmos for `Move`/`Rotate`/`Scale`/`Offset`/`PushPull` & `Arc`/`Window`/`Door` placement
- Embedded subset CJK CID font for full native Chinese typography inside `%PDF-1.4` and PNG sheets
- Optional `wgpu` / WebGPU browser preview backend & notarized macOS DMG / Windows MSI / Linux AppImage
- Verified live round-trip certification against desktop Archicad 29 & Autodesk Revit
- Live native microphone capture (`whisper.cpp` / `SFSpeechRecognizer`) & custom TOML NPR style packs
