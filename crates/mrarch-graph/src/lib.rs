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
    path::Path,
};
mod nodes;
// Keep the DAG independent of the tessellator and its triangulation dependency.
// These pure core-data constructors are compiled by both workspace crates.
#[path = "../../mrarch-kernel/src/nurbs_data.rs"]
mod nurbs_data;
mod preset;
mod validation;
pub use preset::{preset_courtyard_pavilion_graph, preset_nurbs_vault_pavilion_graph};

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
    NurbsCurve(NurbsCurveData),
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
    /// center, normal, radius -> NurbsCurve
    NurbsCircleNode,
    /// center, normal, start_dir, radius, sweep_rad -> NurbsCurve
    NurbsArcNode,
    /// points (list of Vec3) -> NurbsCurve
    NurbsInterpCrvNode,
    /// curves (list of NurbsCurve), thickness -> BIM surface
    NurbsLoftNode,
    /// origin, width, depth, base, rise, crown, thickness -> timber shell
    NurbsVaultRoofNode,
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
#[derive(Debug, Clone)]
struct CachedNode {
    kind: NodeKind,
    mode: LacingMode,
    literals: Inputs,
    wires: Vec<(String, NodeId, u64)>,
    stories: Option<BTreeMap<StoryId, Story>>,
    revision: u64,
    output: PortValue,
}
#[derive(Debug, Clone, Default)]
struct Cache {
    serial: u64,
    nodes: BTreeMap<NodeId, CachedNode>,
    // Revision and IDs removed by the tip transaction, for slider amendment.
    tip: Option<(u64, BTreeSet<ElementId>)>,
    previous: BTreeMap<ElementId, BTreeSet<u64>>,
}

