//! Authoritative `Document`, transactional `Op` enum, revision-safe history,
//! `BakeManifest` for idempotent graph baking, `DeltaReport`, and atomic JSON I/O.

use crate::bim::{BimElement, ElementId, Layer, OpeningKind, Story, StoryId};
use crate::units::{polygon_area_2d, BBox3d, CoreError, Plane3d, Unit, Vec2d, Vec3d};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

pub const SCHEMA_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NprStyle {
    #[default]
    TechnicalPen,
    InkWashAo,
    Blueprint,
    ClayStudio,
}

impl NprStyle {
    pub fn all() -> &'static [NprStyle] {
        &[
            NprStyle::TechnicalPen,
            NprStyle::InkWashAo,
            NprStyle::Blueprint,
            NprStyle::ClayStudio,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            NprStyle::TechnicalPen => "Technical Pen",
            NprStyle::InkWashAo => "Ink & Wash AO",
            NprStyle::Blueprint => "Blueprint",
            NprStyle::ClayStudio => "Clay Studio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum CameraPreset {
    #[default]
    IsometricNE,
    IsometricSW,
    TopPlan,
    SouthElevation,
    EastElevation,
    SectionPerspective,
    Custom {
        eye: Vec3d,
        target: Vec3d,
        fov_deg: f64,
        orthographic: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SectionPlane {
    pub enabled: bool,
    pub origin: Vec3d,
    pub normal: Vec3d,
    pub poche_rgb: [u8; 3],
}

impl Default for SectionPlane {
    fn default() -> Self {
        Self {
            enabled: false,
            origin: Vec3d::new(0.0, 0.0, 1500.0),
            normal: Vec3d::Z,
            poche_rgb: [42, 42, 44],
        }
    }
}

impl SectionPlane {
    pub fn as_plane3d(&self) -> Result<Plane3d, CoreError> {
        Plane3d::new(self.origin, self.normal)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentMetadata {
    pub project_name: String,
    pub author: String,
    pub schema_version: String,
    pub display_unit: Unit,
}

impl Default for DocumentMetadata {
    fn default() -> Self {
        Self {
            project_name: "Untitled Mr.Arch Project".into(),
            author: "岚·建筑设计 (Mist Architect)".into(),
            schema_version: SCHEMA_VERSION.into(),
            display_unit: Unit::Millimeter,
        }
    }
}

/// Stable ownership record linking a baked `BimElement` back to its parametric DAG node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BakeEntry {
    pub graph_id: String,
    pub node_id: u64,
    pub output_slot: usize,
    pub element_id: ElementId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BakeManifest {
    pub entries: Vec<BakeEntry>,
}

impl BakeManifest {
    pub fn find_element(
        &self,
        graph_id: &str,
        node_id: u64,
        output_slot: usize,
    ) -> Option<ElementId> {
        self.entries
            .iter()
            .find(|e| {
                e.graph_id == graph_id && e.node_id == node_id && e.output_slot == output_slot
            })
            .map(|e| e.element_id)
    }

    pub fn upsert(&mut self, entry: BakeEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|e| {
            e.graph_id == entry.graph_id
                && e.node_id == entry.node_id
                && e.output_slot == entry.output_slot
        }) {
            existing.element_id = entry.element_id;
        } else {
            self.entries.push(entry);
        }
    }
}

/// Atomic transaction operations mutating `Document`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    AddElement { element: BimElement },
    UpdateElement { element: BimElement },
    RemoveElement { id: ElementId },
    AddStory { story: Story },
    SetSectionPlane { section: SectionPlane },
    SetSelection { ids: Vec<ElementId> },
    Batch { ops: Vec<Op> },
}

/// Verification payload returned by every mutating transaction, CLI command, and MCP tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaReport {
    pub revision: u64,
    pub summary: String,
    pub added_ids: Vec<ElementId>,
    pub modified_ids: Vec<ElementId>,
    pub removed_ids: Vec<ElementId>,
    pub total_elements: usize,
    pub scene_bbox: Option<BBox3d>,
    pub gross_floor_area_m2: f64,
    pub glazing_area_m2: f64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistorySnapshot {
    stories: BTreeMap<StoryId, Story>,
    elements: BTreeMap<ElementId, BimElement>,
    section_plane: SectionPlane,
    active_selection: Vec<ElementId>,
    bake_manifest: BakeManifest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub metadata: DocumentMetadata,
    pub stories: BTreeMap<StoryId, Story>,
    pub layers: Vec<Layer>,
    pub elements: BTreeMap<ElementId, BimElement>,
    #[serde(default)]
    pub active_selection: Vec<ElementId>,
    #[serde(default)]
    pub section_plane: SectionPlane,
    #[serde(default)]
    pub bake_manifest: BakeManifest,
    #[serde(default)]
    pub next_element_id: ElementId,
    #[serde(default)]
    pub next_story_id: StoryId,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub writer_nonce: u64,
    /// Teamwork element reservations mapping `ElementId` -> owning architect username.
    #[serde(default)]
    pub reservations: BTreeMap<ElementId, String>,
    /// Optional project identifier when linked to a `mrarch-server` Teamwork server.
    #[serde(default)]
    pub teamwork_project_id: Option<String>,
    #[serde(skip)]
    undo_stack: Vec<HistorySnapshot>,
    #[serde(skip)]
    redo_stack: Vec<HistorySnapshot>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new("Untitled Mr.Arch Project")
    }
}

impl Document {
    pub fn new(project_name: impl Into<String>) -> Self {
        let mut stories = BTreeMap::new();
        stories.insert(
            1,
            Story {
                id: 1,
                name: "1F".into(),
                elevation_mm: 0.0,
                height_mm: 3300.0,
            },
        );
        Self {
            metadata: DocumentMetadata {
                project_name: project_name.into(),
                ..Default::default()
            },
            stories,
            layers: Layer::default_architectural_layers(),
            elements: BTreeMap::new(),
            active_selection: Vec::new(),
            section_plane: SectionPlane::default(),
            bake_manifest: BakeManifest::default(),
            next_element_id: 1,
            next_story_id: 2,
            revision: 0,
            writer_nonce: 0,
            reservations: BTreeMap::new(),
            teamwork_project_id: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn alloc_element_id(&mut self) -> ElementId {
        let id = self.next_element_id.max(1);
        self.next_element_id = id + 1;
        id
    }

    pub fn alloc_story_id(&mut self) -> StoryId {
        let id = self.next_story_id.max(1);
        self.next_story_id = id + 1;
        id
    }

    fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            stories: self.stories.clone(),
            elements: self.elements.clone(),
            section_plane: self.section_plane,
            active_selection: self.active_selection.clone(),
            bake_manifest: self.bake_manifest.clone(),
        }
    }

    fn restore(&mut self, snap: HistorySnapshot) {
        self.stories = snap.stories;
        self.elements = snap.elements;
        self.section_plane = snap.section_plane;
        self.active_selection = snap.active_selection;
        self.bake_manifest = snap.bake_manifest;
        // Keep monotonic ID counters safely above any restored element/story ID
        if let Some(&max_el) = self.elements.keys().max() {
            self.next_element_id = self.next_element_id.max(max_el + 1);
        }
        if let Some(&max_st) = self.stories.keys().max() {
            self.next_story_id = self.next_story_id.max(max_st + 1);
        }
    }

    /// Applies an atomic transaction, rolling back cleanly if any sub-op fails.
    pub fn apply_op(&mut self, op: Op) -> Result<DeltaReport, CoreError> {
        let before = self.snapshot();
        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut removed = Vec::new();

        if let Err(err) = self.apply_op_inner(op, &mut added, &mut modified, &mut removed) {
            self.restore(before);
            return Err(err);
        }

        self.undo_stack.push(before);
        if self.undo_stack.len() > 200 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.revision += 1;

        Ok(self.build_report(added, modified, removed))
    }

    /// Revision-safe retroactive VCB amendment: replaces the tip transaction
    /// ONLY if no intervening edit (e.g., MCP/Watch reload) changed `revision`.
    pub fn amend_last_op(
        &mut self,
        expected_revision: u64,
        op: Op,
    ) -> Result<DeltaReport, CoreError> {
        if self.revision != expected_revision {
            return Err(CoreError::RevisionConflict {
                expected: expected_revision,
                actual: self.revision,
            });
        }
        let Some(base_snapshot) = self.undo_stack.last().cloned() else {
            return Err(CoreError::NothingToAmend);
        };
        let current_snapshot = self.snapshot();
        self.restore(base_snapshot.clone());

        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut removed = Vec::new();
        if let Err(err) = self.apply_op_inner(op, &mut added, &mut modified, &mut removed) {
            self.restore(current_snapshot);
            return Err(err);
        }

        self.revision += 1;
        Ok(self.build_report(added, modified, removed))
    }

    pub fn undo(&mut self) -> Result<DeltaReport, CoreError> {
        let Some(prev) = self.undo_stack.pop() else {
            return Err(CoreError::NothingToUndo);
        };
        let cur = self.snapshot();
        self.redo_stack.push(cur);
        self.restore(prev);
        self.revision += 1;
        let mut r = self.build_report(Vec::new(), Vec::new(), Vec::new());
        r.summary = format!("Undo applied (rev {})", self.revision);
        Ok(r)
    }

    pub fn redo(&mut self) -> Result<DeltaReport, CoreError> {
        let Some(next) = self.redo_stack.pop() else {
            return Err(CoreError::NothingToRedo);
        };
        let cur = self.snapshot();
        self.undo_stack.push(cur);
        self.restore(next);
        self.revision += 1;
        let mut r = self.build_report(Vec::new(), Vec::new(), Vec::new());
        r.summary = format!("Redo applied (rev {})", self.revision);
        Ok(r)
    }

    fn apply_op_inner(
        &mut self,
        op: Op,
        added: &mut Vec<ElementId>,
        modified: &mut Vec<ElementId>,
        removed: &mut Vec<ElementId>,
    ) -> Result<(), CoreError> {
        match op {
            Op::AddElement { element } => {
                self.validate_element(&element)?;
                let id = element.id();
                self.next_element_id = self.next_element_id.max(id + 1);
                if self.elements.insert(id, element).is_some() {
                    modified.push(id);
                } else {
                    added.push(id);
                }
            }
            Op::UpdateElement { element } => {
                let id = element.id();
                if !self.elements.contains_key(&id) {
                    return Err(CoreError::ElementNotFound(id));
                }
                self.validate_element(&element)?;
                self.elements.insert(id, element);
                modified.push(id);
            }
            Op::RemoveElement { id } => {
                if self.elements.remove(&id).is_none() {
                    return Err(CoreError::ElementNotFound(id));
                }
                removed.push(id);
                // Cascade delete openings hosted by a deleted wall
                let orphan_ids: Vec<ElementId> = self
                    .elements
                    .iter()
                    .filter_map(|(oid, el)| match el {
                        BimElement::Opening { host_wall_id, .. } if *host_wall_id == id => {
                            Some(*oid)
                        }
                        _ => None,
                    })
                    .collect();
                for oid in orphan_ids {
                    self.elements.remove(&oid);
                    removed.push(oid);
                }
                self.active_selection.retain(|sid| !removed.contains(sid));
            }
            Op::AddStory { story } => {
                self.next_story_id = self.next_story_id.max(story.id + 1);
                self.stories.insert(story.id, story);
            }
            Op::SetSectionPlane { section } => {
                let _ = section.as_plane3d()?;
                self.section_plane = section;
            }
            Op::SetSelection { ids } => {
                self.active_selection = ids;
            }
            Op::Batch { ops } => {
                for sub in ops {
                    self.apply_op_inner(sub, added, modified, removed)?;
                }
            }
        }
        Ok(())
    }

    fn validate_element(&self, element: &BimElement) -> Result<(), CoreError> {
        match element {
            BimElement::Wall {
                story_id,
                start,
                end,
                thickness_mm,
                height_mm,
                ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if (*end - *start).length() < 1.0 {
                    return Err(CoreError::InvalidGeometry("wall length < 1 mm".into()));
                }
                if *thickness_mm <= 0.0 || *height_mm <= 0.0 {
                    return Err(CoreError::InvalidGeometry(
                        "wall thickness and height must be > 0".into(),
                    ));
                }
            }
            BimElement::Opening {
                host_wall_id,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => {
                if !matches!(
                    self.elements.get(host_wall_id),
                    Some(BimElement::Wall { .. })
                ) {
                    return Err(CoreError::InvalidHostWall(*host_wall_id));
                }
                if *width_mm <= 0.0 || *height_mm <= 0.0 || *sill_height_mm < 0.0 {
                    return Err(CoreError::InvalidGeometry(
                        "opening width/height must be > 0 and sill >= 0".into(),
                    ));
                }
            }
            BimElement::Slab {
                story_id,
                outer_loop,
                thickness_mm,
                ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if outer_loop.len() < 3 || *thickness_mm <= 0.0 {
                    return Err(CoreError::InvalidGeometry(
                        "slab needs >= 3 loop vertices and thickness > 0".into(),
                    ));
                }
            }
            BimElement::Column {
                story_id,
                width_mm,
                depth_mm,
                height_mm,
                ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if *width_mm <= 0.0 || *depth_mm <= 0.0 || *height_mm <= 0.0 {
                    return Err(CoreError::InvalidGeometry(
                        "column dimensions must be > 0".into(),
                    ));
                }
            }
            BimElement::Roof {
                story_id,
                footprint,
                thickness_mm,
                ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if footprint.len() < 3 || *thickness_mm <= 0.0 {
                    return Err(CoreError::InvalidGeometry(
                        "roof needs >= 3 vertices and thickness > 0".into(),
                    ));
                }
            }
            BimElement::Stair {
                story_id,
                start,
                end,
                width_mm,
                total_rise_mm,
                riser_count,
                ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if (*end - *start).length() < 100.0
                    || *width_mm <= 0.0
                    || *total_rise_mm <= 0.0
                    || *riser_count == 0
                {
                    return Err(CoreError::InvalidGeometry(
                        "invalid stair span, width, rise, or riser count".into(),
                    ));
                }
            }
            BimElement::Room {
                story_id, boundary, ..
            } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
                if boundary.len() < 3 {
                    return Err(CoreError::InvalidGeometry(
                        "room boundary needs >= 3 vertices".into(),
                    ));
                }
            }
            BimElement::DirectSolid { story_id, .. }
            | BimElement::NurbsSurface { story_id, .. } => {
                if !self.stories.contains_key(story_id) {
                    return Err(CoreError::StoryNotFound(*story_id));
                }
            }
        }
        Ok(())
    }

    pub fn story_elevation(&self, story_id: StoryId) -> f64 {
        self.stories
            .get(&story_id)
            .map(|s| s.elevation_mm)
            .unwrap_or(0.0)
    }

    /// Computes Gross Floor Area (`m²`): outer slab loops minus interior hole voids.
    pub fn gross_floor_area_m2(&self) -> f64 {
        let mut mm2 = 0.0;
        for el in self.elements.values() {
            if let BimElement::Slab {
                outer_loop, holes, ..
            } = el
            {
                let outer = polygon_area_2d(outer_loop);
                let void_sum: f64 = holes.iter().map(|h| polygon_area_2d(h)).sum();
                mm2 += (outer - void_sum).max(0.0);
            }
        }
        mm2 * 1e-6
    }

    /// Computes glazed window area (`m²`). Explicitly excludes solid `Door`
    /// leaves and unglazed `Archway` voids.
    pub fn glazing_area_m2(&self) -> f64 {
        let mut mm2 = 0.0;
        for el in self.elements.values() {
            if let BimElement::Opening {
                opening_kind: OpeningKind::Window,
                width_mm,
                height_mm,
                ..
            } = el
            {
                mm2 += width_mm * height_mm;
            }
        }
        mm2 * 1e-6
    }

    /// Collects architectural sanity warnings (openings out of wall bounds, overlaps, Blondel stair rule).
    pub fn sanity_warnings(&self) -> Vec<String> {
        type OpeningSpan = (ElementId, f64, f64, f64, f64);
        let mut warnings = Vec::new();
        let mut openings_by_wall: BTreeMap<ElementId, Vec<OpeningSpan>> = BTreeMap::new();

        for el in self.elements.values() {
            match el {
                BimElement::Opening {
                    id,
                    host_wall_id,
                    offset_along_mm,
                    width_mm,
                    height_mm,
                    sill_height_mm,
                    ..
                } => {
                    if let Some(BimElement::Wall {
                        start,
                        end,
                        height_mm: wh,
                        ..
                    }) = self.elements.get(host_wall_id)
                    {
                        let len = (*end - *start).length();
                        let half = width_mm * 0.5;
                        let u0 = offset_along_mm - half;
                        let u1 = offset_along_mm + half;
                        let z0 = *sill_height_mm;
                        let z1 = sill_height_mm + height_mm;
                        if u0 < -1.0 || u1 > len + 1.0 {
                            warnings.push(format!(
                                "Opening #{id} extends past host wall #{host_wall_id} span ({len:.0} mm)"
                            ));
                        }
                        if z1 > wh + 1.0 {
                            warnings.push(format!(
                                "Opening #{id} top ({z1:.0} mm) exceeds host wall #{host_wall_id} height ({wh:.0} mm)"
                            ));
                        }
                        openings_by_wall
                            .entry(*host_wall_id)
                            .or_default()
                            .push((*id, u0, u1, z0, z1));
                    }
                }
                BimElement::Stair {
                    id,
                    start,
                    end,
                    total_rise_mm,
                    riser_count,
                    ..
                } => {
                    let run = (*end - *start).length();
                    let r = total_rise_mm / f64::from(*riser_count);
                    let t = run / f64::from((*riser_count).max(1));
                    let blondel = 2.0 * r + t;
                    if !(590.0..=650.0).contains(&blondel) {
                        warnings.push(format!(
                            "Stair #{id} Blondel 2R+T = {blondel:.1} mm (recommended 590-650 mm)"
                        ));
                    }
                }
                _ => {}
            }
        }

        for (wid, list) in openings_by_wall {
            for i in 0..list.len() {
                for j in (i + 1)..list.len() {
                    let (id_a, au0, au1, az0, az1) = list[i];
                    let (id_b, bu0, bu1, bz0, bz1) = list[j];
                    let overlap_u = au0 < bu1 - 1.0 && bu0 < au1 - 1.0;
                    let overlap_z = az0 < bz1 - 1.0 && bz0 < az1 - 1.0;
                    if overlap_u && overlap_z {
                        warnings.push(format!(
                            "Openings #{id_a} and #{id_b} overlap on host wall #{wid}"
                        ));
                    }
                }
            }
        }

        warnings
    }

    pub fn estimate_scene_bbox(&self) -> Option<BBox3d> {
        let mut pts = Vec::new();
        for el in self.elements.values() {
            match el {
                BimElement::Wall {
                    story_id,
                    start,
                    end,
                    height_mm,
                    base_offset_mm,
                    ..
                } => {
                    let z0 = self.story_elevation(*story_id) + base_offset_mm;
                    let z1 = z0 + height_mm;
                    pts.push(Vec3d::new(start.x, start.y, z0));
                    pts.push(Vec3d::new(end.x, end.y, z1));
                }
                BimElement::Slab {
                    story_id,
                    outer_loop,
                    thickness_mm,
                    offset_mm,
                    ..
                } => {
                    let z1 = self.story_elevation(*story_id) + offset_mm;
                    let z0 = z1 - thickness_mm;
                    for p in outer_loop {
                        pts.push(Vec3d::new(p.x, p.y, z0));
                        pts.push(Vec3d::new(p.x, p.y, z1));
                    }
                }
                BimElement::Column {
                    story_id,
                    center,
                    width_mm,
                    depth_mm,
                    height_mm,
                    ..
                } => {
                    let z0 = self.story_elevation(*story_id);
                    pts.push(Vec3d::new(
                        center.x - width_mm * 0.5,
                        center.y - depth_mm * 0.5,
                        z0,
                    ));
                    pts.push(Vec3d::new(
                        center.x + width_mm * 0.5,
                        center.y + depth_mm * 0.5,
                        z0 + height_mm,
                    ));
                }
                BimElement::Roof {
                    footprint,
                    base_elevation_mm,
                    thickness_mm,
                    ..
                } => {
                    for p in footprint {
                        pts.push(Vec3d::new(p.x, p.y, *base_elevation_mm));
                        pts.push(Vec3d::new(p.x, p.y, base_elevation_mm + thickness_mm));
                    }
                }
                BimElement::Stair {
                    story_id,
                    start,
                    end,
                    total_rise_mm,
                    ..
                } => {
                    let z0 = self.story_elevation(*story_id);
                    pts.push(Vec3d::new(start.x, start.y, z0));
                    pts.push(Vec3d::new(end.x, end.y, z0 + total_rise_mm));
                }
                BimElement::Room {
                    story_id, boundary, ..
                } => {
                    let z0 = self.story_elevation(*story_id);
                    for p in boundary {
                        pts.push(Vec3d::new(p.x, p.y, z0));
                    }
                }
                BimElement::DirectSolid { mesh, .. } => {
                    if let Some(bb) = mesh.bbox() {
                        pts.push(bb.min);
                        pts.push(bb.max);
                    }
                }
                BimElement::NurbsSurface { surface, .. } => {
                    if let Some(bb) = surface.control_bbox() {
                        pts.push(bb.min);
                        pts.push(bb.max);
                    }
                }
                BimElement::Opening { .. } => {}
            }
        }
        BBox3d::from_points(&pts)
    }

    pub fn build_report(
        &self,
        mut added_ids: Vec<ElementId>,
        mut modified_ids: Vec<ElementId>,
        mut removed_ids: Vec<ElementId>,
    ) -> DeltaReport {
        added_ids.sort_unstable();
        added_ids.dedup();
        modified_ids.sort_unstable();
        modified_ids.dedup();
        removed_ids.sort_unstable();
        removed_ids.dedup();

        let summary = format!(
            "rev {}: +{} ~{} -{} (total {})",
            self.revision,
            added_ids.len(),
            modified_ids.len(),
            removed_ids.len(),
            self.elements.len()
        );
        DeltaReport {
            revision: self.revision,
            summary,
            added_ids,
            modified_ids,
            removed_ids,
            total_elements: self.elements.len(),
            scene_bbox: self.estimate_scene_bbox(),
            gross_floor_area_m2: self.gross_floor_area_m2(),
            glazing_area_m2: self.glazing_area_m2(),
            warnings: self.sanity_warnings(),
        }
    }

    /// Saves atomically using a sibling temp file + `sync_all` + POSIX `rename`.
    pub fn save_atomic(&mut self, path: &Path) -> Result<(), CoreError> {
        self.writer_nonce = self.writer_nonce.wrapping_add(1);
        let json = serde_json::to_vec_pretty(self)?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp_name = format!(
            ".{}.tmp-{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("mrarch"),
            std::process::id()
        );
        let tmp_path = parent.join(tmp_name);
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(&json)?;
            file.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            // On Windows, `rename` fails when the destination file already exists.
            if cfg!(windows) && path.exists() {
                let _ = fs::remove_file(path);
                fs::rename(&tmp_path, path)?;
            } else {
                let _ = fs::remove_file(&tmp_path);
                return Err(err.into());
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let bytes = fs::read(path)?;
        let doc: Self = serde_json::from_slice(&bytes)?;
        Ok(doc)
    }

    /// Helper for creating a rectangular outer polygon loop (`CCW`) starting at `(x, y)`.
    pub fn rect_loop(x: f64, y: f64, w: f64, d: f64) -> Vec<Vec2d> {
        vec![
            Vec2d::new(x, y),
            Vec2d::new(x + w, y),
            Vec2d::new(x + w, y + d),
            Vec2d::new(x, y + d),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bim::WallJustification;

    fn sample_wall(id: ElementId) -> BimElement {
        BimElement::Wall {
            id,
            name: format!("Wall {id}"),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::new(0.0, 0.0),
            end: Vec2d::new(6000.0, 0.0),
            thickness_mm: 240.0,
            height_mm: 3300.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left: false,
            material: "Concrete".into(),
        }
    }

    #[test]
    fn revision_safe_amend_and_undo_redo_work() {
        let mut doc = Document::new("Test");
        let w1 = doc
            .apply_op(Op::AddElement {
                element: sample_wall(1),
            })
            .unwrap();
        assert_eq!(w1.revision, 1);

        // Amend tip with matching revision
        let mut taller = sample_wall(1);
        if let BimElement::Wall { height_mm, .. } = &mut taller {
            *height_mm = 3600.0;
        }
        let amended = doc
            .amend_last_op(1, Op::AddElement { element: taller })
            .unwrap();
        assert_eq!(amended.revision, 2);

        // Stale revision must be rejected without mutating doc
        let err = doc.amend_last_op(
            1,
            Op::AddElement {
                element: sample_wall(1),
            },
        );
        assert!(matches!(err, Err(CoreError::RevisionConflict { .. })));

        doc.undo().unwrap();
        assert!(doc.elements.is_empty());
        doc.redo().unwrap();
        assert_eq!(doc.elements.len(), 1);
    }

    #[test]
    fn glazing_excludes_archway_and_detects_overlap_warnings() {
        let mut doc = Document::new("WWR");
        doc.apply_op(Op::AddElement {
            element: sample_wall(1),
        })
        .unwrap();
        doc.apply_op(Op::AddElement {
            element: BimElement::Opening {
                id: 2,
                name: "Window".into(),
                host_wall_id: 1,
                opening_kind: OpeningKind::Window,
                offset_along_mm: 2000.0,
                width_mm: 2000.0,
                height_mm: 1500.0,
                sill_height_mm: 900.0,
                swing_positive: true,
            },
        })
        .unwrap();
        doc.apply_op(Op::AddElement {
            element: BimElement::Opening {
                id: 3,
                name: "Archway".into(),
                host_wall_id: 1,
                opening_kind: OpeningKind::Archway,
                offset_along_mm: 4500.0,
                width_mm: 1500.0,
                height_mm: 2400.0,
                sill_height_mm: 0.0,
                swing_positive: true,
            },
        })
        .unwrap();
        // Only the 2.0m x 1.5m window contributes to glazing area
        assert!((doc.glazing_area_m2() - 3.0).abs() < 1e-6);
        assert!(doc.sanity_warnings().is_empty());

        // Overlapping window triggers sanity warning
        let r = doc
            .apply_op(Op::AddElement {
                element: BimElement::Opening {
                    id: 4,
                    name: "Overlap".into(),
                    host_wall_id: 1,
                    opening_kind: OpeningKind::Window,
                    offset_along_mm: 2200.0,
                    width_mm: 1000.0,
                    height_mm: 1000.0,
                    sill_height_mm: 1000.0,
                    swing_positive: true,
                },
            })
            .unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("overlap")));
    }

    #[test]
    fn atomic_save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("mrarch-core-test-{}", std::process::id()));
        let path = dir.join("roundtrip.mrarch.json");
        let mut doc = Document::new("RoundTrip");
        doc.apply_op(Op::AddElement {
            element: sample_wall(1),
        })
        .unwrap();
        doc.save_atomic(&path).unwrap();
        let loaded = Document::load(&path).unwrap();
        assert_eq!(loaded.metadata.project_name, "RoundTrip");
        assert_eq!(loaded.elements.len(), 1);
        assert_eq!(loaded.writer_nonce, 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
