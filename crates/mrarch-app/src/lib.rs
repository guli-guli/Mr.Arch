//! Native macOS GPU Desktop Studio UI for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Decoupled from kernel/graph/dwg/ai crates via `mrarch_core::{Tessellator, CommandExecutor}`,
//! featuring a strict macOS OpenGL 3.2 Core / GLSL 150 NPR viewport, Rhino Command Bar,
//! SketchUp Tool Strip & VCB HUD, Grasshopper Visual Graph Drawer, and content-digest file watcher.

pub mod graph_drawer;
pub mod studio;
pub mod viewport_gl;
pub mod watch;
#[cfg(test)]
mod tests;

pub use graph_drawer::{GraphCanvasState, GraphNodeCard, GraphSlider, GraphWire};
pub use studio::{
    ActiveTool, AxisLock, DefaultCommandExecutor, DefaultTessellator, SectionMode, StudioApp,
    StudioKey, COMMAND_CATALOG,
};
pub use viewport_gl::{
    expand_clipped_line_segments, GlLineSegment, LineVertex, MeshVertex, ViewportFrameData,
    ViewportGlRenderer, LINE_FRAG_GLSL, LINE_VERT_GLSL, MESH_FRAG_GLSL, MESH_VERT_GLSL,
};
pub use watch::{compute_bounded_digest, probe_file, reconcile_selection, FileWatcher, WatchEvent};