fn story_at(stories: &BTreeMap<StoryId, Story>, id: StoryId) -> Result<Story> {
    if let Some(s) = stories.get(&id) {
        return Ok(s.clone());
    }
    let (&below, s) = stories
        .range(..id)
        .next_back()
        .ok_or(CoreError::StoryNotFound(id))?;
    Ok(Story {
        id,
        name: format!("{id}F"),
        height_mm: s.height_mm,
        elevation_mm: s.elevation_mm + s.height_mm * f64::from(id - below),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeGraph {
    pub graph_id: String,
    pub name: String,
    pub nodes: BTreeMap<NodeId, Node>,
    pub edges: Vec<Edge>,
    #[serde(skip)]
    cache: RefCell<Cache>,
    // The core manifest records IDs only. Retain evidence of the last
    // successful bake across graph reloads to detect reassigned IDs.
    #[serde(default)]
    baked: RefCell<BTreeMap<ElementId, u64>>,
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
            baked: RefCell::default(),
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
        value.validate(port)?;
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
        self.evaluate_with_stories(&BTreeMap::new())
    }
    fn evaluate_with_stories(&self, stories: &BTreeMap<StoryId, Story>) -> Result<Evaluation> {
        let mut outputs = BTreeMap::<NodeId, PortValue>::new();
        let mut stats = EvalStats {
            total_nodes: self.nodes.len(),
            ..Default::default()
        };
        let mut cache = self.cache.borrow_mut();
        cache.nodes.retain(|id, _| self.nodes.contains_key(id));
        let mut incoming = BTreeMap::new();
        for e in &self.edges {
            incoming.entry(e.to).or_insert_with(Vec::new).push(e);
        }
        for id in self.topological_sort()? {
            let node = &self.nodes[&id];
            let wires: Vec<_> = incoming
                .get(&id)
                .into_iter()
                .flatten()
                .map(|e| (e.input.clone(), e.from, cache.nodes[&e.from].revision))
                .collect();
            let context = (node.kind == NodeKind::StoryRepeaterNode).then_some(stories);
            let previous = cache.nodes.get(&id);
            if let Some(hit) = previous.filter(|c| {
                c.kind == node.kind
                    && c.mode == node.lacing
                    && c.wires == wires
                    && c.literals == node.inputs
                    && c.stories.as_ref() == context
            }) {
                stats.cached_nodes += 1;
                outputs.insert(id, hit.output.clone());
                continue;
            }
            // Resolve (and clone) wired values only on a miss. Public literal
            // edits are checked by value even if they bypass set_input.
            for (port, v) in &node.inputs {
                v.validate(port)?;
            }
            let mut values = node.inputs.clone();
            for (port, from, _) in &wires {
                values.insert(port.clone(), outputs[from].clone());
            }
            let output = nodes::evaluate(id, node.kind, node.lacing, values, stories)?;
            output.validate("output")?;
            let revision = if let Some(old) = previous.filter(|c| c.output == output) {
                old.revision
            } else {
                cache.serial += 1;
                cache.serial
            };
            cache.nodes.insert(
                id,
                CachedNode {
                    kind: node.kind,
                    mode: node.lacing,
                    literals: node.inputs.clone(),
                    wires,
                    stories: context.cloned(),
                    revision,
                    output: output.clone(),
                },
            );
            outputs.insert(id, output);
            stats.recomputed_nodes += 1;
        }
        Ok(Evaluation { outputs, stats })
    }
    fn validate_inputs(&self) -> Result<()> {
        for node in self.nodes.values() {
            for (port, value) in &node.inputs {
                value.validate(port)?;
            }
        }
        Ok(())
    }
    pub fn to_json(&self) -> Result<String> {
        self.validate_inputs()?;
        Ok(serde_json::to_string_pretty(self)?)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let g: Self = serde_json::from_str(s)?;
        g.validate_inputs()?;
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
        self.bake(doc, None)
    }

    /// Replace the most recent bake during a slider drag. The revision must
    /// still identify this graph's last successful transaction.
    pub fn amend_bake_to_document(
        &self,
        doc: &mut Document,
        expected_revision: u64,
    ) -> Result<DeltaReport> {
        if doc.revision != expected_revision {
            return Err(CoreError::RevisionConflict {
                expected: expected_revision,
                actual: doc.revision,
            }
            .into());
        }
        if self.cache.borrow().tip.as_ref().map(|t| t.0) != Some(expected_revision) {
            return Err(GraphError::Conflict("tip is not this graph's bake".into()));
        }
        // amend_last_op replays from the pre-drag snapshot. Diff against that
        // snapshot, while keeping the IDs allocated during the drag.
        let mut base = doc.clone();
        base.undo()?;
        self.bake(doc, Some(&base))
    }

    fn bake(&self, doc: &mut Document, amend_base: Option<&Document>) -> Result<DeltaReport> {
        let base = amend_base.unwrap_or(doc);
        let mut generated = vec![];
        let mut entries = vec![];
        let mut lookup = BTreeMap::new();
        let mut next = doc.next_element_id.max(1).max(
            doc.elements
                .keys()
                .next_back()
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(GraphError::RowLimit)?,
        );
        let mut owned = BTreeMap::new();
        let mut verified = BTreeSet::new();
        let mut claimed = BTreeSet::new();
        for entry in &doc.bake_manifest.entries {
            let id = entry.element_id;
            next = next.max(id.checked_add(1).ok_or(GraphError::RowLimit)?);
            if !claimed.insert(id) {
                return Err(GraphError::Conflict(format!("multiple claims on {id}")));
            }
            if entry.graph_id != self.graph_id {
                continue;
            }
            let Some(current) = doc.elements.get(&id) else {
                continue;
            };
            let fingerprint = fingerprint(current)?;
            if self.baked.borrow().get(&id) == Some(&fingerprint)
                || self
                    .cache
                    .borrow()
                    .previous
                    .get(&id)
                    .is_some_and(|set| set.contains(&fingerprint))
            {
                verified.insert(id);
            }
            owned.insert((entry.node_id, entry.output_slot), id);
        }
        let mut stories = base.stories.clone();
        let mut ops = vec![];
        for (node_id, value) in self.evaluate_with_stories(&doc.stories)?.outputs {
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
                        | BimElement::DirectSolid { story_id, .. }
                        | BimElement::NurbsSurface { story_id, .. }
                        | BimElement::Room { story_id, .. } => *story_id,
                        _ => return Err(GraphError::Input("story-based element required".into())),
                    };
                    if !stories.contains_key(&sid) {
                        let story = story_at(&stories, sid)?;
                        stories.insert(sid, story.clone());
                        ops.push(Op::AddStory { story });
                    }
                }
                generated.push((node_id, output_slot, e));
            }
        }
        generated.sort_by_key(|(_, _, e)| matches!(e, BimElement::Opening { .. }));
        let mut fingerprints = BTreeMap::new();
        let mut used = BTreeSet::new();
        let mut replaced_walls = BTreeSet::new();
        for (node_id, output_slot, mut e) in generated {
            let source_id = e.id();
            if let BimElement::Opening { host_wall_id, .. } = &mut e {
                *host_wall_id = *lookup
                    .get(host_wall_id)
                    .ok_or_else(|| GraphError::Conflict("opening host was not baked".into()))?;
            }
            let old = owned.get(&(node_id, output_slot)).copied();
            // A freshly constructed graph can adopt an exact match. Without
            // proof of ownership, leave a different occupant untouched.
            let id = if let Some(id) = old.filter(|id| {
                assign_id(&mut e, *id);
                verified.contains(id) || doc.elements[id] == e
            }) {
                id
            } else {
                let id = next;
                next = next.checked_add(1).ok_or(GraphError::RowLimit)?;
                assign_id(&mut e, id);
                id
            };
            if !used.insert(id) || lookup.insert(source_id, id).is_some() {
                return Err(GraphError::Conflict(format!("duplicate id {id}")));
            }
            entries.push(BakeEntry {
                graph_id: self.graph_id.clone(),
                node_id,
                output_slot,
                element_id: id,
            });
            fingerprints.insert(id, fingerprint(&e)?);
            match base.elements.get(&id) {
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
        if amend_base.is_some() {
            if let Some((_, removed)) = &self.cache.borrow().tip {
                verified.extend(removed);
            }
        }
        let removed: BTreeSet<_> = verified
            .difference(&used)
            .copied()
            .filter(|id| base.elements.contains_key(id))
            .collect();
        let mut stale = vec![];
        for (&id, e) in &base.elements {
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
        // An empty amendment still replaces the drag transaction. Undoing
        // here would pop its base snapshot and invalidate the next tick.
        let report = if ops.is_empty() && amend_base.is_none() {
            doc.build_report(vec![], vec![], vec![])
        } else {
            let op = Op::Batch { ops };
            let result = if amend_base.is_some() {
                doc.amend_last_op(doc.revision, op)?
            } else {
                doc.apply_op(op)?
            };
            self.cache.borrow_mut().tip = Some((doc.revision, removed));
            result
        };
        let mut cache = self.cache.borrow_mut();
        let previous = self.baked.replace(fingerprints);
        let current = self.baked.borrow();
        for (id, old) in previous {
            if current.get(&id) != Some(&old) {
                let history = cache.previous.entry(id).or_default();
                if history.len() >= 200 {
                    history.clear();
                }
                history.insert(old);
            }
        }
        entries.sort_by_key(|e| (e.node_id, e.output_slot));
        doc.bake_manifest
            .entries
            .retain(|e| e.graph_id != self.graph_id);
        doc.bake_manifest.entries.extend(entries);
        Ok(report)
    }
}
// Stable FNV-1a over the serialized element. Only bake needs an ownership
// fingerprint. Evaluation uses in-memory revisions and never serializes meshes.
fn fingerprint(element: &BimElement) -> Result<u64> {
    struct Digest(u64);
    impl std::io::Write for Digest {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            for &byte in bytes {
                self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100000001b3);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut digest = Digest(0xcbf29ce484222325);
    serde_json::to_writer(&mut digest, element)?;
    Ok(digest.0)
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
        BimElement::NurbsSurface { id, .. } => *id = key,
    }
}

#[cfg(test)]
mod tests;
