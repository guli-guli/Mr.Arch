//! Decoupling traits so parallel crates compile cleanly against `mrarch-core`.

use crate::document::{DeltaReport, Document};
use crate::mesh::BodyMesh;
use serde::{Deserialize, Serialize};

/// Converts a semantic BIM-Lite `Document` into solid architectural `BodyMesh`es.
pub trait Tessellator: Send + Sync {
    fn tessellate_document(&self, doc: &Document) -> Vec<BodyMesh>;
}

/// Executes a Rhino/CAD command string or voice instruction against a `Document`.
pub trait CommandExecutor: Send + Sync {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String>;
}

/// Lightweight summary of a parametric node graph for display inside the Studio GH drawer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphPreviewSummary {
    pub graph_name: String,
    pub node_count: usize,
    pub edge_count: usize,
    pub cached_nodes: usize,
    pub recomputed_nodes: usize,
}
