# Mr.Arch Architecture (`v0.2.0`)

**Mr.Arch** (`Projects · 2026.10`) is a 10-crate cross-platform Rust workspace engineered for AI-native architectural modeling, rational NURBS geometry, bidirectional Archicad/Revit IFC4 interoperability, Teamwork collaboration, one-stop A-101 construction drawings, and real-time 3D-to-2D NPR visualization.

## Crate Dependency Graph

```text
                       ┌──────────────────┐
                       │   mrarch-core    │  (f64 mm types, NURBS data, IFC GUIDs,
                       │ (zero UI/GL deps)│   Teamwork reservations, Document, Op)
                       └────────┬─────────┘
     ┌──────────┬──────────┬────┴─────┬──────────┬──────────┬──────────┐
     ▼          ▼          ▼          ▼          ▼          ▼          ▼
mrarch-kernel mrarch-graph mrarch-dwg mrarch-ifc mrarch-server mrarch-ai mrarch-render
(walls/miters, (22 nodes,   (plan/sec, (IFC4/2X3  (HTTP/1.1     (Rhino    (4 NPR styles,
 rational       lacing,      Sheet      STEP I/O,  Teamwork      NURBS     Isocurves,
 NURBS,         NURBS        A-101 PDF/ CJK \X2\,  server, locks, cmd/voice, Quad 4-View &
 raycast/snap)  vault)       SVG/DXF)   face sets) rebase WAL)   MCP)      Sheet PNG)
     │          │          │          │          │          │          │
     └──────────┴──────────┴──────────┴──────────┴──────────┴──────────┘
                                       ▼
                        ┌─────────────────────────────┐
                        │  mrarch-cli   mrarch-app    │
                        │  (`mrarch`)   (eframe/glow  │
                        │   30 MCP tools mac/win/linux)│
                        └─────────────────────────────┘
```

## Core Design Principles

1. **Single Authoritative Model (`mrarch-core`)**: Every frontend (Desktop Studio, CLI, MCP Agent, Voice Engine, Parametric Graph, Teamwork Server) mutates `Document` exclusively through typed `Op` transactions producing a verified `DeltaReport` and monotonic `revision`.
2. **Double-Precision Architectural & NURBS Geometry (`f64`, Z-up, `mm`)**: Walls, openings, slabs, roofs, rational NURBS curves/surfaces, section slicing, IFC4 geometry, and PDF/DXF sheets remain in `f64` millimeters. Camera-relative `f64 -> f32` conversion happens strictly inside the GPU upload boundary.
3. **Cross-Platform Desktop & Headless Parity**: `eframe = "0.31.1"` (`glow`, `x11`, `wayland`), pure-Rust `std::net` Teamwork networking, pure-Rust ISO 10303-21 IFC4/IFC2X3 parsing, and zero-dependency `%PDF-1.4` export compile and run on **macOS (`arm64`)**, **Windows (`x86_64`)**, and **Linux (`x86_64`)**.
4. **Open-Source Licensing**: Dual-licensed under **MIT OR Apache-2.0** by **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**.
