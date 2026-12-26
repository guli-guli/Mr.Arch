//! Typed single-output architectural DAG. Inputs are named literals or wires.
//! Evaluation is side-effect free apart from the ephemeral content cache.
//!
//! A graph's `graph_id` is its bake namespace and defaults to its name.
//! Give independent instances distinct IDs before baking to the same document.
//! Lengths are in mm, pitches in degrees and AreaMeasureNode outputs m².
//!
//! ```
//! use mrarch_graph::{Document,NodeGraph,NodeKind};
//! let mut graph=NodeGraph::new("North screen");
//! let slider=graph.add_node(NodeKind::NumberSlider);
//! graph.set_slider(slider,3200.)?;
//! let wall=graph.add_node(NodeKind::WallNode);
//! graph.connect(slider,wall,"height")?;
//! let window=graph.add_node(NodeKind::OpeningArrayNode);
//! graph.connect(wall,window,"host")?;
//! let mut doc=Document::default();
//! assert_eq!(graph.bake_to_document(&mut doc)?.added_ids.len(),2);
//! # Ok::<(),mrarch_graph::GraphError>(())
//! ```
pub use mrarch_core::*;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};
mod nodes;
mod preset;
pub use preset::preset_courtyard_pavilion_graph;

pub type NodeId = u64;
pub type Inputs = BTreeMap<String, PortValue>;
const MAX_ROWS: usize = 100_000;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PortValue {
    Number(f64),
    Int(i64),
    Bool(bool),
    Text(String),
    Vec2(Vec2d),
    Vec3(Vec3d),
    Polyline(Vec<Vec2d>),
    Element(BimElement),
    Mesh(BodyMesh),
    List(Vec<PortValue>),
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LacingMode {
    #[default]
    Shortest,
    Longest,
    CrossReference,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    NumberSlider,
    Point2D,
    Rect2D,
    Polygon2D,
    Grid2D,
    LinearArray,
    PolarArray,
    OffsetCurve,
    WallNode,
    OpeningArrayNode,
    SlabNode,
    ColumnGridNode,
    RoofNode,
    ExtrudeSolidNode,
    /// Repeat an element on consecutive stories, starting one story above
    /// the input by default. Set `story` to override the first copy.
    StoryRepeaterNode,
    AreaMeasureNode,
    RoomNode,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub kind: NodeKind,
    #[serde(default)]
    pub inputs: Inputs,
    #[serde(default)]
    pub lacing: LacingMode,
    #[serde(default = "yes")]
    pub bake: bool,
}
fn yes() -> bool {
    true
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub input: String,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalStats {
    pub cached_nodes: usize,
    pub recomputed_nodes: usize,
    pub total_nodes: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evaluation {
    pub outputs: BTreeMap<NodeId, PortValue>,
    pub stats: EvalStats,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeGraph {
    pub graph_id: String,
    pub name: String,
    pub nodes: BTreeMap<NodeId, Node>,
    pub edges: Vec<Edge>,
    #[serde(skip)]
    cache: RefCell<BTreeMap<NodeId, (u64, PortValue)>>,
}
#[derive(Debug, thiserror::Error)]
pub enum GraphError {
    #[error("Cycle in node graph")]
    Cycle,
    #[error("Unknown node {0}")]
    MissingNode(NodeId),
    #[error("Invalid port or input: {0}")]
    Input(String),
    #[error("Too many evaluation rows")]
    RowLimit,
    #[error("Bake conflict: {0}")]
    Conflict(String),
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
type Result<T> = std::result::Result<T, GraphError>;

/// Broadcast scalars, repeat the last item for Longest. Any empty input
/// produces zero rows, even when the other inputs are nonempty.
pub fn lace_inputs(inputs: &[PortValue], mode: LacingMode) -> Result<Vec<Vec<PortValue>>> {
    let sizes: Vec<_> = inputs
        .iter()
        .filter_map(|v| {
            if let PortValue::List(l) = v {
                Some(l.len())
            } else {
                None
            }
        })
        .collect();
    if sizes.contains(&0) {
        return Ok(vec![]);
    }
    let count = match mode {
        LacingMode::Shortest => sizes.iter().min().copied().unwrap_or(1),
        LacingMode::Longest => sizes.iter().max().copied().unwrap_or(1),
        LacingMode::CrossReference => sizes
            .iter()
            .try_fold(1usize, |n, &k| n.checked_mul(k))
            .ok_or(GraphError::RowLimit)?,
    };
    if count > MAX_ROWS {
        return Err(GraphError::RowLimit);
    }
    Ok((0..count)
        .map(|i| {
            let mut stride = count;
            inputs
                .iter()
                .map(|v| {
                    if let PortValue::List(l) = v {
                        let idx = if mode == LacingMode::CrossReference {
                            stride /= l.len();
                            i / stride % l.len()
                        } else {
                            i.min(l.len() - 1)
                        };
                        l[idx].clone()
                    } else {
                        v.clone()
                    }
                })
                .collect()
        })
        .collect())
}

impl NodeGraph {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            graph_id: name.clone(),
            name,
            nodes: BTreeMap::new(),
            edges: vec![],
            cache: RefCell::default(),
        }
    }
    pub fn add_node(&mut self, kind: NodeKind) -> NodeId {
        let id = self.nodes.keys().next_back().copied().unwrap_or(0) + 1;
        self.nodes.insert(
            id,
            Node {
                kind,
                inputs: Inputs::new(),
                lacing: LacingMode::default(),
                bake: true,
            },
        );
        id
    }
    pub fn set_input(&mut self, id: NodeId, port: &str, value: PortValue) -> Result<()> {
        self.nodes
            .get_mut(&id)
            .ok_or(GraphError::MissingNode(id))?
            .inputs
            .insert(port.into(), value);
        Ok(())
    }
    pub fn set_slider(&mut self, id: NodeId, value: f64) -> Result<()> {
        if !matches!(self.nodes.get(&id),Some(n) if n.kind==NodeKind::NumberSlider) {
            return Err(GraphError::Input(format!("slider {id}")));
        }
        self.set_input(id, "value", PortValue::Number(value))
    }
    pub fn connect(&mut self, from: NodeId, to: NodeId, input: &str) -> Result<()> {
        for id in [from, to] {
            if !self.nodes.contains_key(&id) {
                return Err(GraphError::MissingNode(id));
            }
        }
        self.edges.retain(|e| e.to != to || e.input != input);
        self.edges.push(Edge {
            from,
            to,
            input: input.into(),
        });
        Ok(())
    }
    pub fn topological_sort(&self) -> Result<Vec<NodeId>> {
        let mut degree: BTreeMap<_, usize> = self.nodes.keys().map(|&k| (k, 0)).collect();
        let mut downstream = BTreeMap::new();
        let mut ports = BTreeSet::new();
        for e in &self.edges {
            if !degree.contains_key(&e.from) {
                return Err(GraphError::MissingNode(e.from));
            }
            if !ports.insert((e.to, &e.input)) {
                return Err(GraphError::Input(format!("multiple wires to {}", e.input)));
            }
            *degree.get_mut(&e.to).ok_or(GraphError::MissingNode(e.to))? += 1;
            downstream.entry(e.from).or_insert_with(Vec::new).push(e.to);
        }
        let mut queue: BTreeSet<_> = degree
            .iter()
            .filter_map(|(&k, &d)| (d == 0).then_some(k))
            .collect();
        let mut order = vec![];
        while let Some(k) = queue.pop_first() {
            order.push(k);
            for &child in downstream.get(&k).into_iter().flatten() {
                let d = degree.get_mut(&child).unwrap();
                *d -= 1;
                if *d == 0 {
                    queue.insert(child);
                }
            }
        }
        if order.len() != self.nodes.len() {
            return Err(GraphError::Cycle);
        }
        Ok(order)
    }
    pub fn evaluate(&self) -> Result<Evaluation> {
        let mut outputs = BTreeMap::<NodeId, PortValue>::new();
        let mut stats = EvalStats {
            total_nodes: self.nodes.len(),
            ..Default::default()
        };
        let mut cache = self.cache.borrow_mut();
        cache.retain(|id, _| self.nodes.contains_key(id));
        let mut incoming = BTreeMap::new();
        for e in &self.edges {
            incoming.entry(e.to).or_insert_with(Vec::new).push(e);
        }
        for id in self.topological_sort()? {
            let node = &self.nodes[&id];
            let mut values = node.inputs.clone();
            for e in incoming.get(&id).into_iter().flatten() {
                values.insert(e.input.clone(), outputs[&e.from].clone());
            }
            let mut h = DefaultHasher::new();
            serde_json::to_vec(&(node.kind, node.lacing, &values))?.hash(&mut h);
            let hash = h.finish();
            let result = if let Some((_, out)) = cache.get(&id).filter(|c| c.0 == hash) {
                stats.cached_nodes += 1;
                out.clone()
            } else {
                let out = nodes::evaluate(id, node.kind, node.lacing, values)?;
                cache.insert(id, (hash, out.clone()));
                stats.recomputed_nodes += 1;
                out
            };
            outputs.insert(id, result);
        }
        Ok(Evaluation { outputs, stats })
    }
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let g: Self = serde_json::from_str(s)?;
        g.topological_sort()?;
        Ok(g)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        Ok(std::fs::write(path, self.to_json()?)?)
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::from_json(&std::fs::read_to_string(path)?)
    }

    /// Diff by stable node and output ordinal. Resolve hosts before applying a
    /// single transaction so undo and redo include the ownership manifest.
    pub fn bake_to_document(&self, doc: &mut Document) -> Result<DeltaReport> {
        let mut generated = vec![];
        let mut entries = vec![];
        let mut lookup = BTreeMap::new();
        let mut next = doc
            .next_element_id
            .max(1)
            .max(doc.elements.keys().next_back().copied().unwrap_or(0) + 1);
        let owned: BTreeMap<_, _> = doc
            .bake_manifest
            .entries
            .iter()
            .filter(|e| e.graph_id == self.graph_id)
            .map(|e| ((e.node_id, e.output_slot), e.element_id))
            .collect();
        let mut stories = doc.stories.clone();
        let mut ops = vec![];
        for (node_id, value) in self.evaluate()?.outputs {
            if !self.nodes[&node_id].bake {
                continue;
            }
            let mut elements = vec![];
            collect(value, &mut elements);
            for (output_slot, e) in elements.into_iter().enumerate() {
                if self.nodes[&node_id].kind == NodeKind::StoryRepeaterNode {
                    let sid = match &e {
                        BimElement::Slab { story_id, .. }
                        | BimElement::Wall { story_id, .. }
                        | BimElement::Stair { story_id, .. }
                        | BimElement::Column { story_id, .. }
                        | BimElement::Roof { story_id, .. }
                        | BimElement::Room { story_id, .. } => *story_id,
                        _ => return Err(GraphError::Input("story-based element required".into())),
                    };
                    if !stories.contains_key(&sid) {
                        let (_, below) = stories
                            .range(..sid)
                            .next_back()
                            .ok_or(CoreError::StoryNotFound(sid))?;
                        let height_mm = below.height_mm;
                        let elevation_mm =
                            below.elevation_mm + height_mm * f64::from(sid - below.id);
                        let story = Story {
                            id: sid,
                            name: format!("{sid}F"),
                            height_mm,
                            elevation_mm,
                        };
                        stories.insert(sid, story.clone());
                        ops.push(Op::AddStory { story });
                    }
                }
                let element_id = owned
                    .get(&(node_id, output_slot))
                    .copied()
                    .unwrap_or_else(|| {
                        let id = next;
                        next += 1;
                        id
                    });
                entries.push(BakeEntry {
                    graph_id: self.graph_id.clone(),
                    node_id,
                    output_slot,
                    element_id,
                });
                lookup.insert(e.id(), element_id);
                generated.push(e);
            }
        }
        generated.sort_by_key(|e| matches!(e, BimElement::Opening { .. }));
        let mut used = BTreeSet::new();
        let mut replaced_walls = BTreeSet::new();
        for mut e in generated {
            let id = lookup[&e.id()];
            if !used.insert(id) {
                return Err(GraphError::Conflict(format!("duplicate id {id}")));
            }
            assign_id(&mut e, id);
            if let BimElement::Opening { host_wall_id, .. } = &mut e {
                *host_wall_id = *lookup
                    .get(host_wall_id)
                    .ok_or_else(|| GraphError::Conflict("opening host was not baked".into()))?;
            }
            match doc.elements.get(&id) {
                Some(old) if *old == e => continue,
                Some(old) => {
                    if matches!(old, BimElement::Wall { .. })
                        && !matches!(e, BimElement::Wall { .. })
                    {
                        replaced_walls.insert(id);
                    }
                    ops.push(Op::UpdateElement { element: e })
                }
                None => ops.push(Op::AddElement { element: e }),
            }
        }
        let removed: BTreeSet<_> = owned
            .values()
            .filter(|id| !used.contains(id))
            .copied()
            .collect();
        let mut stale = vec![];
        for (&id, e) in &doc.elements {
            if let BimElement::Opening { host_wall_id, .. } = e {
                if (removed.contains(host_wall_id) || replaced_walls.contains(host_wall_id))
                    && !used.contains(&id)
                    && !removed.contains(&id)
                {
                    return Err(GraphError::Conflict(format!(
                        "would delete unowned opening {id}"
                    )));
                }
            }
            if removed.contains(&id) {
                stale.push(e)
            }
        }
        stale.sort_by_key(|e| !matches!(e, BimElement::Opening { .. }));
        ops.extend(stale.into_iter().map(|e| Op::RemoveElement { id: e.id() }));
        if ops.is_empty() && removed.is_empty() {
            return Ok(doc.build_report(vec![], vec![], vec![]));
        }
        let report = doc.apply_op(Op::Batch { ops })?;
        doc.bake_manifest
            .entries
            .retain(|e| e.graph_id != self.graph_id);
        doc.bake_manifest.entries.extend(entries);
        Ok(report)
    }
}
fn collect(value: PortValue, out: &mut Vec<BimElement>) {
    match value {
        PortValue::Element(e) => out.push(e),
        PortValue::List(items) => {
            for i in items {
                collect(i, out)
            }
        }
        PortValue::Mesh(mesh) => out.push(BimElement::DirectSolid {
            id: mesh.element_id,
            name: mesh.name.clone(),
            story_id: 1,
            layer: "Solids".into(),
            mesh,
        }),
        _ => {}
    }
}
fn assign_id(e: &mut BimElement, key: u64) {
    match e {
        BimElement::Wall { id, .. }
        | BimElement::Opening { id, .. }
        | BimElement::Column { id, .. }
        | BimElement::Roof { id, .. }
        | BimElement::Stair { id, .. }
        | BimElement::Room { id, .. }
        | BimElement::Slab { id, .. } => *id = key,
        BimElement::DirectSolid { id, mesh, .. } => {
            *id = key;
            mesh.element_id = key;
        }
    }
}

#[cfg(test)]
mod tests;
