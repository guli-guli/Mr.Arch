# Mr.Arch Architecture (`v0.1.0`)

**Mr.Arch** (`Projects · 2026.10`) is an 8-crate Rust workspace engineered for zero-bloat AI-native architectural modeling, real-time 3D-to-2D NPR visualization, visual parametric design, and CAD/BIM interoperability.

## Crate Dependency Graph

```text
                    ┌──────────────────┐
                    │   mrarch-core    │  (f64 mm types, BIM-Lite schema,
                    │ (zero UI/GL deps)│   BodyMesh, Document, Op, Traits)
                    └────────┬─────────┘
         ┌───────────┬───────┼───────┬────────────┐
         ▼           ▼       ▼       ▼            ▼
  mrarch-kernel  mrarch-graph  mrarch-dwg  mrarch-ai  mrarch-render
  (tessellate,   (typed DAG,   (plan/sec   (Rhino cmd, (4 NPR styles,
   wall miter,    lacing,       slicer,     ZH/EN voice, 64px PNG SSAA,
   openings,      cache,        AC1015 DXF, MCP stdio   vector SVG)
   push-pull,     idempotent    BIM CSV &   server,
   raycast/snap)  bake)         OBJ/STL)    DeltaReport)
         │           │       │       │            │
         └───────────┴───────┼───────┴────────────┘
                             ▼
                ┌─────────────────────────┐
                │  mrarch-cli  mrarch-app │
                │  (`mrarch`)  (eframe/   │
                │              glow GL3.2 │
                │              Studio UI) │
                └─────────────────────────┘
```

## Core Design Principles

1. **Single Authoritative Model (`mrarch-core`)**: Every frontend (Desktop Studio, CLI, MCP Agent, Voice Engine, Parametric Graph) mutates `Document` exclusively through typed `Op` transactions producing a verified `DeltaReport` and monotonic `revision`.
2. **Double-Precision Architectural Geometry (`f64`, Z-up, `mm`)**: World geometry, wall miters, openings, section slicing, DXF export, and BIM quantity takeoffs stay in `f64` millimeters. Camera-relative `f64 -> f32` conversion happens strictly inside the GPU upload boundary.
3. **Zero-Conflict Parallelism & Testability**: Core geometry, graph evaluation, DXF export, MCP JSON-RPC dispatch, bilingual voice parsing, and 2× SSAA PNG/SVG rendering all run 100% headlessly in CI without requiring a GPU context.
4. **Open-Source Licensing**: Dual-licensed under **MIT OR Apache-2.0** by **岚·建筑设计 (`Mist Architect`)** & **`Mr.Arch Contributors`**.
