//! Native macOS GPU Desktop Studio UI for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Decoupled from kernel/graph/dwg/ai crates via `mrarch_core::{Tessellator, CommandExecutor}`,
//! featuring a strict macOS OpenGL 3.2 Core / GLSL 150 NPR viewport, Rhino Command Bar,
//! SketchUp Tool Strip & VCB HUD, Grasshopper Visual Graph Drawer, and content-digest file watcher.

pub mod graph_drawer;
pub mod studio;
#[cfg(test)]
mod tests;
pub mod viewport_gl;
pub mod watch;

pub use graph_drawer::{
    GraphCanvasState, GraphNodeCard, GraphSlider, GraphWire, STUDIO_GH_GRAPH_ID,
};
pub use studio::{
    handle_studio_hotkey, should_dispatch_pane_primary_click, viewport_pill_rect, ActiveTool,
    AxisLock, DefaultCommandExecutor, DefaultTessellator, OSnapState, SectionMode, ShortcutEntry,
    StudioApp, StudioKey, TeamworkStatus, TeamworkUiBridge, ViewportLayout, ViewportPane,
    COMMAND_CATALOG, SKETCHUP_SHORTCUTS,
};
pub use viewport_gl::{
    build_gl_line_segments, build_gl_line_segments_with_cplane, build_gl_mesh_buffers,
    expand_clipped_line_segments, intersect_gl_pixel_rects, GlLineSegment, LineVertex, MeshVertex,
    ViewportFrameData, ViewportGlRenderer, LINE_FRAG_GLSL, LINE_VERT_GLSL, MESH_FRAG_GLSL,
    MESH_VERT_GLSL,
};
pub use watch::{
    compute_bounded_digest, hash_bytes, load_document_with_snapshot, probe_file,
    reconcile_selection, FileSnapshot, FileWatcher, WatchEvent,
};
