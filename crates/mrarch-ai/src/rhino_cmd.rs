//! Rhino-style command-line parser, case-insensitive alias engine, relative (`@dx,dy`)
//! and polar (`@len<deg`) coordinate evaluator, and live command autocomplete.

use crate::nurbs_geom::{
    build_nurbs_arc_3pt, build_nurbs_arc_curve, build_nurbs_circle_curve, build_nurbs_disk_surface,
    build_nurbs_extruded_curve_surface, build_nurbs_interp_curve, build_nurbs_loft_surface,
    build_nurbs_vault_surface, extract_element_profile_curve,
};
use mrarch_core::units::signed_area_2d;
use mrarch_core::{
    parse_length_mm, BBox3d, BimElement, BodyMesh, CommandExecutor, DeltaReport, Document,
    ElementCategory, ElementId, NurbsCurveData, Op, OpeningKind, Plane3d, RoofKind, SectionPlane,
    Story, StoryId, Vec2d, Vec3d, WallJustification,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use thiserror::Error;

/// Maximum total number of columns allowed in a single `COLGRID` / `bim_column_grid` / voice grid batch.
pub const MAX_COLUMN_GRID_COUNT: usize = 2_500;

/// Validates `nx × ny` column grid dimensions using checked arithmetic against [`MAX_COLUMN_GRID_COUNT`].
pub(crate) fn validate_column_grid_dims(
    nx: usize,
    ny: usize,
) -> Result<usize, mrarch_core::CoreError> {
    if nx == 0 || ny == 0 {
        return Err(mrarch_core::CoreError::InvalidGeometry(format!(
            "column grid nx and ny must be >= 1 (max {MAX_COLUMN_GRID_COUNT} columns)"
        )));
    }
    let Some(total) = nx
        .checked_mul(ny)
        .filter(|&n| (1..=MAX_COLUMN_GRID_COUNT).contains(&n))
    else {
        return Err(mrarch_core::CoreError::InvalidGeometry(format!(
            "column grid {nx}x{ny} exceeds maximum allowed count ({MAX_COLUMN_GRID_COUNT} columns)"
        )));
    };
    Ok(total)
}

/// Builds a cascade-safe [`Op`] to delete `ids`:
/// 1. Validates every target ID exists in `doc.elements`.
/// 2. Deduplicates duplicate target IDs.
/// 3. Omits redundant `RemoveElement` ops for hosted `Opening`s whose `host_wall_id`
///    is also being deleted in the same batch (preventing post-cascade `ElementNotFound`).
pub(crate) fn build_cascade_safe_delete_op(
    doc: &Document,
    ids: &[ElementId],
) -> Result<Op, mrarch_core::CoreError> {
    let mut unique = Vec::with_capacity(ids.len());
    for &id in ids {
        if !doc.elements.contains_key(&id) {
            return Err(mrarch_core::CoreError::ElementNotFound(id));
        }
        unique.push(id);
    }
    unique.sort_unstable();
    unique.dedup();

    let walls_to_delete: BTreeSet<ElementId> = unique
        .iter()
        .copied()
        .filter(|id| matches!(doc.elements.get(id), Some(BimElement::Wall { .. })))
        .collect();

    unique.retain(|id| match doc.elements.get(id) {
        Some(BimElement::Opening { host_wall_id, .. }) => !walls_to_delete.contains(host_wall_id),
        _ => true,
    });

    // Place standalone opening deletions before any other removals
    unique.sort_by_key(|id| !matches!(doc.elements.get(id), Some(BimElement::Opening { .. })));

    let mut ops: Vec<Op> = unique
        .into_iter()
        .map(|id| Op::RemoveElement { id })
        .collect();
    if ops.len() == 1 {
        Ok(ops.pop().expect("len == 1"))
    } else {
        Ok(Op::Batch { ops })
    }
}

/// Computes the net [`DeltaReport`] between `before` and `doc.elements`, reconciling
/// elements added-then-modified or added-then-removed across multi-step operations.
pub(crate) fn diff_elements_report(
    before: &BTreeMap<ElementId, BimElement>,
    doc: &Document,
) -> DeltaReport {
    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut removed = Vec::new();

    for (id, after_el) in &doc.elements {
        match before.get(id) {
            None => added.push(*id),
            Some(before_el) if before_el != after_el => modified.push(*id),
            Some(_) => {}
        }
    }
    for id in before.keys() {
        if !doc.elements.contains_key(id) {
            removed.push(*id);
        }
    }

    doc.build_report(added, modified, removed)
}

#[derive(Debug, Error)]
pub enum RhinoCmdError {
    #[error("Empty command input")]
    EmptyCommand,
    #[error("Unknown command or alias: '{0}'")]
    UnknownCommand(String),
    #[error("Syntax error in {command}: {reason}")]
    Syntax {
        command: &'static str,
        reason: String,
    },
    #[error("Coordinate error in '{0}': {1}")]
    InvalidCoordinate(String, String),
    #[error("Document error: {0}")]
    Core(#[from] mrarch_core::CoreError),
}

/// Autocomplete suggestion entry for the Studio Command Bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandHint {
    pub alias: String,
    pub canonical: String,
    pub syntax: String,
    pub description: String,
}

struct CommandSpec {
    alias: &'static str,
    canonical: &'static str,
    extra_aliases: &'static [&'static str],
    syntax: &'static str,
    description: &'static str,
}

const COMMAND_CATALOG: &[CommandSpec] = &[
    CommandSpec {
        alias: "WA",
        canonical: "Wall",
        extra_aliases: &[],
        syntax: "WA <x1,y1> <x2,y2> [thick=240mm] [h=3300mm] [story=1] [mat=...]",
        description: "Create wall segment(s) supporting absolute, @dx,dy relative, and @len<deg polar coordinates.",
    },
    CommandSpec {
        alias: "REC",
        canonical: "RectWall",
        extra_aliases: &["RECT"],
        syntax: "REC <x,y> <w> <d> [thick=240mm] [h=3300mm] [mat=...]",
        description: "Create 4 enclosed perimeter walls in one atomic batch with outward exterior orientation.",
    },
    CommandSpec {
        alias: "WIN",
        canonical: "Window",
        extra_aliases: &[],
        syntax: "WIN <wall_id|selected> [offset=mid|<len>] [w=1800mm] [h=1500mm] [sill=900mm]",
        description: "Place a parametric glazed window hosted on a wall.",
    },
    CommandSpec {
        alias: "DR",
        canonical: "Door",
        extra_aliases: &[],
        syntax: "DR <wall_id|selected> [offset=mid|<len>] [w=1000mm] [h=2200mm] [sill=0]",
        description: "Place a parametric door hosted on a wall (supports sill=0 and full-height doors).",
    },
    CommandSpec {
        alias: "ARCH",
        canonical: "Archway",
        extra_aliases: &[],
        syntax: "ARCH <wall_id|selected> [offset=mid|<len>] [w=1500mm] [h=2400mm]",
        description: "Place an unglazed archway opening hosted on a wall (excluded from glazing WWR).",
    },
    CommandSpec {
        alias: "SL",
        canonical: "Slab",
        extra_aliases: &[],
        syntax: "SL <x,y> <w> <d> [thick=200mm] [z=0] [mat=...]",
        description: "Create a rectangular structural floor or roof slab.",
    },
    CommandSpec {
        alias: "SLPOLY",
        canonical: "SlabPoly",
        extra_aliases: &[],
        syntax: "SLPOLY <x1,y1> <x2,y2> <x3,y3> ... [thick=200mm] [z=0] [mat=...]",
        description: "Create a polygonal slab from 3 or more 2D vertices.",
    },
    CommandSpec {
        alias: "COL",
        canonical: "Column",
        extra_aliases: &[],
        syntax: "COL <x,y> [w=400mm] [d=400mm] [h=3300mm] [round] [mat=...]",
        description: "Place a rectangular or circular structural column.",
    },
    CommandSpec {
        alias: "COLGRID",
        canonical: "ColGrid",
        extra_aliases: &["COLUMNGRID"],
        syntax: "COLGRID <nx> <ny> <sx> <sy> [origin=0,0] [d=300mm] [h=3300mm] [round] [mat=...]",
        description: "Generate an nx-by-ny structural column grid in one atomic batch.",
    },
    CommandSpec {
        alias: "RF",
        canonical: "Roof",
        extra_aliases: &[],
        syntax: "RF <gable|shed|flat> <x,y> <w> <d> [z=3300mm] [pitch=22] [overhang=600mm] [ridge=x|y] [thick=220mm]",
        description: "Create a parametric gable, shed, or flat roof over a rectangular footprint.",
    },
    CommandSpec {
        alias: "ST",
        canonical: "Stair",
        extra_aliases: &[],
        syntax: "ST <x1,y1> <x2,y2> [w=1200mm] [rise=3300mm] [steps=18]",
        description: "Create a straight flight stair checked against the Blondel comfort formula.",
    },
    CommandSpec {
        alias: "RM",
        canonical: "Room",
        extra_aliases: &[],
        syntax: "RM <name> <x,y> <w> <d> [cat=Interior]",
        description: "Define an architectural room boundary and program category.",
    },
    CommandSpec {
        alias: "BOX",
        canonical: "Box",
        extra_aliases: &[],
        syntax: "BOX <x,y,z> <w> <d> <h> [name=...]",
        description: "Create a watertight DirectSolid box massing primitive.",
    },
    CommandSpec {
        alias: "M",
        canonical: "Move",
        extra_aliases: &[],
        syntax: "M <id|selected> <dx,dy,dz>",
        description: "Translate one or more elements by a 3D millimeter vector.",
    },
    CommandSpec {
        alias: "RO",
        canonical: "Rotate",
        extra_aliases: &[],
        syntax: "RO <id|selected> <deg> [origin|pivot=x,y]",
        description: "Rotate elements in plan around their collective bounding-box center, world origin, or custom pivot.",
    },
    CommandSpec {
        alias: "DEL",
        canonical: "Delete",
        extra_aliases: &["ERASE"],
        syntax: "DEL <id|selected>",
        description: "Delete element(s) and cascade hosted wall openings cleanly.",
    },
    CommandSpec {
        alias: "SEL",
        canonical: "Select",
        extra_aliases: &[],
        syntax: "SEL <id|all|none|walls|windows|doors|columns>",
        description: "Update active document selection by ID or semantic category filter.",
    },
    CommandSpec {
        alias: "SEC",
        canonical: "Section",
        extra_aliases: &[],
        syntax: "SEC <z|y|off> [pos]",
        description: "Configure or disable the live architectural section cut plane.",
    },
    CommandSpec {
        alias: "STORY",
        canonical: "Story",
        extra_aliases: &["LEVEL"],
        syntax: "STORY <name> <elev> <h>",
        description: "Create or update an architectural story datum.",
    },
    CommandSpec {
        alias: "UNDO",
        canonical: "Undo",
        extra_aliases: &["U"],
        syntax: "UNDO",
        description: "Undo the most recent document transaction.",
    },
    CommandSpec {
        alias: "REDO",
        canonical: "Redo",
        extra_aliases: &[],
        syntax: "REDO",
        description: "Redo the most recently undone document transaction.",
    },
    CommandSpec {
        alias: "DEMO",
        canonical: "Demo",
        extra_aliases: &[],
        syntax: "DEMO",
        description: "Populate a courtyard pavilion showcase scene in one atomic batch.",
    },
    CommandSpec {
        alias: "CIRCLE",
        canonical: "Circle",
        extra_aliases: &["CIR"],
        syntax: "CIRCLE <cx,cy[,cz]> <r> [col] [h=...] [thick=0mm] [mat=...]",
        description: "Create an exact rational quadratic NURBS circle surface or circular column.",
    },
    CommandSpec {
        alias: "ARC",
        canonical: "Arc",
        extra_aliases: &[],
        syntax: "ARC <p1> <p2> <p3> | ARC <cx,cy[,cz]> <r> <start_deg> <end_deg> [extrude=600mm]",
        description: "Create an exact rational quadratic NURBS circular arc/arch surface.",
    },
    CommandSpec {
        alias: "INTERPCRV",
        canonical: "InterpCrv",
        extra_aliases: &["CRV", "SPLINE", "NURBSCRV"],
        syntax: "INTERPCRV <p1> <p2> <p3> [p4 ...] [deg=3] [extrude=300mm] [thick=0mm]",
        description: "Fit an interpolating NURBS curve ribbon through 2D/3D points.",
    },
    CommandSpec {
        alias: "LOFT",
        canonical: "Loft",
        extra_aliases: &[],
        syntax: "LOFT [<id1> <id2> ...] | LOFT <p1..> | <q1..> [thick=120mm] [mat=...]",
        description: "Loft 2 or more NURBS profile curves into a freeform NurbsSurface.",
    },
    CommandSpec {
        alias: "VAULT",
        canonical: "Vault",
        extra_aliases: &["CANOPY", "SHELL"],
        syntax: "VAULT [<x,y[,z]>] <span_w> <depth_d> [rise=1800mm] [z=3300mm] [thick=120mm] [mat=...]",
        description: "Generate a doubly-curved rational NURBS vault or architectural canopy.",
    },
];

/// Returns ranked autocomplete command hints matching `prefix` (case-insensitive).
pub fn suggest_commands(prefix: &str) -> Vec<CommandHint> {
    let trimmed = prefix.trim_start();
    let head = trimmed.split_whitespace().next().unwrap_or("");
    let needle = head.to_ascii_uppercase();

    if needle.is_empty() {
        return COMMAND_CATALOG
            .iter()
            .map(|spec| CommandHint {
                alias: spec.alias.to_string(),
                canonical: spec.canonical.to_string(),
                syntax: spec.syntax.to_string(),
                description: spec.description.to_string(),
            })
            .collect();
    }

    let mut scored: Vec<(u8, usize, &CommandSpec)> = Vec::new();
    for (idx, spec) in COMMAND_CATALOG.iter().enumerate() {
        let alias_up = spec.alias.to_ascii_uppercase();
        let canon_up = spec.canonical.to_ascii_uppercase();
        let rank = if alias_up == needle {
            Some(0)
        } else if canon_up == needle
            || spec
                .extra_aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&needle))
        {
            Some(1)
        } else if alias_up.starts_with(&needle) {
            Some(2)
        } else if canon_up.starts_with(&needle)
            || spec
                .extra_aliases
                .iter()
                .any(|a| a.to_ascii_uppercase().starts_with(&needle))
        {
            Some(3)
        } else {
            None
        };
        if let Some(r) = rank {
            scored.push((r, idx, spec));
        }
    }

    scored.sort_by_key(|&(r, idx, _)| (r, idx));
    scored
        .into_iter()
        .map(|(_, _, spec)| CommandHint {
            alias: spec.alias.to_string(),
            canonical: spec.canonical.to_string(),
            syntax: spec.syntax.to_string(),
            description: spec.description.to_string(),
        })
        .collect()
}

/// Convenience function executing a single Rhino command or `;`-separated macro.
pub fn execute_rhino_command(doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
    RhinoCommandExecutor::new().execute_text(doc, input)
}

#[derive(Debug, Clone, Default)]
struct CurveRegistry {
    by_id: BTreeMap<ElementId, (NurbsCurveData, BimElement)>,
    archived: BTreeMap<ElementId, (NurbsCurveData, BimElement)>,
    order: Vec<ElementId>,
}

impl CurveRegistry {
    fn record(&mut self, id: ElementId, curve: NurbsCurveData, element_snapshot: BimElement) {
        self.archived.remove(&id);
        self.by_id.insert(id, (curve, element_snapshot));
        self.order.retain(|&eid| eid != id);
        self.order.push(id);
    }

    /// Prunes deleted/undone entries, restores `REDO`-recovered entries, and refreshes
    /// curves whose live `BimElement` was moved/rotated/edited.
    fn reconcile_with_doc(&mut self, doc: &Document) {
        let keys: Vec<ElementId> = self.by_id.keys().copied().collect();
        for id in keys {
            match doc.elements.get(&id) {
                None => {
                    if let Some(entry) = self.by_id.remove(&id) {
                        self.archived.insert(id, entry);
                    }
                    self.order.retain(|&eid| eid != id);
                }
                Some(live_el) => {
                    let unchanged = self.by_id.get(&id).is_some_and(|(_, snap)| snap == live_el);
                    if !unchanged {
                        if let Some(fresh_crv) = extract_element_profile_curve(doc, live_el) {
                            self.by_id.insert(id, (fresh_crv, live_el.clone()));
                        } else {
                            self.by_id.remove(&id);
                            self.order.retain(|&eid| eid != id);
                        }
                    }
                }
            }
        }

        let arch_keys: Vec<ElementId> = self.archived.keys().copied().collect();
        for id in arch_keys {
            if let Some(live_el) = doc.elements.get(&id) {
                let matches_arch = self
                    .archived
                    .get(&id)
                    .is_some_and(|(_, snap)| snap == live_el);
                if matches_arch {
                    if let Some(entry) = self.archived.remove(&id) {
                        self.by_id.insert(id, entry);
                        if !self.order.contains(&id) {
                            self.order.push(id);
                        }
                    }
                } else {
                    self.archived.remove(&id);
                }
            }
        }

        self.order.retain(|id| self.by_id.contains_key(id));
    }
}

/// Stateful, thread-safe Rhino command & alias executor tracking the active 2D cursor endpoint
/// for consecutive relative (`@dx,dy`) and polar (`@len<deg`) commands, plus authored NURBS curves.
#[derive(Debug)]
pub struct RhinoCommandExecutor {
    last_point: Mutex<Vec2d>,
    curves: Mutex<CurveRegistry>,
}

impl Default for RhinoCommandExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl RhinoCommandExecutor {
    pub fn new() -> Self {
        Self {
            last_point: Mutex::new(Vec2d::ZERO),
            curves: Mutex::new(CurveRegistry::default()),
        }
    }

    pub fn last_point(&self) -> Vec2d {
        *self.last_point.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_last_point(&self, pt: Vec2d) {
        *self.last_point.lock().unwrap_or_else(|e| e.into_inner()) = pt;
    }

    pub fn recorded_curve(&self, id: ElementId) -> Option<NurbsCurveData> {
        self.curves
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_id
            .get(&id)
            .map(|(crv, _)| crv.clone())
    }

    pub fn reset_cursor(&self) {
        self.set_last_point(Vec2d::ZERO);
        *self.curves.lock().unwrap_or_else(|e| e.into_inner()) = CurveRegistry::default();
    }

    pub fn suggest_commands(&self, prefix: &str) -> Vec<CommandHint> {
        suggest_commands(prefix)
    }

    pub fn execute_command(
        &self,
        doc: &mut Document,
        input: &str,
    ) -> Result<DeltaReport, RhinoCmdError> {
        let statements = split_statements(input);
        if statements.is_empty() {
            return Err(RhinoCmdError::EmptyCommand);
        }

        // Prevent stale cursor leakage if this executor is reused on a brand-new empty Document
        if doc.revision == 0 && doc.elements.is_empty() {
            self.reset_cursor();
        }

        if statements.len() == 1 {
            let mut cursor = self.last_point();
            let mut curve_reg = self
                .curves
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let prev_next_el = doc.next_element_id;
            let prev_next_story = doc.next_story_id;
            match execute_single_statement(doc, &statements[0], &mut cursor, &mut curve_reg) {
                Ok(report) => {
                    self.set_last_point(cursor);
                    *self.curves.lock().unwrap_or_else(|e| e.into_inner()) = curve_reg;
                    return Ok(report);
                }
                Err(err) => {
                    doc.next_element_id = prev_next_el;
                    doc.next_story_id = prev_next_story;
                    return Err(err);
                }
            }
        }

        // Multi-statement macro: roll back cleanly if any statement fails, and compute net DeltaReport
        let backup = doc.clone();
        let initial_cursor = self.last_point();
        let initial_curves = self
            .curves
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut cursor = initial_cursor;
        let mut curve_reg = initial_curves.clone();
        let mut extra_warnings: Vec<String> = Vec::new();

        for stmt in &statements {
            match execute_single_statement(doc, stmt, &mut cursor, &mut curve_reg) {
                Ok(rep) => {
                    for w in rep.warnings {
                        if !extra_warnings.contains(&w) {
                            extra_warnings.push(w);
                        }
                    }
                }
                Err(err) => {
                    *doc = backup;
                    self.set_last_point(initial_cursor);
                    *self.curves.lock().unwrap_or_else(|e| e.into_inner()) = initial_curves;
                    return Err(err);
                }
            }
        }

        self.set_last_point(cursor);
        *self.curves.lock().unwrap_or_else(|e| e.into_inner()) = curve_reg;
        let mut net_report = diff_elements_report(&backup.elements, doc);
        for w in extra_warnings {
            if !net_report.warnings.contains(&w) {
                net_report.warnings.push(w);
            }
        }
        Ok(net_report)
    }
}

impl CommandExecutor for RhinoCommandExecutor {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
        self.execute_command(doc, input).map_err(|e| e.to_string())
    }
}

/// Splits a script string on unquoted `;` or `\n` delimiters using `char` iterators.
fn split_statements(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;

    for ch in input.chars() {
        match in_quote {
            Some(q) => {
                cur.push(ch);
                if ch == q {
                    in_quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => {
                    in_quote = Some(ch);
                    cur.push(ch);
                }
                ';' | '\n' | '\r' => {
                    let trimmed = cur.trim();
                    if !trimmed.is_empty() {
                        out.push(trimmed.to_string());
                    }
                    cur.clear();
                }
                _ => cur.push(ch),
            },
        }
    }

    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}

/// Tokenizes a single Rhino command statement respecting single/double quotes (including `key="val"`).
fn tokenize_command(stmt: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut had_quote = false;

    for ch in stmt.chars() {
        match in_quote {
            Some(q) => {
                if ch == q {
                    in_quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => {
                    in_quote = Some(ch);
                    had_quote = true;
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() || had_quote {
                        tokens.push(std::mem::take(&mut cur));
                        had_quote = false;
                    }
                }
                _ => cur.push(ch),
            },
        }
    }

    if !cur.is_empty() || had_quote {
        tokens.push(cur);
    }
    tokens
}

#[derive(Debug, Default)]
struct ParsedArgs {
    positional: Vec<String>,
    kv: BTreeMap<String, String>,
    flags: Vec<String>,
}

impl ParsedArgs {
    fn from_tokens(tokens: &[String]) -> Self {
        let mut positional = Vec::new();
        let mut kv = BTreeMap::new();
        let mut flags = Vec::new();

        for tok in tokens {
            if let Some((k, v)) = split_kv(tok) {
                kv.insert(k.to_ascii_lowercase(), v.to_string());
            } else {
                let lower = tok.to_ascii_lowercase();
                if matches!(lower.as_str(), "round" | "circular") {
                    flags.push(lower);
                } else {
                    positional.push(tok.clone());
                }
            }
        }
        Self {
            positional,
            kv,
            flags,
        }
    }

    fn get_opt(&self, keys: &[&str]) -> Option<&str> {
        for &k in keys {
            if let Some(v) = self.kv.get(k) {
                return Some(v.as_str());
            }
        }
        None
    }

    fn get_len(
        &self,
        cmd: &'static str,
        keys: &[&str],
        default_mm: f64,
    ) -> Result<f64, RhinoCmdError> {
        match self.get_opt(keys) {
            Some(raw) => parse_length_mm(raw).map_err(|e| RhinoCmdError::Syntax {
                command: cmd,
                reason: e.to_string(),
            }),
            None => Ok(default_mm),
        }
    }

    fn get_story(
        &self,
        cmd: &'static str,
        default_story: StoryId,
    ) -> Result<StoryId, RhinoCmdError> {
        match self.get_opt(&["story", "story_id", "level"]) {
            Some(raw) => raw.parse::<StoryId>().map_err(|_| RhinoCmdError::Syntax {
                command: cmd,
                reason: format!("invalid story ID '{raw}'"),
            }),
            None => Ok(default_story),
        }
    }

    fn has_round_flag(&self) -> bool {
        if self.flags.iter().any(|f| f == "round" || f == "circular") {
            return true;
        }
        if let Some(v) = self.get_opt(&["round", "circular"]) {
            return matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
        }
        false
    }
}

fn split_kv(tok: &str) -> Option<(&str, &str)> {
    let mut eq_byte = None;
    for (idx, ch) in tok.char_indices() {
        if ch == '=' {
            eq_byte = Some(idx);
            break;
        }
    }
    let idx = eq_byte?;
    if idx == 0 {
        return None;
    }
    let key = &tok[..idx];
    let val = &tok[idx + 1..];
    if key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some((key, val))
    } else {
        None
    }
}

/// Exact cardinal cosine/sine to avoid `1e-16` drift on 90-degree multiples.
pub(crate) fn exact_cos_sin_deg(deg: f64) -> (f64, f64) {
    let rem = deg.rem_euclid(360.0);
    if rem.abs() < 1e-12 || (rem - 360.0).abs() < 1e-12 {
        (1.0, 0.0)
    } else if (rem - 90.0).abs() < 1e-12 {
        (0.0, 1.0)
    } else if (rem - 180.0).abs() < 1e-12 {
        (-1.0, 0.0)
    } else if (rem - 270.0).abs() < 1e-12 {
        (0.0, -1.0)
    } else {
        let rad = deg.to_radians();
        (rad.cos(), rad.sin())
    }
}

fn parse_angle_deg(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower
        .strip_suffix("deg")
        .or_else(|| lower.strip_suffix('°'))
        .unwrap_or(&lower)
        .trim();
    let deg = stripped
        .parse::<f64>()
        .map_err(|_| format!("invalid angle '{raw}'"))?;
    if !deg.is_finite() {
        return Err(format!("non-finite angle '{raw}'"));
    }
    Ok(deg)
}

/// Evaluates a 2D coordinate (`x,y`, `@dx,dy`, or `@len<deg`) relative to `anchor`.
pub fn parse_coord_2d(raw: &str, anchor: Vec2d) -> Result<Vec2d, RhinoCmdError> {
    let s = raw.trim();
    if let Some(rel) = s.strip_prefix('@') {
        if let Some((len_part, ang_part)) = rel.split_once('<') {
            let len = parse_length_mm(len_part)
                .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
            let deg = parse_angle_deg(ang_part)
                .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e))?;
            let (c, sn) = exact_cos_sin_deg(deg);
            return Ok(anchor + Vec2d::new(len * c, len * sn));
        }
        let parts: Vec<&str> = rel.split(',').collect();
        if parts.len() != 2 {
            return Err(RhinoCmdError::InvalidCoordinate(
                raw.into(),
                "expected @dx,dy (2 components) or @len<deg".into(),
            ));
        }
        let dx = parse_length_mm(parts[0])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
        let dy = parse_length_mm(parts[1])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
        return Ok(anchor + Vec2d::new(dx, dy));
    }

    let body = if (s.starts_with('w') || s.starts_with('W'))
        && s.chars()
            .nth(1)
            .is_some_and(|c| c.is_ascii_digit() || c == '+' || c == '-' || c == '.')
    {
        &s[1..]
    } else {
        s
    };

    let parts: Vec<&str> = body.split(',').collect();
    if parts.len() != 2 {
        return Err(RhinoCmdError::InvalidCoordinate(
            raw.into(),
            "expected x,y (2 components) coordinate".into(),
        ));
    }
    let x = parse_length_mm(parts[0])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    let y = parse_length_mm(parts[1])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    Ok(Vec2d::new(x, y))
}

/// Evaluates a 3D coordinate (`x,y,z`, `x,y`, or `@dx,dy,dz`) relative to `anchor`.
pub fn parse_coord_3d(raw: &str, anchor: Vec2d) -> Result<Vec3d, RhinoCmdError> {
    let s = raw.trim();
    if let Some(rel) = s.strip_prefix('@') {
        let parts: Vec<&str> = rel.split(',').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return Err(RhinoCmdError::InvalidCoordinate(
                raw.into(),
                "expected @dx,dy,dz".into(),
            ));
        }
        let dx = parse_length_mm(parts[0])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
        let dy = parse_length_mm(parts[1])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
        let dz = if parts.len() == 3 {
            parse_length_mm(parts[2])
                .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?
        } else {
            0.0
        };
        return Ok(Vec3d::new(anchor.x + dx, anchor.y + dy, dz));
    }

    let body = if (s.starts_with('w') || s.starts_with('W'))
        && s.chars()
            .nth(1)
            .is_some_and(|c| c.is_ascii_digit() || c == '+' || c == '-' || c == '.')
    {
        &s[1..]
    } else {
        s
    };

    let parts: Vec<&str> = body.split(',').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err(RhinoCmdError::InvalidCoordinate(
            raw.into(),
            "expected x,y,z coordinate".into(),
        ));
    }
    let x = parse_length_mm(parts[0])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    let y = parse_length_mm(parts[1])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    let z = if parts.len() == 3 {
        parse_length_mm(parts[2])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?
    } else {
        0.0
    };
    Ok(Vec3d::new(x, y, z))
}

fn parse_delta_3d(raw: &str) -> Result<Vec3d, RhinoCmdError> {
    let s = raw.trim().strip_prefix('@').unwrap_or(raw.trim());
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err(RhinoCmdError::InvalidCoordinate(
            raw.into(),
            "expected dx,dy,dz displacement".into(),
        ));
    }
    let dx = parse_length_mm(parts[0])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    let dy = parse_length_mm(parts[1])
        .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?;
    let dz = if parts.len() == 3 {
        parse_length_mm(parts[2])
            .map_err(|e| RhinoCmdError::InvalidCoordinate(raw.into(), e.to_string()))?
    } else {
        0.0
    };
    Ok(Vec3d::new(dx, dy, dz))
}

fn parse_justification(raw: Option<&str>) -> Result<WallJustification, RhinoCmdError> {
    match raw.map(|s| s.to_ascii_lowercase()) {
        None => Ok(WallJustification::Center),
        Some(s) if s == "center" || s == "c" => Ok(WallJustification::Center),
        Some(s) if s == "left" || s == "l" => Ok(WallJustification::Left),
        Some(s) if s == "right" || s == "r" => Ok(WallJustification::Right),
        Some(other) => Err(RhinoCmdError::Syntax {
            command: "WA",
            reason: format!("unknown justification '{other}' (expected center|left|right)"),
        }),
    }
}

fn resolve_target_ids(
    cmd: &'static str,
    spec: &str,
    doc: &Document,
) -> Result<Vec<ElementId>, RhinoCmdError> {
    if spec.eq_ignore_ascii_case("selected") || spec.eq_ignore_ascii_case("sel") {
        if doc.active_selection.is_empty() {
            return Err(RhinoCmdError::Syntax {
                command: cmd,
                reason: "active selection is empty".into(),
            });
        }
        let mut ids = Vec::with_capacity(doc.active_selection.len());
        for &id in &doc.active_selection {
            if !doc.elements.contains_key(&id) {
                return Err(RhinoCmdError::Core(
                    mrarch_core::CoreError::ElementNotFound(id),
                ));
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        return Ok(ids);
    }

    let mut ids = Vec::new();
    for piece in spec.split(',') {
        let cleaned = piece.trim().strip_prefix('#').unwrap_or(piece.trim());
        let id = cleaned
            .parse::<ElementId>()
            .map_err(|_| RhinoCmdError::Syntax {
                command: cmd,
                reason: format!("invalid element target '{spec}'"),
            })?;
        if !doc.elements.contains_key(&id) {
            return Err(RhinoCmdError::Core(
                mrarch_core::CoreError::ElementNotFound(id),
            ));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(RhinoCmdError::Syntax {
            command: cmd,
            reason: "no target element IDs provided".into(),
        });
    }
    Ok(ids)
}

fn resolve_host_wall(
    cmd: &'static str,
    spec: Option<&str>,
    doc: &Document,
) -> Result<(ElementId, Vec2d, Vec2d), RhinoCmdError> {
    let wall_id = match spec {
        None => {
            let walls: Vec<ElementId> = doc
                .active_selection
                .iter()
                .copied()
                .filter(|id| matches!(doc.elements.get(id), Some(BimElement::Wall { .. })))
                .collect();
            if walls.len() == 1 {
                walls[0]
            } else {
                return Err(RhinoCmdError::Syntax {
                    command: cmd,
                    reason: "specify <wall_id|selected> (need exactly 1 selected wall)".into(),
                });
            }
        }
        Some(s) if s.eq_ignore_ascii_case("selected") || s.eq_ignore_ascii_case("sel") => {
            let walls: Vec<ElementId> = doc
                .active_selection
                .iter()
                .copied()
                .filter(|id| matches!(doc.elements.get(id), Some(BimElement::Wall { .. })))
                .collect();
            if walls.is_empty() {
                return Err(RhinoCmdError::Syntax {
                    command: cmd,
                    reason: "no wall is currently selected".into(),
                });
            }
            if walls.len() > 1 {
                return Err(RhinoCmdError::Syntax {
                    command: cmd,
                    reason: format!(
                        "multiple walls selected ({walls:?}); select one wall or pass explicit wall_id"
                    ),
                });
            }
            walls[0]
        }
        Some(s) => {
            let cleaned = s.trim().strip_prefix('#').unwrap_or(s.trim());
            cleaned
                .parse::<ElementId>()
                .map_err(|_| RhinoCmdError::Syntax {
                    command: cmd,
                    reason: format!("invalid wall target '{s}'"),
                })?
        }
    };

    match doc.elements.get(&wall_id) {
        Some(BimElement::Wall { start, end, .. }) => Ok((wall_id, *start, *end)),
        _ => Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidHostWall(wall_id),
        )),
    }
}

pub(crate) struct RectWallsSpec<'a> {
    pub origin: Vec2d,
    pub width_mm: f64,
    pub depth_mm: f64,
    pub thickness_mm: f64,
    pub height_mm: f64,
    pub story_id: StoryId,
    pub material: &'a str,
}

/// Builds 4 enclosed rectangular perimeter walls in one `Op::Batch`, setting
/// `exterior_side_left` consistently outward regardless of winding.
pub(crate) fn build_rect_walls_batch(
    doc: &mut Document,
    spec: RectWallsSpec<'_>,
) -> Result<Op, RhinoCmdError> {
    let RectWallsSpec {
        origin,
        width_mm,
        depth_mm,
        thickness_mm,
        height_mm,
        story_id,
        material,
    } = spec;
    if !width_mm.is_finite() || !depth_mm.is_finite() || width_mm <= 0.0 || depth_mm <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("rectangle width and depth must be > 0".into()),
        ));
    }
    let pts = Document::rect_loop(origin.x, origin.y, width_mm, depth_mm);
    // For CCW loops (`signed_area > 0`), left normal points inward, so exterior is on the right (`false`).
    let exterior_side_left = signed_area_2d(&pts) < 0.0;
    let labels = ["South Wall", "East Wall", "North Wall", "West Wall"];
    let mut ops = Vec::with_capacity(4);
    for i in 0..4 {
        let id = doc.alloc_element_id();
        ops.push(Op::AddElement {
            element: BimElement::Wall {
                id,
                name: format!("{} #{id}", labels[i]),
                story_id,
                layer: "Walls".into(),
                start: pts[i],
                end: pts[(i + 1) % 4],
                thickness_mm,
                height_mm,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left,
                material: material.to_string(),
            },
        });
    }
    Ok(Op::Batch { ops })
}

/// Translates a `BimElement` by `(dx, dy, dz)` in millimeters.
pub(crate) fn translate_element(
    el: &BimElement,
    delta: Vec3d,
    doc: &Document,
    moved_wall_ids: &[ElementId],
) -> BimElement {
    let d2 = Vec2d::new(delta.x, delta.y);
    let mut cloned = el.clone();
    match &mut cloned {
        BimElement::Wall {
            start,
            end,
            base_offset_mm,
            ..
        } => {
            *start += d2;
            *end += d2;
            *base_offset_mm += delta.z;
        }
        BimElement::Opening {
            host_wall_id,
            offset_along_mm,
            sill_height_mm,
            ..
        } => {
            if !moved_wall_ids.contains(host_wall_id) {
                if let Some(BimElement::Wall { start, end, .. }) = doc.elements.get(host_wall_id) {
                    let span = *end - *start;
                    let len = span.length();
                    if len > 1e-9 {
                        let axis = span / len;
                        *offset_along_mm += d2.dot(axis);
                    }
                }
                *sill_height_mm = (*sill_height_mm + delta.z).max(0.0);
            }
        }
        BimElement::Slab {
            outer_loop,
            holes,
            offset_mm,
            ..
        } => {
            for p in outer_loop {
                *p += d2;
            }
            for hole in holes {
                for p in hole {
                    *p += d2;
                }
            }
            *offset_mm += delta.z;
        }
        BimElement::Column { center, .. } => {
            *center += d2;
        }
        BimElement::Roof {
            footprint,
            base_elevation_mm,
            ..
        } => {
            for p in footprint {
                *p += d2;
            }
            *base_elevation_mm += delta.z;
        }
        BimElement::Stair { start, end, .. } => {
            *start += d2;
            *end += d2;
        }
        BimElement::Room { boundary, .. } => {
            for p in boundary {
                *p += d2;
            }
        }
        BimElement::DirectSolid { mesh, .. } => {
            for v in &mut mesh.vertices {
                *v += delta;
            }
            for face in &mut mesh.faces {
                for v in &mut face.outer_loop {
                    *v += delta;
                }
                for hole in &mut face.holes {
                    for v in hole {
                        *v += delta;
                    }
                }
            }
            for edge in &mut mesh.edges {
                edge.a += delta;
                edge.b += delta;
            }
        }
        BimElement::NurbsSurface { surface, .. } => {
            for row in &mut surface.control_grid {
                for p in row {
                    *p += delta;
                }
            }
        }
    }
    cloned
}

/// Collects diagnostic warnings when a non-zero vertical `dz` translation is applied
/// to story-bound elements (`Column`, `Stair`, `Room`) that lack a vertical offset field.
pub(crate) fn collect_story_bound_dz_warnings(
    doc: &Document,
    ids: &[ElementId],
    dz: f64,
) -> Vec<String> {
    if dz.abs() <= 1e-9 {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    for id in ids {
        let kind_label = match doc.elements.get(id) {
            Some(BimElement::Column { .. }) => Some("Column"),
            Some(BimElement::Stair { .. }) => Some("Stair"),
            Some(BimElement::Room { .. }) => Some("Room"),
            _ => None,
        };
        if let Some(kind) = kind_label {
            warnings.push(format!(
                "{kind} #{id} is story-bound; vertical translation dz={dz:.1} mm was ignored"
            ));
        }
    }
    warnings
}

/// Computes the collective 2D XY bounding-box center of the given elements for rotation pivot.
pub(crate) fn compute_elements_pivot_2d(doc: &Document, ids: &[ElementId]) -> Vec2d {
    let mut pts = Vec::new();
    for id in ids {
        let Some(el) = doc.elements.get(id) else {
            continue;
        };
        match el {
            BimElement::Wall { start, end, .. } | BimElement::Stair { start, end, .. } => {
                pts.push(Vec3d::new(start.x, start.y, 0.0));
                pts.push(Vec3d::new(end.x, end.y, 0.0));
            }
            BimElement::Column {
                center,
                width_mm,
                depth_mm,
                ..
            } => {
                let hw = width_mm * 0.5;
                let hd = depth_mm * 0.5;
                pts.push(Vec3d::new(center.x - hw, center.y - hd, 0.0));
                pts.push(Vec3d::new(center.x + hw, center.y + hd, 0.0));
            }
            BimElement::Slab { outer_loop, .. } => {
                for p in outer_loop {
                    pts.push(Vec3d::new(p.x, p.y, 0.0));
                }
            }
            BimElement::Roof { footprint, .. } => {
                for p in footprint {
                    pts.push(Vec3d::new(p.x, p.y, 0.0));
                }
            }
            BimElement::Room { boundary, .. } => {
                for p in boundary {
                    pts.push(Vec3d::new(p.x, p.y, 0.0));
                }
            }
            BimElement::DirectSolid { mesh, .. } => {
                if let Some(bb) = mesh.bbox() {
                    pts.push(Vec3d::new(bb.min.x, bb.min.y, 0.0));
                    pts.push(Vec3d::new(bb.max.x, bb.max.y, 0.0));
                }
            }
            BimElement::NurbsSurface { surface, .. } => {
                if let Some(bb) = surface.control_bbox() {
                    pts.push(Vec3d::new(bb.min.x, bb.min.y, 0.0));
                    pts.push(Vec3d::new(bb.max.x, bb.max.y, 0.0));
                }
            }
            BimElement::Opening { .. } => {}
        }
    }
    if let Some(bb) = BBox3d::from_points(&pts) {
        let c = bb.center();
        Vec2d::new(c.x, c.y)
    } else {
        Vec2d::ZERO
    }
}

/// Validates whether `el` can faithfully represent a 2D Z-axis rotation by `deg` degrees
/// in the current `BimElement` schema before committing any updates.
pub(crate) fn validate_element_rotation_2d(
    el: &BimElement,
    deg: f64,
    rotated_wall_ids: &BTreeSet<ElementId>,
) -> Result<(), mrarch_core::CoreError> {
    let rem360 = deg.rem_euclid(360.0);
    let is_mult_360 = rem360 < 1e-6 || (360.0 - rem360) < 1e-6;
    let rem90 = deg.rem_euclid(90.0);
    let is_mult_90 = rem90 < 1e-6 || (90.0 - rem90) < 1e-6;

    match el {
        BimElement::Opening {
            id, host_wall_id, ..
        } => {
            if !rotated_wall_ids.contains(host_wall_id) {
                return Err(mrarch_core::CoreError::InvalidGeometry(format!(
                    "Opening #{id} is hosted on Wall #{host_wall_id} and cannot be rotated independently"
                )));
            }
            Ok(())
        }
        BimElement::Column {
            id,
            width_mm,
            depth_mm,
            circular,
            ..
        } => {
            let is_true_circle = *circular && (*width_mm - *depth_mm).abs() < 1e-6;
            if !is_true_circle && !is_mult_90 {
                return Err(mrarch_core::CoreError::InvalidGeometry(format!(
                    "Column #{id} cross-section is axis-aligned and only supports 90-degree multiple rotations (got {deg}°); convert to DirectSolid or use a circular column"
                )));
            }
            Ok(())
        }
        BimElement::Roof { id, roof_kind, .. } => match roof_kind {
            RoofKind::Flat => Ok(()),
            RoofKind::Gable { pitch_deg, .. } if pitch_deg.abs() > 1e-9 && !is_mult_90 => {
                Err(mrarch_core::CoreError::InvalidGeometry(format!(
                    "Gable Roof #{id} ridge axis only supports 90-degree multiple rotations (got {deg}°)"
                )))
            }
            RoofKind::Shed { pitch_deg, .. } if pitch_deg.abs() > 1e-9 && !is_mult_360 => {
                Err(mrarch_core::CoreError::InvalidGeometry(format!(
                    "Shed Roof #{id} slope axis is fixed along +Y and cannot represent {deg}° rotation"
                )))
            }
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

fn rotate_pt2d(p: Vec2d, pivot: Vec2d, c: f64, s: f64) -> Vec2d {
    let d = p - pivot;
    pivot + Vec2d::new(d.x * c - d.y * s, d.x * s + d.y * c)
}

fn rotate_pt3d_z(p: Vec3d, pivot: Vec2d, c: f64, s: f64) -> Vec3d {
    let r2 = rotate_pt2d(Vec2d::new(p.x, p.y), pivot, c, s);
    Vec3d::new(r2.x, r2.y, p.z)
}

fn rotate_vec3d_z(v: Vec3d, c: f64, s: f64) -> Vec3d {
    Vec3d::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z)
}

/// Rotates a `BimElement` around `pivot` by `deg` degrees CCW around the Z axis.
pub(crate) fn rotate_element_2d(el: &BimElement, pivot: Vec2d, deg: f64) -> BimElement {
    let (c, s) = exact_cos_sin_deg(deg);
    let mut cloned = el.clone();
    match &mut cloned {
        BimElement::Wall { start, end, .. } | BimElement::Stair { start, end, .. } => {
            *start = rotate_pt2d(*start, pivot, c, s);
            *end = rotate_pt2d(*end, pivot, c, s);
        }
        BimElement::Slab {
            outer_loop, holes, ..
        } => {
            for p in outer_loop {
                *p = rotate_pt2d(*p, pivot, c, s);
            }
            for hole in holes {
                for p in hole {
                    *p = rotate_pt2d(*p, pivot, c, s);
                }
            }
        }
        BimElement::Column {
            center,
            width_mm,
            depth_mm,
            circular,
            ..
        } => {
            *center = rotate_pt2d(*center, pivot, c, s);
            if !*circular && (deg.rem_euclid(180.0) - 90.0).abs() < 1e-6 {
                std::mem::swap(width_mm, depth_mm);
            }
        }
        BimElement::Roof {
            footprint,
            roof_kind,
            ..
        } => {
            for p in footprint {
                *p = rotate_pt2d(*p, pivot, c, s);
            }
            if let RoofKind::Gable { ridge_along_x, .. } = roof_kind {
                if (deg.rem_euclid(180.0) - 90.0).abs() < 1e-6 {
                    *ridge_along_x = !*ridge_along_x;
                }
            }
        }
        BimElement::Room { boundary, .. } => {
            for p in boundary {
                *p = rotate_pt2d(*p, pivot, c, s);
            }
        }
        BimElement::DirectSolid { mesh, .. } => {
            for v in &mut mesh.vertices {
                *v = rotate_pt3d_z(*v, pivot, c, s);
            }
            for n in &mut mesh.normals {
                *n = rotate_vec3d_z(*n, c, s);
            }
            for face in &mut mesh.faces {
                for v in &mut face.outer_loop {
                    *v = rotate_pt3d_z(*v, pivot, c, s);
                }
                for hole in &mut face.holes {
                    for v in hole {
                        *v = rotate_pt3d_z(*v, pivot, c, s);
                    }
                }
                face.normal = rotate_vec3d_z(face.normal, c, s);
            }
            for edge in &mut mesh.edges {
                edge.a = rotate_pt3d_z(edge.a, pivot, c, s);
                edge.b = rotate_pt3d_z(edge.b, pivot, c, s);
                edge.normal_a = edge.normal_a.map(|n| rotate_vec3d_z(n, c, s));
                edge.normal_b = edge.normal_b.map(|n| rotate_vec3d_z(n, c, s));
            }
        }
        BimElement::NurbsSurface { surface, .. } => {
            for row in &mut surface.control_grid {
                for p in row {
                    *p = rotate_pt3d_z(*p, pivot, c, s);
                }
            }
        }
        BimElement::Opening { .. } => {}
    }
    cloned
}

fn execute_single_statement(
    doc: &mut Document,
    stmt: &str,
    cursor: &mut Vec2d,
    curves: &mut CurveRegistry,
) -> Result<DeltaReport, RhinoCmdError> {
    let tokens = tokenize_command(stmt);
    let Some((head, rest)) = tokens.split_first() else {
        return Err(RhinoCmdError::EmptyCommand);
    };

    curves.reconcile_with_doc(doc);
    let cmd_upper = head.to_ascii_uppercase();
    let args = ParsedArgs::from_tokens(rest);

    let res = match cmd_upper.as_str() {
        "WA" | "WALL" => cmd_wall(doc, &args, cursor),
        "REC" | "RECTWALL" | "RECT" => cmd_rect_wall(doc, &args, cursor),
        "WIN" | "WINDOW" => cmd_opening(
            doc,
            &args,
            OpeningKind::Window,
            "WIN",
            1800.0,
            1500.0,
            900.0,
        ),
        "DR" | "DOOR" => cmd_opening(doc, &args, OpeningKind::Door, "DR", 1000.0, 2200.0, 0.0),
        "ARCH" | "ARCHWAY" => cmd_opening(
            doc,
            &args,
            OpeningKind::Archway,
            "ARCH",
            1500.0,
            2400.0,
            0.0,
        ),
        "SL" | "SLAB" => cmd_slab(doc, &args, cursor),
        "SLPOLY" | "SLABPOLY" => cmd_slab_poly(doc, &args, cursor),
        "COL" | "COLUMN" => cmd_column(doc, &args, cursor),
        "COLGRID" | "COLUMNGRID" => cmd_col_grid(doc, &args, cursor),
        "RF" | "ROOF" => cmd_roof(doc, &args, cursor),
        "ST" | "STAIR" => cmd_stair(doc, &args, cursor),
        "RM" | "ROOM" => cmd_room(doc, &args, cursor),
        "BOX" => cmd_box(doc, &args, cursor),
        "CIRCLE" | "CIR" => cmd_circle(doc, &args, cursor, curves),
        "ARC" => cmd_arc(doc, &args, cursor, curves),
        "INTERPCRV" | "CRV" | "SPLINE" | "NURBSCRV" => cmd_interp_crv(doc, &args, cursor, curves),
        "LOFT" => cmd_loft(doc, &args, cursor, curves),
        "VAULT" | "CANOPY" | "SHELL" => cmd_vault(doc, &args, cursor),
        "M" | "MOVE" => cmd_move(doc, &args),
        "RO" | "ROTATE" => cmd_rotate(doc, &args),
        "DEL" | "DELETE" | "ERASE" => cmd_delete(doc, &args),
        "SEL" | "SELECT" => cmd_select(doc, &args),
        "SEC" | "SECTION" => cmd_section(doc, &args),
        "STORY" | "LEVEL" => cmd_story(doc, &args),
        "DEMO" => cmd_demo(doc, cursor),
        "UNDO" | "U" => {
            let before = doc.elements.clone();
            let rep = doc.undo().map_err(RhinoCmdError::Core)?;
            let mut net = diff_elements_report(&before, doc);
            net.summary = rep.summary;
            Ok(net)
        }
        "REDO" => {
            let before = doc.elements.clone();
            let rep = doc.redo().map_err(RhinoCmdError::Core)?;
            let mut net = diff_elements_report(&before, doc);
            net.summary = rep.summary;
            Ok(net)
        }
        _ => Err(RhinoCmdError::UnknownCommand(head.clone())),
    };
    curves.reconcile_with_doc(doc);
    res
}

fn is_coord_token(tok: &str) -> bool {
    let s = tok.trim();
    s.contains(',') || s.starts_with('@')
}

fn cmd_wall(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "WA",
            reason: "expected at least <x1,y1> <x2,y2>".into(),
        });
    }

    let thickness_mm = args.get_len("WA", &["thick", "thickness", "t"], 240.0)?;
    let mut height_mm = args.get_len("WA", &["h", "height"], 3300.0)?;
    let base_offset_mm = args.get_len("WA", &["base", "base_offset", "z"], 0.0)?;
    let story_id = args.get_story("WA", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();
    let justification = parse_justification(args.get_opt(&["just", "justification"]))?;
    let exterior_side_left = match args.get_opt(&["ext_left", "exterior_side_left"]) {
        Some(v) => !matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "no"),
        None => true,
    };

    let mut pts = Vec::new();
    let mut close_chain = false;
    let mut local_anchor = *cursor;

    // Support Studio shorthand `wall <x1> <y1> <x2> <y2> [height]` when 4-5 bare lengths are supplied
    let is_space_separated_coords = matches!(args.positional.len(), 4 | 5)
        && args.positional[..4].iter().all(|t| {
            !is_coord_token(t) && !t.eq_ignore_ascii_case("c") && !t.eq_ignore_ascii_case("close")
        });

    if is_space_separated_coords {
        let x1 = parse_length_mm(&args.positional[0]).map_err(|e| {
            RhinoCmdError::InvalidCoordinate(args.positional[0].clone(), e.to_string())
        })?;
        let y1 = parse_length_mm(&args.positional[1]).map_err(|e| {
            RhinoCmdError::InvalidCoordinate(args.positional[1].clone(), e.to_string())
        })?;
        let x2 = parse_length_mm(&args.positional[2]).map_err(|e| {
            RhinoCmdError::InvalidCoordinate(args.positional[2].clone(), e.to_string())
        })?;
        let y2 = parse_length_mm(&args.positional[3]).map_err(|e| {
            RhinoCmdError::InvalidCoordinate(args.positional[3].clone(), e.to_string())
        })?;
        if args.positional.len() == 5 && args.get_opt(&["h", "height"]).is_none() {
            height_mm =
                parse_length_mm(&args.positional[4]).map_err(|e| RhinoCmdError::Syntax {
                    command: "WA",
                    reason: e.to_string(),
                })?;
        }
        let p1 = Vec2d::new(x1, y1);
        let p2 = Vec2d::new(x2, y2);
        pts.push(p1);
        pts.push(p2);
        local_anchor = p2;
    } else {
        for tok in &args.positional {
            if (tok.eq_ignore_ascii_case("c") || tok.eq_ignore_ascii_case("close"))
                && pts.len() >= 3
            {
                close_chain = true;
                break;
            }
            let pt = parse_coord_2d(tok, local_anchor)?;
            local_anchor = pt;
            pts.push(pt);
        }
    }

    if pts.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "WA",
            reason: "need at least 2 points".into(),
        });
    }

    if close_chain {
        if let Some(&first) = pts.first() {
            pts.push(first);
            local_anchor = first;
        }
    }

    let mut ops = Vec::with_capacity(pts.len() - 1);
    for pair in pts.windows(2) {
        let id = doc.alloc_element_id();
        let name = args
            .get_opt(&["name"])
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Wall {id}"));
        ops.push(Op::AddElement {
            element: BimElement::Wall {
                id,
                name,
                story_id,
                layer: "Walls".into(),
                start: pair[0],
                end: pair[1],
                thickness_mm,
                height_mm,
                base_offset_mm,
                justification,
                exterior_side_left,
                material: material.clone(),
            },
        });
    }

    let op = if ops.len() == 1 {
        ops.pop().unwrap()
    } else {
        Op::Batch { ops }
    };

    let report = doc.apply_op(op)?;
    *cursor = local_anchor;
    Ok(report)
}

fn cmd_rect_wall(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    let (origin, w_raw, d_raw) =
        if args.positional.len() == 2 && !is_coord_token(&args.positional[0]) {
            (Vec2d::ZERO, &args.positional[0], &args.positional[1])
        } else if args.positional.len() >= 3 {
            (
                parse_coord_2d(&args.positional[0], *cursor)?,
                &args.positional[1],
                &args.positional[2],
            )
        } else {
            return Err(RhinoCmdError::Syntax {
                command: "REC",
                reason: "expected REC [<x,y>] <w> <d> [thick=240mm] [h=3300mm] [mat=...]".into(),
            });
        };
    let w = parse_length_mm(w_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "REC",
        reason: e.to_string(),
    })?;
    let d = parse_length_mm(d_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "REC",
        reason: e.to_string(),
    })?;
    let thickness_mm = args.get_len("REC", &["thick", "thickness", "t"], 240.0)?;
    let height_mm = args.get_len("REC", &["h", "height"], 3300.0)?;
    let story_id = args.get_story("REC", 1)?;
    let material = args.get_opt(&["mat", "material"]).unwrap_or("Concrete");

    let op = build_rect_walls_batch(
        doc,
        RectWallsSpec {
            origin,
            width_mm: w,
            depth_mm: d,
            thickness_mm,
            height_mm,
            story_id,
            material,
        },
    )?;
    let report = doc.apply_op(op)?;
    *cursor = origin;
    Ok(report)
}

fn cmd_opening(
    doc: &mut Document,
    args: &ParsedArgs,
    kind: OpeningKind,
    cmd: &'static str,
    default_w: f64,
    default_h: f64,
    default_sill: f64,
) -> Result<DeltaReport, RhinoCmdError> {
    let (host_wall_id, start, end) =
        resolve_host_wall(cmd, args.positional.first().map(String::as_str), doc)?;
    let wall_len = (end - start).length();

    let offset_along_mm = match args.get_opt(&["offset", "u", "pos"]) {
        None => wall_len * 0.5,
        Some(v)
            if v.eq_ignore_ascii_case("mid")
                || v.eq_ignore_ascii_case("center")
                || v.eq_ignore_ascii_case("middle") =>
        {
            wall_len * 0.5
        }
        Some(v) => parse_length_mm(v).map_err(|e| RhinoCmdError::Syntax {
            command: cmd,
            reason: e.to_string(),
        })?,
    };

    let width_mm = args.get_len(cmd, &["w", "width"], default_w)?;
    let height_mm = args.get_len(cmd, &["h", "height"], default_h)?;
    let sill_height_mm = args.get_len(cmd, &["sill", "sill_height"], default_sill)?;
    let swing_positive = match args.get_opt(&["swing"]) {
        Some(v) => !matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "-" | "neg"),
        None => true,
    };

    let id = doc.alloc_element_id();
    let label = match kind {
        OpeningKind::Window => "Window",
        OpeningKind::Door => "Door",
        OpeningKind::Archway => "Archway",
    };
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{label} {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Opening {
            id,
            name,
            host_wall_id,
            opening_kind: kind,
            offset_along_mm,
            width_mm,
            height_mm,
            sill_height_mm,
            swing_positive,
        },
    })?;
    Ok(report)
}

fn cmd_slab(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    let mut thickness_mm = args.get_len("SL", &["thick", "thickness", "t"], 200.0)?;
    let (origin, w_raw, d_raw) =
        if args.positional.len() >= 2 && !is_coord_token(&args.positional[0]) {
            if args.positional.len() >= 3 && args.get_opt(&["thick", "thickness", "t"]).is_none() {
                thickness_mm =
                    parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
                        command: "SL",
                        reason: e.to_string(),
                    })?;
            }
            (Vec2d::ZERO, &args.positional[0], &args.positional[1])
        } else if args.positional.len() >= 3 {
            (
                parse_coord_2d(&args.positional[0], *cursor)?,
                &args.positional[1],
                &args.positional[2],
            )
        } else {
            return Err(RhinoCmdError::Syntax {
                command: "SL",
                reason: "expected SL [<x,y>] <w> <d> [thick=200mm] [z=0] [mat=...]".into(),
            });
        };
    let w = parse_length_mm(w_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "SL",
        reason: e.to_string(),
    })?;
    let d = parse_length_mm(d_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "SL",
        reason: e.to_string(),
    })?;
    if w <= 0.0 || d <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("slab width and depth must be > 0".into()),
        ));
    }
    let offset_mm = args.get_len("SL", &["z", "offset", "elev"], 0.0)?;
    let story_id = args.get_story("SL", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();

    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Slab {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Slab {
            id,
            name,
            story_id,
            layer: "Slabs".into(),
            outer_loop: Document::rect_loop(origin.x, origin.y, w, d),
            holes: Vec::new(),
            thickness_mm,
            offset_mm,
            material,
        },
    })?;
    *cursor = origin;
    Ok(report)
}

fn cmd_slab_poly(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 3 {
        return Err(RhinoCmdError::Syntax {
            command: "SLPOLY",
            reason: "expected at least 3 polygon points".into(),
        });
    }
    let thickness_mm = args.get_len("SLPOLY", &["thick", "thickness", "t"], 200.0)?;
    let offset_mm = args.get_len("SLPOLY", &["z", "offset", "elev"], 0.0)?;
    let story_id = args.get_story("SLPOLY", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();

    let mut outer_loop = Vec::with_capacity(args.positional.len());
    let mut local_anchor = *cursor;
    for tok in &args.positional {
        let pt = parse_coord_2d(tok, local_anchor)?;
        local_anchor = pt;
        outer_loop.push(pt);
    }

    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Slab {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Slab {
            id,
            name,
            story_id,
            layer: "Slabs".into(),
            outer_loop,
            holes: Vec::new(),
            thickness_mm,
            offset_mm,
            material,
        },
    })?;
    *cursor = local_anchor;
    Ok(report)
}

fn cmd_column(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.is_empty() {
        return Err(RhinoCmdError::Syntax {
            command: "COL",
            reason: "expected COL <x,y> [w=400mm] [d=400mm] [h=3300mm] [round] [mat=...]".into(),
        });
    }
    let center = parse_coord_2d(&args.positional[0], *cursor)?;
    let circular = args.has_round_flag();
    let has_w = args.get_opt(&["w", "width"]).is_some();
    let has_d = args.get_opt(&["d", "depth", "dia", "diameter"]).is_some();

    let mut width_mm = args.get_len("COL", &["w", "width"], 400.0)?;
    let mut depth_mm = args.get_len("COL", &["d", "depth", "dia", "diameter"], 400.0)?;
    if circular {
        if has_d && !has_w {
            width_mm = depth_mm;
        } else if has_w && !has_d {
            depth_mm = width_mm;
        }
    }

    let height_mm = args.get_len("COL", &["h", "height"], 3300.0)?;
    let story_id = args.get_story("COL", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();

    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Column {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Column {
            id,
            name,
            story_id,
            layer: "Columns".into(),
            center,
            width_mm,
            depth_mm,
            height_mm,
            circular,
            material,
        },
    })?;
    *cursor = center;
    Ok(report)
}

fn parse_grid_dim_arg(raw: &str, field: &str) -> Result<usize, RhinoCmdError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RhinoCmdError::Syntax {
            command: "COLGRID",
            reason: format!("invalid {field} '{raw}'"),
        });
    }
    match trimmed.parse::<usize>() {
        Ok(v) => Ok(v),
        Err(_) if trimmed.chars().all(|c| c.is_ascii_digit()) => {
            Err(RhinoCmdError::Core(mrarch_core::CoreError::InvalidGeometry(
                format!("column grid {field} '{raw}' exceeds maximum allowed count ({MAX_COLUMN_GRID_COUNT} columns)"),
            )))
        }
        Err(_) => Err(RhinoCmdError::Syntax {
            command: "COLGRID",
            reason: format!("invalid {field} '{raw}'"),
        }),
    }
}

fn cmd_col_grid(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 4 {
        return Err(RhinoCmdError::Syntax {
            command: "COLGRID",
            reason:
                "expected COLGRID <nx> <ny> <sx> <sy> [origin=0,0] [d=300mm] [h=3300mm] [round] [mat=...]"
                    .into(),
        });
    }
    let nx = parse_grid_dim_arg(&args.positional[0], "nx")?;
    let ny = parse_grid_dim_arg(&args.positional[1], "ny")?;
    let total = validate_column_grid_dims(nx, ny)?;
    let sx = parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
        command: "COLGRID",
        reason: e.to_string(),
    })?;
    let sy = parse_length_mm(&args.positional[3]).map_err(|e| RhinoCmdError::Syntax {
        command: "COLGRID",
        reason: e.to_string(),
    })?;
    if (nx > 1 && sx <= 0.0) || (ny > 1 && sy <= 0.0) {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("column grid spacing must be > 0".into()),
        ));
    }

    let origin = match args.get_opt(&["origin"]) {
        Some(raw) => parse_coord_2d(raw, *cursor)?,
        None => Vec2d::ZERO,
    };
    let d_mm = args.get_len("COLGRID", &["d", "dia", "diameter", "depth"], 300.0)?;
    let w_mm = args.get_len("COLGRID", &["w", "width"], d_mm)?;
    let height_mm = args.get_len("COLGRID", &["h", "height"], 3300.0)?;
    let circular = args.has_round_flag();
    let story_id = args.get_story("COLGRID", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();

    let mut ops = Vec::with_capacity(total);
    for iy in 0..ny {
        for ix in 0..nx {
            let id = doc.alloc_element_id();
            let center = Vec2d::new(origin.x + ix as f64 * sx, origin.y + iy as f64 * sy);
            ops.push(Op::AddElement {
                element: BimElement::Column {
                    id,
                    name: format!("Col ({}, {})", ix + 1, iy + 1),
                    story_id,
                    layer: "Columns".into(),
                    center,
                    width_mm: w_mm,
                    depth_mm: d_mm,
                    height_mm,
                    circular,
                    material: material.clone(),
                },
            });
        }
    }

    let report = doc.apply_op(Op::Batch { ops })?;
    *cursor = origin;
    Ok(report)
}

fn cmd_roof(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 4 {
        return Err(RhinoCmdError::Syntax {
            command: "RF",
            reason:
                "expected RF <gable|shed|flat> <x,y> <w> <d> [z=3300mm] [pitch=22] [overhang=600mm] [ridge=x|y] [thick=220mm]"
                    .into(),
        });
    }
    let kind_str = args.positional[0].to_ascii_lowercase();
    let origin = parse_coord_2d(&args.positional[1], *cursor)?;
    let w = parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
        command: "RF",
        reason: e.to_string(),
    })?;
    let d = parse_length_mm(&args.positional[3]).map_err(|e| RhinoCmdError::Syntax {
        command: "RF",
        reason: e.to_string(),
    })?;
    if w <= 0.0 || d <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("roof width and depth must be > 0".into()),
        ));
    }

    let base_elevation_mm = args.get_len("RF", &["z", "elev", "base_elevation"], 3300.0)?;
    let thickness_mm = args.get_len("RF", &["thick", "thickness", "t"], 220.0)?;
    let overhang_mm = args.get_len("RF", &["overhang"], 600.0)?;
    let pitch_deg = match args.get_opt(&["pitch", "slope"]) {
        Some(raw) => parse_angle_deg(raw).map_err(|e| RhinoCmdError::Syntax {
            command: "RF",
            reason: e,
        })?,
        None => 22.0,
    };
    let ridge_along_x = match args.get_opt(&["ridge"]) {
        None => true,
        Some(v) if v.eq_ignore_ascii_case("x") => true,
        Some(v) if v.eq_ignore_ascii_case("y") => false,
        Some(other) => {
            return Err(RhinoCmdError::Syntax {
                command: "RF",
                reason: format!("invalid ridge axis '{other}' (expected x|y)"),
            });
        }
    };

    let roof_kind = match kind_str.as_str() {
        "gable" => RoofKind::Gable {
            pitch_deg,
            ridge_along_x,
            overhang_mm,
        },
        "shed" => RoofKind::Shed {
            pitch_deg,
            overhang_mm,
        },
        "flat" => RoofKind::Flat,
        other => {
            return Err(RhinoCmdError::Syntax {
                command: "RF",
                reason: format!("unknown roof kind '{other}' (expected gable|shed|flat)"),
            });
        }
    };

    let story_id = args.get_story("RF", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Roof Tile")
        .to_string();

    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Roof {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Roof {
            id,
            name,
            story_id,
            layer: "Roofs".into(),
            footprint: Document::rect_loop(origin.x, origin.y, w, d),
            thickness_mm,
            base_elevation_mm,
            roof_kind,
            material,
        },
    })?;
    *cursor = origin;
    Ok(report)
}

fn cmd_stair(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "ST",
            reason: "expected ST <x1,y1> <x2,y2> [w=1200mm] [rise=3300mm] [steps=18]".into(),
        });
    }
    let start = parse_coord_2d(&args.positional[0], *cursor)?;
    let end = parse_coord_2d(&args.positional[1], start)?;
    let width_mm = args.get_len("ST", &["w", "width"], 1200.0)?;
    let total_rise_mm = args.get_len("ST", &["rise", "total_rise", "h"], 3300.0)?;
    let slab_thickness_mm = args.get_len("ST", &["thick", "slab_thick"], 180.0)?;
    let riser_count = match args.get_opt(&["steps", "risers", "riser_count"]) {
        Some(raw) => raw.parse::<u32>().map_err(|_| RhinoCmdError::Syntax {
            command: "ST",
            reason: format!("invalid steps count '{raw}'"),
        })?,
        None => 18,
    };
    let story_id = args.get_story("ST", 1)?;

    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Stair {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Stair {
            id,
            name,
            story_id,
            layer: "Stairs".into(),
            start,
            end,
            width_mm,
            total_rise_mm,
            riser_count,
            slab_thickness_mm,
        },
    })?;
    *cursor = end;
    Ok(report)
}

fn cmd_room(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 4 {
        return Err(RhinoCmdError::Syntax {
            command: "RM",
            reason: "expected RM <name> <x,y> <w> <d> [cat=Interior]".into(),
        });
    }
    let name = args.positional[0].clone();
    let origin = parse_coord_2d(&args.positional[1], *cursor)?;
    let w = parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
        command: "RM",
        reason: e.to_string(),
    })?;
    let d = parse_length_mm(&args.positional[3]).map_err(|e| RhinoCmdError::Syntax {
        command: "RM",
        reason: e.to_string(),
    })?;
    if w <= 0.0 || d <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("room width and depth must be > 0".into()),
        ));
    }
    let category = args
        .get_opt(&["cat", "category"])
        .unwrap_or("Interior")
        .to_string();
    let story_id = args.get_story("RM", 1)?;

    let id = doc.alloc_element_id();
    let report = doc.apply_op(Op::AddElement {
        element: BimElement::Room {
            id,
            name,
            story_id,
            category,
            boundary: Document::rect_loop(origin.x, origin.y, w, d),
        },
    })?;
    *cursor = origin;
    Ok(report)
}

fn cmd_box(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 4 {
        return Err(RhinoCmdError::Syntax {
            command: "BOX",
            reason: "expected BOX <x,y,z> <w> <d> <h> [name=...]".into(),
        });
    }
    let min = parse_coord_3d(&args.positional[0], *cursor)?;
    let w = parse_length_mm(&args.positional[1]).map_err(|e| RhinoCmdError::Syntax {
        command: "BOX",
        reason: e.to_string(),
    })?;
    let d = parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
        command: "BOX",
        reason: e.to_string(),
    })?;
    let h = parse_length_mm(&args.positional[3]).map_err(|e| RhinoCmdError::Syntax {
        command: "BOX",
        reason: e.to_string(),
    })?;
    if w <= 0.0 || d <= 0.0 || h <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry(
                "box dimensions w, d, h must all be > 0".into(),
            ),
        ));
    }

    let story_id = args.get_story("BOX", 1)?;
    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Box {id}"));
    let max = min + Vec3d::new(w, d, h);
    let mesh = BodyMesh::from_box(
        id,
        name.clone(),
        ElementCategory::DirectSolid,
        [220, 215, 205, 255],
        min,
        max,
    );

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::DirectSolid {
            id,
            name,
            story_id,
            layer: "Walls".into(),
            mesh,
        },
    })?;
    *cursor = Vec2d::new(min.x, min.y);
    Ok(report)
}

fn cmd_move(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "M",
            reason: "expected M <id|selected> <dx,dy,dz>".into(),
        });
    }
    let ids = resolve_target_ids("M", &args.positional[0], doc)?;
    let delta = parse_delta_3d(&args.positional[1])?;

    let moved_walls: Vec<ElementId> = ids
        .iter()
        .copied()
        .filter(|id| matches!(doc.elements.get(id), Some(BimElement::Wall { .. })))
        .collect();

    let dz_warnings = collect_story_bound_dz_warnings(doc, &ids, delta.z);
    let mut ops = Vec::with_capacity(ids.len());
    for id in ids {
        let el = doc
            .elements
            .get(&id)
            .ok_or(mrarch_core::CoreError::ElementNotFound(id))?;
        if let BimElement::Opening { host_wall_id, .. } = el {
            if moved_walls.contains(host_wall_id) {
                continue;
            }
        }
        let updated = translate_element(el, delta, doc, &moved_walls);
        ops.push(Op::UpdateElement { element: updated });
    }

    let op = if ops.len() == 1 {
        ops.pop().unwrap()
    } else {
        Op::Batch { ops }
    };
    let mut report = doc.apply_op(op)?;
    report.warnings.extend(dz_warnings);
    Ok(report)
}

fn cmd_rotate(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "RO",
            reason: "expected RO <id|selected> <deg>".into(),
        });
    }
    let ids = resolve_target_ids("RO", &args.positional[0], doc)?;
    let deg = parse_angle_deg(&args.positional[1]).map_err(|e| RhinoCmdError::Syntax {
        command: "RO",
        reason: e,
    })?;

    let use_origin_flag = args
        .positional
        .get(2)
        .is_some_and(|p| p.eq_ignore_ascii_case("origin"));
    let pivot = if use_origin_flag {
        Vec2d::ZERO
    } else if let Some(piv_raw) = args.get_opt(&["pivot", "about"]) {
        if piv_raw.eq_ignore_ascii_case("origin") {
            Vec2d::ZERO
        } else if piv_raw.eq_ignore_ascii_case("centroid")
            || piv_raw.eq_ignore_ascii_case("center")
            || piv_raw.eq_ignore_ascii_case("bbox")
        {
            compute_elements_pivot_2d(doc, &ids)
        } else {
            parse_coord_2d(piv_raw, Vec2d::ZERO)?
        }
    } else {
        compute_elements_pivot_2d(doc, &ids)
    };

    let rotated_walls: BTreeSet<ElementId> = ids
        .iter()
        .copied()
        .filter(|id| matches!(doc.elements.get(id), Some(BimElement::Wall { .. })))
        .collect();

    for &id in &ids {
        let el = doc
            .elements
            .get(&id)
            .ok_or(mrarch_core::CoreError::ElementNotFound(id))?;
        validate_element_rotation_2d(el, deg, &rotated_walls)?;
    }

    let mut ops = Vec::with_capacity(ids.len());
    for id in ids {
        let el = doc
            .elements
            .get(&id)
            .ok_or(mrarch_core::CoreError::ElementNotFound(id))?;
        if let BimElement::Opening { host_wall_id, .. } = el {
            if rotated_walls.contains(host_wall_id) {
                continue;
            }
        }
        let updated = rotate_element_2d(el, pivot, deg);
        ops.push(Op::UpdateElement { element: updated });
    }

    let op = if ops.len() == 1 {
        ops.pop().unwrap()
    } else {
        Op::Batch { ops }
    };
    Ok(doc.apply_op(op)?)
}

fn cmd_delete(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    let target = args
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("selected");
    let ids = resolve_target_ids("DEL", target, doc)?;
    let op = build_cascade_safe_delete_op(doc, &ids)?;
    Ok(doc.apply_op(op)?)
}

fn cmd_select(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    let Some(filter) = args.positional.first() else {
        return Err(RhinoCmdError::Syntax {
            command: "SEL",
            reason: "expected SEL <id|all|none|walls|windows|doors|columns>".into(),
        });
    };

    let ids: Vec<ElementId> = match filter.to_ascii_lowercase().as_str() {
        "all" => doc.elements.keys().copied().collect(),
        "none" | "clear" => Vec::new(),
        "walls" | "wall" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Wall { .. }).then_some(id))
            .collect(),
        "windows" | "window" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| {
                matches!(
                    el,
                    BimElement::Opening {
                        opening_kind: OpeningKind::Window,
                        ..
                    }
                )
                .then_some(id)
            })
            .collect(),
        "doors" | "door" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| {
                matches!(
                    el,
                    BimElement::Opening {
                        opening_kind: OpeningKind::Door,
                        ..
                    }
                )
                .then_some(id)
            })
            .collect(),
        "archways" | "archway" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| {
                matches!(
                    el,
                    BimElement::Opening {
                        opening_kind: OpeningKind::Archway,
                        ..
                    }
                )
                .then_some(id)
            })
            .collect(),
        "openings" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Opening { .. }).then_some(id))
            .collect(),
        "columns" | "column" | "cols" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Column { .. }).then_some(id))
            .collect(),
        "slabs" | "slab" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Slab { .. }).then_some(id))
            .collect(),
        "roofs" | "roof" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Roof { .. }).then_some(id))
            .collect(),
        "stairs" | "stair" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Stair { .. }).then_some(id))
            .collect(),
        "rooms" | "room" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::Room { .. }).then_some(id))
            .collect(),
        "nurbs" | "surfaces" | "surface" | "vaults" | "vault" | "canopies" | "canopy" => doc
            .elements
            .iter()
            .filter_map(|(&id, el)| matches!(el, BimElement::NurbsSurface { .. }).then_some(id))
            .collect(),
        _ => resolve_target_ids("SEL", filter, doc)?,
    };

    Ok(doc.apply_op(Op::SetSelection { ids })?)
}

fn cmd_section(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    let Some(mode) = args.positional.first() else {
        return Err(RhinoCmdError::Syntax {
            command: "SEC",
            reason: "expected SEC <z|y|off> [pos]".into(),
        });
    };

    let mut section: SectionPlane = doc.section_plane;
    match mode.to_ascii_lowercase().as_str() {
        "off" | "none" | "false" | "disable" => {
            section.enabled = false;
        }
        "z" | "plan" | "horizontal" => {
            let z_mm = match args
                .positional
                .get(1)
                .map(String::as_str)
                .or_else(|| args.get_opt(&["pos", "z"]))
            {
                Some(raw) => parse_length_mm(raw).map_err(|e| RhinoCmdError::Syntax {
                    command: "SEC",
                    reason: e.to_string(),
                })?,
                None => 1500.0,
            };
            let plane = Plane3d::horizontal_at(z_mm);
            section.enabled = true;
            section.origin = plane.origin;
            section.normal = plane.normal;
        }
        "y" | "vertical" => {
            let y_mm = match args
                .positional
                .get(1)
                .map(String::as_str)
                .or_else(|| args.get_opt(&["pos", "y"]))
            {
                Some(raw) => parse_length_mm(raw).map_err(|e| RhinoCmdError::Syntax {
                    command: "SEC",
                    reason: e.to_string(),
                })?,
                None => 0.0,
            };
            let plane = Plane3d::vertical_y_at(y_mm);
            section.enabled = true;
            section.origin = plane.origin;
            section.normal = plane.normal;
        }
        "x" => {
            let x_mm = match args
                .positional
                .get(1)
                .map(String::as_str)
                .or_else(|| args.get_opt(&["pos", "x"]))
            {
                Some(raw) => parse_length_mm(raw).map_err(|e| RhinoCmdError::Syntax {
                    command: "SEC",
                    reason: e.to_string(),
                })?,
                None => 0.0,
            };
            section.enabled = true;
            section.origin = Vec3d::new(x_mm, 0.0, 0.0);
            section.normal = Vec3d::X;
        }
        other => {
            return Err(RhinoCmdError::Syntax {
                command: "SEC",
                reason: format!("unknown section axis '{other}' (expected z|y|off)"),
            });
        }
    }

    Ok(doc.apply_op(Op::SetSectionPlane { section })?)
}

fn cmd_story(doc: &mut Document, args: &ParsedArgs) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 3 {
        return Err(RhinoCmdError::Syntax {
            command: "STORY",
            reason: "expected STORY <name> <elev> <h>".into(),
        });
    }
    let name = args.positional[0].clone();
    let elevation_mm = parse_length_mm(&args.positional[1]).map_err(|e| RhinoCmdError::Syntax {
        command: "STORY",
        reason: e.to_string(),
    })?;
    let height_mm = parse_length_mm(&args.positional[2]).map_err(|e| RhinoCmdError::Syntax {
        command: "STORY",
        reason: e.to_string(),
    })?;
    if height_mm <= 0.0 {
        return Err(RhinoCmdError::Core(
            mrarch_core::CoreError::InvalidGeometry("story height must be > 0".into()),
        ));
    }

    let id = if let Some(explicit_id) = args.get_opt(&["id"]) {
        explicit_id
            .parse::<StoryId>()
            .map_err(|_| RhinoCmdError::Syntax {
                command: "STORY",
                reason: format!("invalid story id '{explicit_id}'"),
            })?
    } else if let Some((&existing_id, _)) = doc.stories.iter().find(|(_, s)| s.name == name) {
        existing_id
    } else {
        doc.alloc_story_id()
    };

    Ok(doc.apply_op(Op::AddStory {
        story: Story {
            id,
            name,
            elevation_mm,
            height_mm,
        },
    })?)
}

fn cmd_demo(doc: &mut Document, cursor: &mut Vec2d) -> Result<DeltaReport, RhinoCmdError> {
    let slab_id = doc.alloc_element_id();
    let mut ops = Vec::with_capacity(8);
    ops.push(Op::AddElement {
        element: BimElement::Slab {
            id: slab_id,
            name: format!("Pavilion Slab {slab_id}"),
            story_id: 1,
            layer: "Slabs".into(),
            outer_loop: Document::rect_loop(0.0, 0.0, 12_000.0, 7_200.0),
            holes: vec![Document::rect_loop(4_550.0, 1_900.0, 2_900.0, 3_400.0)],
            thickness_mm: 200.0,
            offset_mm: 0.0,
            material: "Concrete".into(),
        },
    });
    let Op::Batch { ops: wall_ops } = build_rect_walls_batch(
        doc,
        RectWallsSpec {
            origin: Vec2d::ZERO,
            width_mm: 12_000.0,
            depth_mm: 7_200.0,
            thickness_mm: 240.0,
            height_mm: 3_300.0,
            story_id: 1,
            material: "Concrete",
        },
    )?
    else {
        unreachable!("rect walls always produces Op::Batch");
    };
    let south_wall_id = match wall_ops.first() {
        Some(Op::AddElement { element }) => element.id(),
        _ => unreachable!(),
    };
    ops.extend(wall_ops);

    let win_id = doc.alloc_element_id();
    ops.push(Op::AddElement {
        element: BimElement::Opening {
            id: win_id,
            name: format!("Window {win_id}"),
            host_wall_id: south_wall_id,
            opening_kind: OpeningKind::Window,
            offset_along_mm: 6_000.0,
            width_mm: 2_400.0,
            height_mm: 2_100.0,
            sill_height_mm: 150.0,
            swing_positive: true,
        },
    });

    let roof_id = doc.alloc_element_id();
    ops.push(Op::AddElement {
        element: BimElement::Roof {
            id: roof_id,
            name: format!("Pavilion Roof {roof_id}"),
            story_id: 1,
            layer: "Roofs".into(),
            footprint: Document::rect_loop(0.0, 0.0, 12_000.0, 7_200.0),
            thickness_mm: 220.0,
            base_elevation_mm: 3_300.0,
            roof_kind: RoofKind::Gable {
                pitch_deg: 22.0,
                ridge_along_x: true,
                overhang_mm: 600.0,
            },
            material: "Timber".into(),
        },
    });

    let report = doc.apply_op(Op::Batch { ops })?;
    *cursor = Vec2d::ZERO;
    Ok(report)
}

fn cmd_circle(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
    curves: &mut CurveRegistry,
) -> Result<DeltaReport, RhinoCmdError> {
    let mut non_flag_pos: Vec<&str> = Vec::new();
    let mut as_column = args
        .get_opt(&["mode", "kind"])
        .is_some_and(|m| m.eq_ignore_ascii_case("col") || m.eq_ignore_ascii_case("column"));
    for tok in &args.positional {
        if tok.eq_ignore_ascii_case("col") || tok.eq_ignore_ascii_case("column") {
            as_column = true;
        } else {
            non_flag_pos.push(tok.as_str());
        }
    }

    if non_flag_pos.is_empty() {
        return Err(RhinoCmdError::Syntax {
            command: "CIRCLE",
            reason: "expected CIRCLE <cx,cy[,cz]> <r> [col] [h=...] [thick=...]".into(),
        });
    }

    let mut center = parse_coord_3d(non_flag_pos[0], *cursor)?;
    if non_flag_pos[0].split(',').count() == 2 {
        if let Some(z_opt) = args.get_opt(&["z", "elev"]) {
            center.z = parse_length_mm(z_opt).map_err(|e| RhinoCmdError::Syntax {
                command: "CIRCLE",
                reason: e.to_string(),
            })?;
        }
    }

    let radius_mm = if let Some(r_pos) = non_flag_pos.get(1) {
        parse_length_mm(r_pos).map_err(|e| RhinoCmdError::Syntax {
            command: "CIRCLE",
            reason: e.to_string(),
        })?
    } else if let Some(r_kv) = args.get_opt(&["r", "radius"]) {
        parse_length_mm(r_kv).map_err(|e| RhinoCmdError::Syntax {
            command: "CIRCLE",
            reason: e.to_string(),
        })?
    } else if let Some(d_kv) = args.get_opt(&["d", "dia", "diameter"]) {
        0.5 * parse_length_mm(d_kv).map_err(|e| RhinoCmdError::Syntax {
            command: "CIRCLE",
            reason: e.to_string(),
        })?
    } else {
        return Err(RhinoCmdError::Syntax {
            command: "CIRCLE",
            reason: "missing circle radius <r> (or r=... / d=...)".into(),
        });
    };

    let curve = build_nurbs_circle_curve(center, radius_mm)?;
    let story_id = args.get_story("CIRCLE", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Concrete")
        .to_string();
    let id = doc.alloc_element_id();

    let element = if as_column {
        let height_mm = args.get_len("CIRCLE", &["h", "height"], 3300.0)?;
        let name = args
            .get_opt(&["name"])
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Circle Column {id}"));
        BimElement::Column {
            id,
            name,
            story_id,
            layer: "Columns".into(),
            center: Vec2d::new(center.x, center.y),
            width_mm: radius_mm * 2.0,
            depth_mm: radius_mm * 2.0,
            height_mm,
            circular: true,
            material,
        }
    } else {
        let thickness_mm = args.get_len("CIRCLE", &["thick", "thickness", "t"], 0.0)?;
        let extrude_h = args.get_len("CIRCLE", &["extrude", "h", "height"], 0.0)?;
        let surface = if extrude_h.abs() > 1e-6 {
            build_nurbs_extruded_curve_surface(
                &curve,
                Vec3d::new(0.0, 0.0, extrude_h),
                thickness_mm,
            )?
        } else {
            build_nurbs_disk_surface(center, radius_mm, thickness_mm)?
        };
        let name = args
            .get_opt(&["name"])
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("NURBS Circle {id}"));
        BimElement::NurbsSurface {
            id,
            name,
            story_id,
            layer: "Roofs".into(),
            surface,
            material,
        }
    };

    let report = doc.apply_op(Op::AddElement {
        element: element.clone(),
    })?;
    curves.record(id, curve, element);
    *cursor = Vec2d::new(center.x, center.y);
    Ok(report)
}

fn resolve_curve_extrude_distance(
    command: &'static str,
    args: &ParsedArgs,
    keys: &[&str],
    default_mm: f64,
) -> Result<f64, RhinoCmdError> {
    if let Some(raw) = args.get_opt(keys) {
        let dist = parse_length_mm(raw).map_err(|e| RhinoCmdError::Syntax {
            command,
            reason: e.to_string(),
        })?;
        if !dist.is_finite() || dist.abs() <= 1e-3 {
            return Err(RhinoCmdError::Core(
                mrarch_core::CoreError::InvalidGeometry(format!(
                    "{command} explicit extrude distance must be non-zero to build a valid 3D NurbsSurface"
                )),
            ));
        }
        Ok(dist)
    } else {
        Ok(default_mm)
    }
}

fn cmd_arc(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
    curves: &mut CurveRegistry,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.is_empty() {
        return Err(RhinoCmdError::Syntax {
            command: "ARC",
            reason: "expected ARC <p1> <p2> <p3> or ARC <center> <r> <start_deg> <end_deg>".into(),
        });
    }

    let is_three_point =
        args.positional.len() >= 3 && args.positional[..3].iter().all(|t| is_coord_token(t));

    let (curve, new_cursor) = if is_three_point {
        let p0 = parse_coord_3d(&args.positional[0], *cursor)?;
        let p1 = parse_coord_3d(&args.positional[1], Vec2d::new(p0.x, p0.y))?;
        let p2 = parse_coord_3d(&args.positional[2], Vec2d::new(p1.x, p1.y))?;
        let crv = build_nurbs_arc_3pt(p0, p1, p2)?;
        (crv, Vec2d::new(p2.x, p2.y))
    } else {
        let mut center = parse_coord_3d(&args.positional[0], *cursor)?;
        if args.positional[0].split(',').count() == 2 {
            if let Some(z_opt) = args.get_opt(&["z", "elev"]) {
                center.z = parse_length_mm(z_opt).map_err(|e| RhinoCmdError::Syntax {
                    command: "ARC",
                    reason: e.to_string(),
                })?;
            }
        }
        let r_raw = args
            .positional
            .get(1)
            .map(String::as_str)
            .or_else(|| args.get_opt(&["r", "radius"]))
            .ok_or_else(|| RhinoCmdError::Syntax {
                command: "ARC",
                reason: "missing arc radius <r>".into(),
            })?;
        let radius = parse_length_mm(r_raw).map_err(|e| RhinoCmdError::Syntax {
            command: "ARC",
            reason: e.to_string(),
        })?;
        let start_raw = args
            .positional
            .get(2)
            .map(String::as_str)
            .or_else(|| args.get_opt(&["start", "a0", "start_deg"]))
            .unwrap_or("0");
        let start_deg = parse_angle_deg(start_raw).map_err(|e| RhinoCmdError::Syntax {
            command: "ARC",
            reason: e,
        })?;

        let end_opt = args
            .positional
            .get(3)
            .map(String::as_str)
            .or_else(|| args.get_opt(&["end", "a1", "end_deg"]));
        let sweep_opt = args.get_opt(&["sweep", "sweep_deg", "delta"]);

        if end_opt.is_some() && sweep_opt.is_some() {
            return Err(RhinoCmdError::Syntax {
                command: "ARC",
                reason: "cannot specify both end=... and sweep=... simultaneously".into(),
            });
        }

        let end_deg = if let Some(sweep_raw) = sweep_opt {
            let sweep_deg = parse_angle_deg(sweep_raw).map_err(|e| RhinoCmdError::Syntax {
                command: "ARC",
                reason: e,
            })?;
            start_deg + sweep_deg
        } else if let Some(end_raw) = end_opt {
            parse_angle_deg(end_raw).map_err(|e| RhinoCmdError::Syntax {
                command: "ARC",
                reason: e,
            })?
        } else {
            180.0
        };

        let crv = build_nurbs_arc_curve(center, radius, start_deg, end_deg)?;
        (crv, Vec2d::new(center.x, center.y))
    };

    let thickness_mm = args.get_len("ARC", &["thick", "thickness", "t"], 0.0)?;
    let span_dist = resolve_curve_extrude_distance(
        "ARC",
        args,
        &["extrude", "w", "width", "depth", "h"],
        600.0,
    )?;
    let extrude_vec = default_curve_extrude_vec(&curve, span_dist);
    let surface = build_nurbs_extruded_curve_surface(&curve, extrude_vec, thickness_mm)?;

    let story_id = args.get_story("ARC", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Timber")
        .to_string();
    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("NURBS Arc {id}"));

    let element = BimElement::NurbsSurface {
        id,
        name,
        story_id,
        layer: "Roofs".into(),
        surface,
        material,
    };
    let report = doc.apply_op(Op::AddElement {
        element: element.clone(),
    })?;
    curves.record(id, curve, element);
    *cursor = new_cursor;
    Ok(report)
}

fn default_curve_extrude_vec(curve: &NurbsCurveData, dist_mm: f64) -> Vec3d {
    let mag = dist_mm;
    let Some(bb) = curve.control_bbox() else {
        return Vec3d::new(0.0, 0.0, mag);
    };
    let sz = bb.size();
    // If curve is horizontal in XY (`dz ~ 0`), extrude vertically `+Z`;
    // if curve is a vertical arch in XZ/YZ, extrude horizontally perpendicular to its chord!
    if sz.z <= 1e-3 {
        Vec3d::new(0.0, 0.0, mag)
    } else {
        let chord = *curve.control_points.last().unwrap() - curve.control_points[0];
        let horiz = Vec2d::new(chord.x, chord.y);
        if horiz.length() > 1e-3 {
            let perp = Vec2d::new(-horiz.y, horiz.x).normalize();
            Vec3d::new(perp.x * mag, perp.y * mag, 0.0)
        } else {
            Vec3d::new(0.0, mag, 0.0)
        }
    }
}

fn cmd_interp_crv(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
    curves: &mut CurveRegistry,
) -> Result<DeltaReport, RhinoCmdError> {
    if args.positional.len() < 2 {
        return Err(RhinoCmdError::Syntax {
            command: "INTERPCRV",
            reason: "expected INTERPCRV <p1> <p2> [<p3> ...] [deg=3]".into(),
        });
    }

    let req_deg = match args.get_opt(&["deg", "degree"]) {
        Some(raw) => raw.parse::<usize>().map_err(|_| RhinoCmdError::Syntax {
            command: "INTERPCRV",
            reason: format!("invalid degree '{raw}'"),
        })?,
        None => 3,
    };

    let mut pts = Vec::with_capacity(args.positional.len());
    let mut local_anchor = *cursor;
    for tok in &args.positional {
        let p = parse_coord_3d(tok, local_anchor)?;
        local_anchor = Vec2d::new(p.x, p.y);
        pts.push(p);
    }

    let curve = build_nurbs_interp_curve(&pts, req_deg)?;
    let thickness_mm = args.get_len("INTERPCRV", &["thick", "thickness", "t"], 0.0)?;
    let extrude_dist =
        resolve_curve_extrude_distance("INTERPCRV", args, &["extrude", "w", "width", "h"], 300.0)?;
    let extrude_vec = default_curve_extrude_vec(&curve, extrude_dist);
    let surface = build_nurbs_extruded_curve_surface(&curve, extrude_vec, thickness_mm)?;

    let story_id = args.get_story("INTERPCRV", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Timber")
        .to_string();
    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("NURBS Curve {id}"));

    let element = BimElement::NurbsSurface {
        id,
        name,
        story_id,
        layer: "Roofs".into(),
        surface,
        material,
    };
    let report = doc.apply_op(Op::AddElement {
        element: element.clone(),
    })?;
    curves.record(id, curve, element);
    *cursor = local_anchor;
    Ok(report)
}

fn cmd_loft(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
    curves: &mut CurveRegistry,
) -> Result<DeltaReport, RhinoCmdError> {
    let thickness_mm = args.get_len("LOFT", &["thick", "thickness", "t"], 120.0)?;
    let story_id = args.get_story("LOFT", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Timber")
        .to_string();
    let req_deg = match args.get_opt(&["deg", "degree"]) {
        Some(raw) => raw.parse::<usize>().map_err(|_| RhinoCmdError::Syntax {
            command: "LOFT",
            reason: format!("invalid degree '{raw}'"),
        })?,
        None => 3,
    };

    let has_inline_pipe = args.positional.iter().any(|t| t == "|");
    let profiles: Vec<NurbsCurveData> = if has_inline_pipe {
        let mut built = Vec::new();
        let mut current_pts = Vec::new();
        let mut local_anchor = *cursor;

        for tok in &args.positional {
            if tok == "|" {
                if !current_pts.is_empty() {
                    built.push(build_nurbs_interp_curve(&current_pts, req_deg)?);
                    current_pts.clear();
                }
            } else {
                let p = parse_coord_3d(tok, local_anchor)?;
                local_anchor = Vec2d::new(p.x, p.y);
                current_pts.push(p);
            }
        }
        if !current_pts.is_empty() {
            built.push(build_nurbs_interp_curve(&current_pts, req_deg)?);
        }
        built
    } else {
        curves.reconcile_with_doc(doc);
        let live_selection: Vec<ElementId> = doc
            .active_selection
            .iter()
            .copied()
            .filter(|id| doc.elements.contains_key(id))
            .collect();
        let target_ids: Vec<ElementId> = if args.positional.is_empty() {
            if live_selection.len() >= 2 {
                live_selection
            } else if curves.order.len() >= 2 {
                curves.order.clone()
            } else {
                return Err(RhinoCmdError::Syntax {
                    command: "LOFT",
                    reason: "expected LOFT <id1> <id2> [...] or at least 2 authored NURBS curves"
                        .into(),
                });
            }
        } else {
            let mut ids = Vec::new();
            for tok in &args.positional {
                for id in resolve_target_ids("LOFT", tok, doc)? {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            ids
        };

        if target_ids.len() < 2 {
            return Err(RhinoCmdError::Syntax {
                command: "LOFT",
                reason: "LOFT requires at least 2 profile curve elements".into(),
            });
        }

        let mut extracted = Vec::with_capacity(target_ids.len());
        for id in target_ids {
            // Resolve from live `doc.elements` FIRST so moves, rotations, deletes, and undos are always respected!
            let Some(live_el) = doc.elements.get(&id) else {
                return Err(RhinoCmdError::Core(
                    mrarch_core::CoreError::ElementNotFound(id),
                ));
            };
            if let Some(crv) = extract_element_profile_curve(doc, live_el) {
                extracted.push(crv);
            } else if let Some((cached_crv, snap_el)) = curves.by_id.get(&id) {
                if snap_el == live_el {
                    extracted.push(cached_crv.clone());
                } else {
                    return Err(RhinoCmdError::Syntax {
                        command: "LOFT",
                        reason: format!("element #{id} has no extractable NURBS profile curve"),
                    });
                }
            } else {
                return Err(RhinoCmdError::Syntax {
                    command: "LOFT",
                    reason: format!("element #{id} has no extractable NURBS profile curve"),
                });
            }
        }
        extracted
    };

    let surface = build_nurbs_loft_surface(&profiles, thickness_mm)?;
    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Lofted Surface {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::NurbsSurface {
            id,
            name,
            story_id,
            layer: "Roofs".into(),
            surface,
            material,
        },
    })?;
    Ok(report)
}

fn cmd_vault(
    doc: &mut Document,
    args: &ParsedArgs,
    cursor: &mut Vec2d,
) -> Result<DeltaReport, RhinoCmdError> {
    let mut base_z = args.get_len("VAULT", &["z", "elev", "base_elevation"], 3300.0)?;
    let mut rise_mm = args.get_len("VAULT", &["rise", "h", "arch_rise"], 1800.0)?;
    let thickness_mm = args.get_len("VAULT", &["thick", "thickness", "t"], 120.0)?;

    let (origin_xy, span_raw, depth_raw, rise_pos_opt) = if args.positional.len() >= 2
        && !is_coord_token(&args.positional[0])
    {
        (
            Vec2d::ZERO,
            &args.positional[0],
            &args.positional[1],
            args.positional.get(2),
        )
    } else if args.positional.len() >= 3 {
        let p3 = parse_coord_3d(&args.positional[0], *cursor)?;
        if args.positional[0].split(',').count() == 3
            && args.get_opt(&["z", "elev", "base_elevation"]).is_none()
        {
            base_z = p3.z;
        }
        (
            Vec2d::new(p3.x, p3.y),
            &args.positional[1],
            &args.positional[2],
            args.positional.get(3),
        )
    } else {
        return Err(RhinoCmdError::Syntax {
                command: "VAULT",
                reason:
                    "expected VAULT [<x,y[,z]>] <span_w> <depth_d> [rise=1800mm] [z=3300mm] [thick=120mm]"
                        .into(),
            });
    };

    if let Some(r_tok) = rise_pos_opt {
        if args.get_opt(&["rise", "h", "arch_rise"]).is_none() {
            rise_mm = parse_length_mm(r_tok).map_err(|e| RhinoCmdError::Syntax {
                command: "VAULT",
                reason: e.to_string(),
            })?;
        }
    }

    let span_mm = parse_length_mm(span_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "VAULT",
        reason: e.to_string(),
    })?;
    let depth_mm = parse_length_mm(depth_raw).map_err(|e| RhinoCmdError::Syntax {
        command: "VAULT",
        reason: e.to_string(),
    })?;

    let eave_ratio = match args.get_opt(&["kind", "type"]) {
        Some(k) if k.eq_ignore_ascii_case("barrel") => 1.0,
        Some(k) if k.eq_ignore_ascii_case("hypar") || k.eq_ignore_ascii_case("saddle") => 1.15,
        _ => 0.85,
    };

    let origin_3d = Vec3d::new(origin_xy.x, origin_xy.y, base_z);
    let surface = build_nurbs_vault_surface(
        origin_3d,
        span_mm,
        depth_mm,
        rise_mm,
        eave_ratio,
        thickness_mm,
    )?;

    let story_id = args.get_story("VAULT", 1)?;
    let material = args
        .get_opt(&["mat", "material"])
        .unwrap_or("Timber")
        .to_string();
    let id = doc.alloc_element_id();
    let name = args
        .get_opt(&["name"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("NURBS Vault {id}"));

    let report = doc.apply_op(Op::AddElement {
        element: BimElement::NurbsSurface {
            id,
            name,
            story_id,
            layer: "Roofs".into(),
            surface,
            material,
        },
    })?;
    *cursor = origin_xy;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_supports_case_insensitive_aliases_relative_and_polar_coords() {
        let mut doc = Document::new("RhinoWallTest");
        let exec = RhinoCommandExecutor::new();

        // First command: absolute start + @dx,dy relative end
        let r1 = exec
            .execute_text(&mut doc, "wa 1000,500 @6000,0 thick=300mm h=3.6m mat=Brick")
            .unwrap();
        assert_eq!(r1.added_ids, vec![1]);
        match doc.elements.get(&1).unwrap() {
            BimElement::Wall {
                start,
                end,
                thickness_mm,
                height_mm,
                material,
                ..
            } => {
                assert_eq!(*start, Vec2d::new(1000.0, 500.0));
                assert_eq!(*end, Vec2d::new(7000.0, 500.0));
                assert!((thickness_mm - 300.0).abs() < 1e-9);
                assert!((height_mm - 3600.0).abs() < 1e-9);
                assert_eq!(material, "Brick");
            }
            other => panic!("expected Wall, got {other:?}"),
        }

        // Second command on same executor: relative to previous endpoint (7000, 500) + polar @4000<90
        let r2 = exec.execute_text(&mut doc, "Wall @0,0 @4000<90").unwrap();
        assert_eq!(r2.added_ids, vec![2]);
        match doc.elements.get(&2).unwrap() {
            BimElement::Wall { start, end, .. } => {
                assert_eq!(*start, Vec2d::new(7000.0, 500.0));
                assert_eq!(*end, Vec2d::new(7000.0, 4500.0));
            }
            other => panic!("expected Wall, got {other:?}"),
        }
    }

    #[test]
    fn polar_and_relative_from_origin_on_fresh_executor() {
        let mut doc = Document::new("OriginPolar");
        let exec = RhinoCommandExecutor::new();
        exec.execute_text(&mut doc, "WA @1000,2000 @5m<180")
            .unwrap();
        match doc.elements.get(&1).unwrap() {
            BimElement::Wall { start, end, .. } => {
                assert_eq!(*start, Vec2d::new(1000.0, 2000.0));
                assert_eq!(*end, Vec2d::new(-4000.0, 2000.0));
            }
            other => panic!("expected Wall, got {other:?}"),
        }
    }

    #[test]
    fn rect_wall_creates_four_batch_walls_with_outward_exterior_normals() {
        let mut doc = Document::new("RectWallTest");
        let exec = RhinoCommandExecutor::new();
        let rep = exec
            .execute_text(&mut doc, "REC 0,0 12000 8000 thick=240mm h=3300mm")
            .unwrap();
        assert_eq!(rep.revision, 1);
        assert_eq!(rep.added_ids.len(), 4);

        let center = Vec2d::new(6000.0, 4000.0);
        for id in &rep.added_ids {
            if let BimElement::Wall {
                start,
                end,
                exterior_side_left,
                ..
            } = doc.elements.get(id).unwrap()
            {
                let dir = (*end - *start).normalize();
                let left_normal = Vec2d::new(-dir.y, dir.x);
                let ext_normal = if *exterior_side_left {
                    left_normal
                } else {
                    -left_normal
                };
                let mid = (*start + *end) * 0.5;
                // Outward normal must point strictly away from rectangle interior center
                assert!(
                    ext_normal.dot(mid - center) > 0.99,
                    "wall #{id} exterior normal {ext_normal:?} did not point outward from {center:?}"
                );
            } else {
                panic!("expected Wall");
            }
        }

        // Single undo reverts all 4 walls because REC used one Op::Batch
        exec.execute_text(&mut doc, "UNDO").unwrap();
        assert!(doc.elements.is_empty());
        exec.execute_text(&mut doc, "REDO").unwrap();
        assert_eq!(doc.elements.len(), 4);
    }

    #[test]
    fn openings_window_full_height_door_and_archway_work_with_selected_and_id() {
        let mut doc = Document::new("OpeningsTest");
        let exec = RhinoCommandExecutor::new();
        exec.execute_text(&mut doc, "WA 0,0 10000,0 h=3300mm")
            .unwrap();
        exec.execute_text(&mut doc, "SEL 1").unwrap();

        // Centered window on `selected` wall
        exec.execute_text(
            &mut doc,
            "WIN selected offset=mid w=2000mm h=1500mm sill=900mm",
        )
        .unwrap();
        // Full-height door (sill=0, h=3300mm) on wall 1
        exec.execute_text(&mut doc, "DR 1 offset=2000mm w=1000mm h=3300mm sill=0")
            .unwrap();
        // Archway (excluded from glazing area)
        let rep = exec
            .execute_text(&mut doc, "ARCH 1 offset=8200mm w=1500mm h=2400mm")
            .unwrap();

        assert!(
            rep.warnings.is_empty(),
            "unexpected warnings: {:?}",
            rep.warnings
        );
        // Glazing area includes ONLY the 2.0m x 1.5m = 3.0 m^2 window
        assert!((rep.glazing_area_m2 - 3.0).abs() < 1e-6);
    }

    #[test]
    fn slab_slabpoly_column_colgrid_roof_stair_room_and_box_commands() {
        let mut doc = Document::new("AllElements");
        let exec = RhinoCommandExecutor::new();

        let sl = exec
            .execute_text(&mut doc, "SL 0,0 12m 8m thick=200mm z=0 mat=Concrete")
            .unwrap();
        assert!((sl.gross_floor_area_m2 - 96.0).abs() < 1e-6);

        let slp = exec
            .execute_text(
                &mut doc,
                "SLPOLY 0,8000 @4000,0 @0,3000 @-4000,0 thick=180mm",
            )
            .unwrap();
        assert!((slp.gross_floor_area_m2 - 108.0).abs() < 1e-6);

        exec.execute_text(&mut doc, "COL 6000,4000 d=350mm h=3300mm round mat=Timber")
            .unwrap();
        match doc.elements.values().last().unwrap() {
            BimElement::Column {
                circular,
                width_mm,
                depth_mm,
                ..
            } => {
                assert!(*circular);
                assert!((width_mm - 350.0).abs() < 1e-9);
                assert!((depth_mm - 350.0).abs() < 1e-9);
            }
            _ => panic!("expected Column"),
        }

        let cg = exec
            .execute_text(
                &mut doc,
                "COLGRID 3 2 4000 4000 origin=0,0 d=300mm h=3300mm round",
            )
            .unwrap();
        assert_eq!(cg.added_ids.len(), 6);

        exec.execute_text(
            &mut doc,
            "RF gable 0,0 12000 8000 z=3300mm pitch=22 overhang=600mm ridge=x thick=220mm",
        )
        .unwrap();
        exec.execute_text(
            &mut doc,
            "ST 1000,1000 @5220,0 w=1200mm rise=3300mm steps=20",
        )
        .unwrap();
        exec.execute_text(&mut doc, "RM \"Tea Room\" 0,0 6000 4000 cat=Hospitality")
            .unwrap();
        exec.execute_text(&mut doc, "BOX 0,0,0 2000 1500 1000 name=\"Bench\"")
            .unwrap();

        match doc.elements.values().last().unwrap() {
            BimElement::DirectSolid { name, mesh, .. } => {
                assert_eq!(name, "Bench");
                assert!((mesh.volume_mm3() - 3_000_000_000.0).abs() < 1.0);
            }
            _ => panic!("expected DirectSolid"),
        }
    }

    #[test]
    fn move_rotate_select_delete_section_and_story_commands() {
        let mut doc = Document::new("Transforms");
        let exec = RhinoCommandExecutor::new();

        exec.execute_text(&mut doc, "STORY 2F 3300mm 3300mm")
            .unwrap();
        assert_eq!(doc.stories.len(), 2);

        exec.execute_text(&mut doc, "WA 0,0 6000,0 story=2")
            .unwrap();
        exec.execute_text(&mut doc, "WIN 1 offset=mid w=1800mm h=1500mm")
            .unwrap();

        exec.execute_text(&mut doc, "SEL walls").unwrap();
        assert_eq!(doc.active_selection, vec![1]);

        // Move selected wall by (1000, 2000, 0)
        exec.execute_text(&mut doc, "M selected 1000,2000,0")
            .unwrap();
        // Rotate selected wall 90 deg around its centroid (4000, 2000)
        exec.execute_text(&mut doc, "RO selected 90").unwrap();
        if let BimElement::Wall { start, end, .. } = doc.elements.get(&1).unwrap() {
            assert!((start.x - 4000.0).abs() < 1e-9 && (start.y - (-1000.0)).abs() < 1e-9);
            assert!((end.x - 4000.0).abs() < 1e-9 && (end.y - 5000.0).abs() < 1e-9);
        } else {
            panic!("expected Wall");
        }

        // Section plane Z -> Y -> off
        exec.execute_text(&mut doc, "SEC z 1200mm").unwrap();
        assert!(doc.section_plane.enabled);
        assert!((doc.section_plane.origin.z - 1200.0).abs() < 1e-9);
        exec.execute_text(&mut doc, "SEC y 2500mm").unwrap();
        assert!((doc.section_plane.origin.y - 2500.0).abs() < 1e-9);
        exec.execute_text(&mut doc, "SEC off").unwrap();
        assert!(!doc.section_plane.enabled);

        // Delete wall 1 cascades hosted window 2
        let del = exec.execute_text(&mut doc, "DEL 1").unwrap();
        assert_eq!(del.removed_ids, vec![1, 2]);
        assert!(doc.elements.is_empty());
    }

    #[test]
    fn autocomplete_ranks_exact_and_prefix_aliases_case_insensitively() {
        let all = suggest_commands("");
        assert!(all.len() >= 19);

        let wa = suggest_commands("wa");
        assert_eq!(wa[0].alias, "WA");
        assert_eq!(wa[0].canonical, "Wall");

        let col = suggest_commands("COL");
        assert_eq!(col.len(), 2);
        assert_eq!(col[0].alias, "COL");
        assert_eq!(col[1].alias, "COLGRID");

        let r_hints = suggest_commands("r");
        let aliases: Vec<&str> = r_hints.iter().map(|h| h.alias.as_str()).collect();
        assert!(aliases.contains(&"REC"));
        assert!(aliases.contains(&"RF"));
        assert!(aliases.contains(&"RM"));
        assert!(aliases.contains(&"RO"));
        assert!(aliases.contains(&"REDO"));
    }

    #[test]
    fn multi_statement_macro_rolls_back_atomically_on_error() {
        let mut doc = Document::new("MacroRollback");
        let exec = RhinoCommandExecutor::new();
        let err = exec.execute_text(&mut doc, "WA 0,0 6000,0; WIN 999 w=1500mm");
        assert!(err.is_err());
        assert_eq!(doc.revision, 0);
        assert!(doc.elements.is_empty());
    }

    #[test]
    fn closed_polyline_wall_chain_and_quoted_materials_work() {
        let mut doc = Document::new("PolyChain");
        let exec = RhinoCommandExecutor::new();
        let rep = exec
            .execute_text(
                &mut doc,
                "WA 0,0 @5000,0 @0,4000 @-5000,0 C mat=\"Fair-faced Concrete\"",
            )
            .unwrap();
        assert_eq!(rep.added_ids.len(), 4);
        if let BimElement::Wall {
            start,
            end,
            material,
            ..
        } = doc.elements.get(&4).unwrap()
        {
            assert_eq!(*start, Vec2d::new(0.0, 4000.0));
            assert_eq!(*end, Vec2d::ZERO);
            assert_eq!(material, "Fair-faced Concrete");
        } else {
            panic!("expected closing Wall");
        }
    }

    #[test]
    fn rotate_around_origin_and_custom_pivot_updates_column_and_roof_axes() {
        let mut doc = Document::new("RotateDetails");
        let exec = RhinoCommandExecutor::new();

        exec.execute_text(&mut doc, "COL 2000,0 w=600mm d=300mm")
            .unwrap();
        exec.execute_text(&mut doc, "RO 1 90 origin").unwrap();
        match doc.elements.get(&1).unwrap() {
            BimElement::Column {
                center,
                width_mm,
                depth_mm,
                ..
            } => {
                assert!((center.x - 0.0).abs() < 1e-9 && (center.y - 2000.0).abs() < 1e-9);
                assert_eq!((*width_mm, *depth_mm), (300.0, 600.0));
            }
            _ => panic!("expected Column"),
        }

        exec.execute_text(&mut doc, "RF gable 0,0 8000 6000 ridge=x")
            .unwrap();
        exec.execute_text(&mut doc, "RO 2 90 pivot=4000,3000")
            .unwrap();
        match doc.elements.get(&2).unwrap() {
            BimElement::Roof {
                roof_kind: RoofKind::Gable { ridge_along_x, .. },
                ..
            } => assert!(!*ridge_along_x),
            _ => panic!("expected Gable Roof"),
        }
    }

    #[test]
    fn select_category_filters_and_unknown_command_errors() {
        let mut doc = Document::new("SelectFilters");
        let exec = RhinoCommandExecutor::new();
        exec.execute_text(&mut doc, "WA 0,0 8000,0").unwrap();
        exec.execute_text(&mut doc, "WIN 1 offset=2000mm").unwrap();
        exec.execute_text(&mut doc, "DR 1 offset=6000mm").unwrap();
        exec.execute_text(&mut doc, "COL 4000,4000").unwrap();

        exec.execute_text(&mut doc, "SEL windows").unwrap();
        assert_eq!(doc.active_selection, vec![2]);
        exec.execute_text(&mut doc, "SEL doors").unwrap();
        assert_eq!(doc.active_selection, vec![3]);
        exec.execute_text(&mut doc, "SEL columns").unwrap();
        assert_eq!(doc.active_selection, vec![4]);
        exec.execute_text(&mut doc, "SEL all").unwrap();
        assert_eq!(doc.active_selection.len(), 4);
        exec.execute_text(&mut doc, "SEL none").unwrap();
        assert!(doc.active_selection.is_empty());

        assert!(exec.execute_text(&mut doc, "FOOBAR 1 2 3").is_err());
        assert!(exec.execute_text(&mut doc, "   ").is_err());
    }

    #[test]
    fn regression_p0_6_1_cascade_safe_batch_delete_and_dedup() {
        let mut doc = Document::new("CascadeBatchDelete");
        let exec = RhinoCommandExecutor::new();
        exec.execute_text(&mut doc, "WA 0,0 6000,0").unwrap();
        exec.execute_text(&mut doc, "WIN 1 offset=mid").unwrap();
        exec.execute_text(&mut doc, "DR 1 offset=1200mm").unwrap();

        // `SEL all; DEL selected` deletes Wall #1 + hosted Openings #2, #3 without ElementNotFound
        let rep = exec
            .execute_text(&mut doc, "SEL all; DEL selected")
            .unwrap();
        assert_eq!(rep.removed_ids, vec![1, 2, 3]);
        assert!(doc.elements.is_empty());

        // Duplicate target IDs and wall-before-opening explicit lists also succeed cleanly
        exec.execute_text(&mut doc, "WA 0,0 6000,0; WIN 4 offset=mid")
            .unwrap();
        let rep2 = exec.execute_text(&mut doc, "DEL 4,5,4").unwrap();
        assert_eq!(rep2.removed_ids, vec![4, 5]);
        assert!(doc.elements.is_empty());
    }

    #[test]
    fn regression_p0_6_2_colgrid_checked_mul_and_2500_cap() {
        let mut doc = Document::new("ColGridCap");
        let exec = RhinoCommandExecutor::new();

        // Overflow, >2500, and 0 counts must be rejected without panic or ID leakage
        for bad in [
            "COLGRID 51 50 3000 3000",
            "COLGRID 4294967296 4294967296 3000 3000",
            "COLGRID 999999999999999999999999999 2 3000 3000",
            "COLGRID 0 4 3000 3000",
        ] {
            assert!(exec.execute_text(&mut doc, bad).is_err(), "{bad} must fail");
            assert_eq!(doc.revision, 0);
            assert_eq!(doc.next_element_id, 1);
            assert!(doc.elements.is_empty());
        }

        // Exact 50x50 = 2500 cap succeeds
        let ok = exec
            .execute_text(&mut doc, "COLGRID 50 50 3000 3000")
            .unwrap();
        assert_eq!(ok.added_ids.len(), MAX_COLUMN_GRID_COUNT);
    }

    #[test]
    fn regression_p1_6_3_and_c8_macro_net_report_and_failed_single_id_rollback() {
        let mut doc = Document::new("MacroNetAndRollback");
        let exec = RhinoCommandExecutor::new();

        // Failed single command must NOT consume next_element_id or advance cursor
        assert!(exec.execute_text(&mut doc, "WA 0,0 0,0").is_err());
        assert_eq!(doc.revision, 0);
        assert_eq!(doc.next_element_id, 1);
        assert_eq!(exec.last_point(), Vec2d::ZERO);

        // Multi-statement macro accumulates all added IDs across statements (even ending in SEL)
        let rep = exec
            .execute_text(&mut doc, "WA 0,0 6000,0; WIN 1 offset=mid; SEL 1")
            .unwrap();
        assert_eq!(rep.added_ids, vec![1, 2]);
        assert_eq!(rep.total_elements, 2);

        // Add-then-delete inside a macro reconciles to zero net added/removed for that temp element
        let rep_cancel = exec.execute_text(&mut doc, "COL 1000,1000; DEL 3").unwrap();
        assert!(rep_cancel.added_ids.is_empty());
        assert!(rep_cancel.removed_ids.is_empty());

        // UNDO / REDO report net element diffs
        exec.execute_text(&mut doc, "COL 2000,2000").unwrap();
        let col_id = *doc.elements.keys().max().unwrap();
        let undo_rep = exec.execute_text(&mut doc, "UNDO").unwrap();
        assert_eq!(undo_rep.removed_ids, vec![col_id]);
        let redo_rep = exec.execute_text(&mut doc, "REDO").unwrap();
        assert_eq!(redo_rep.added_ids, vec![col_id]);
    }

    #[test]
    fn regression_p1_c9_rotate_collective_bbox_pivot_and_unrepresentable_rejection() {
        let mut doc = Document::new("RotateBBoxAndValidation");
        let exec = RhinoCommandExecutor::new();

        // Two boxes spanning X in [0, 1000] and [2000, 6000] -> collective X range [0, 6000], pivot X = 3000
        exec.execute_text(&mut doc, "BOX 0,0,0 1000 1000 1000")
            .unwrap();
        exec.execute_text(&mut doc, "BOX 2000,0,0 4000 1000 1000")
            .unwrap();
        exec.execute_text(&mut doc, "RO 1,2 180").unwrap();
        let bb = doc.estimate_scene_bbox().unwrap();
        assert!((bb.min.x - 0.0).abs() < 1e-6, "got min.x = {}", bb.min.x);
        assert!((bb.max.x - 6000.0).abs() < 1e-6, "got max.x = {}", bb.max.x);

        // Non-90° rotation on rectangular column must fail without mutating doc
        exec.execute_text(&mut doc, "COL 0,0 w=600mm d=300mm")
            .unwrap();
        let rev_before = doc.revision;
        assert!(exec.execute_text(&mut doc, "RO 3 45 origin").is_err());
        assert_eq!(doc.revision, rev_before);

        // Standalone hosted opening rotation must fail, while rotating wall+opening together succeeds
        exec.execute_text(&mut doc, "WA 0,0 6000,0; WIN 4 offset=mid")
            .unwrap();
        let rev_wall = doc.revision;
        assert!(exec.execute_text(&mut doc, "RO 5 90").is_err());
        assert_eq!(doc.revision, rev_wall);
        assert!(exec.execute_text(&mut doc, "RO 4,5 90").is_ok());
    }

    #[test]
    fn regression_p2_c11_and_p2_6_6_6_9_strict_2d_coords_dz_warning_and_studio_shorthands() {
        let mut doc = Document::new("Strict2DAndStudioChips");
        let exec = RhinoCommandExecutor::new();

        // 3rd field in 2D coordinates must be rejected (and trigger full macro rollback)
        assert!(exec.execute_text(&mut doc, "WA 0,0 @6000,0,typo").is_err());
        assert!(exec
            .execute_text(&mut doc, "WA 0,0 6000,0; WA 0,0 0,4000,extra")
            .is_err());
        assert!(doc.elements.is_empty());

        // Translating a story-bound Column with dz != 0 emits an explicit warning
        exec.execute_text(&mut doc, "COL 0,0").unwrap();
        let mv = exec.execute_text(&mut doc, "M 1 500,0,300").unwrap();
        assert!(
            mv.warnings.iter().any(|w| w.contains("story-bound")),
            "expected story-bound dz warning, got {:?}",
            mv.warnings
        );

        // Studio UI quick chips and space-separated shorthands work cleanly
        let mut studio_doc = Document::new("StudioChips");
        exec.execute_text(&mut studio_doc, "slab 6m 4.5m").unwrap();
        assert!((studio_doc.gross_floor_area_m2() - 27.0).abs() < 1e-6);
        exec.execute_text(&mut studio_doc, "wall 0 0 6m 0").unwrap();
        exec.execute_text(&mut studio_doc, "REC 12m 8m").unwrap();

        let mut demo_doc = Document::new("DemoChip");
        let demo_rep = exec.execute_text(&mut demo_doc, "demo").unwrap();
        assert!(demo_rep.added_ids.len() >= 6);
    }

    #[test]
    fn nurbs_circle_arc_interpcrv_loft_and_vault_rhino_commands() {
        use crate::nurbs_geom::{eval_nurbs_curve, eval_nurbs_surface};

        let mut doc = Document::new("RhinoNurbsSuite");
        let exec = RhinoCommandExecutor::new();

        // 1. CIRCLE as circular column + CIRCLE as rational NURBS surfaces at two elevations, then LOFT
        exec.execute_text(&mut doc, "CIRCLE 2000,2000 200mm col h=3300mm mat=Timber")
            .unwrap();
        assert!(matches!(
            doc.elements.get(&1),
            Some(BimElement::Column {
                circular: true,
                width_mm,
                ..
            }) if (*width_mm - 400.0).abs() < 1e-6
        ));

        exec.execute_text(&mut doc, "CIRCLE 6000,4000,0 3000mm")
            .unwrap();
        exec.execute_text(&mut doc, "CIRCLE 6000,4000,4500 1800mm")
            .unwrap();
        // Verify exact rational circle radius at u = 0.125 (45 deg)
        let crv2 = exec.recorded_curve(2).unwrap();
        assert!(crv2.is_valid_shape());
        let p_diag = eval_nurbs_curve(&crv2, 0.125);
        let dist = (p_diag - Vec3d::new(6000.0, 4000.0, 0.0)).length();
        assert!(
            (dist - 3000.0).abs() < 1e-6,
            "rational NURBS circle must have exact radius 3000, got {dist}"
        );

        // Stateless `execute_rhino_command` LOFT across Circle #2 and Circle #3!
        let loft_circles =
            execute_rhino_command(&mut doc, "LOFT 2 3 thick=100mm mat=Steel").unwrap();
        let loft_id = loft_circles.added_ids[0];
        match doc.elements.get(&loft_id).unwrap() {
            BimElement::NurbsSurface { surface, .. } => {
                assert!(surface.is_valid_shape());
                assert!((surface.thickness_mm - 100.0).abs() < 1e-6);
                let mid = eval_nurbs_surface(surface, 0.125, 0.5);
                let r_mid = ((mid.x - 6000.0).powi(2) + (mid.y - 4000.0).powi(2)).sqrt();
                assert!((r_mid - 2400.0).abs() < 1e-3);
            }
            other => panic!("expected lofted NurbsSurface, got {other:?}"),
        }

        // 2. 3-point vertical 3D ARC + center-angle ARC
        let mut arc_doc = Document::new("RhinoArcs");
        exec.execute_text(
            &mut arc_doc,
            "ARC 0,0,0 6000,0,1800 12000,0,0 extrude=8000mm thick=120mm",
        )
        .unwrap();
        exec.execute_text(&mut arc_doc, "ARC 0,0,0 4000mm 0 180 extrude=500mm")
            .unwrap();
        for id in [1u64, 2u64] {
            match arc_doc.elements.get(&id).unwrap() {
                BimElement::NurbsSurface { surface, .. } => assert!(surface.is_valid_shape()),
                other => panic!("expected NurbsSurface for ARC, got {other:?}"),
            }
        }

        // 3. INTERPCRV + macro LOFT + inline `|` LOFT
        let mut loft_doc = Document::new("InterpAndLoft");
        let macro_rep = exec
            .execute_text(
                &mut loft_doc,
                "INTERPCRV 0,0,3000 4000,0,4500 8000,0,3900 12000,0,3000; \
                 INTERPCRV 0,8000,3000 4000,8000,3800 8000,8000,4800 12000,8000,3000; \
                 LOFT 1 2 thick=140mm mat=Timber",
            )
            .unwrap();
        assert_eq!(macro_rep.added_ids.len(), 3);
        let crv1 = exec.recorded_curve(1).unwrap();
        assert!(crv1.is_valid_shape());
        assert!((eval_nurbs_curve(&crv1, 0.0) - Vec3d::new(0.0, 0.0, 3000.0)).length() < 1e-4);
        assert!((eval_nurbs_curve(&crv1, 1.0) - Vec3d::new(12000.0, 0.0, 3000.0)).length() < 1e-4);

        let inline_loft = exec
            .execute_text(
                &mut loft_doc,
                "LOFT 0,0,0 5000,0,1200 10000,0,0 | 0,6000,0 5000,6000,1800 10000,6000,0 thick=110mm",
            )
            .unwrap();
        assert_eq!(inline_loft.added_ids.len(), 1);

        // 4. VAULT doubly-curved canopy + SEL nurbs + Move/Rotate support
        let mut vault_doc = Document::new("RhinoVault");
        exec.execute_text(
            &mut vault_doc,
            "VAULT 0,0,3300 12m 8m rise=1.8m thick=120mm mat=Timber",
        )
        .unwrap();
        exec.execute_text(&mut vault_doc, "SEL nurbs").unwrap();
        assert_eq!(vault_doc.active_selection, vec![1]);

        match vault_doc.elements.get(&1).unwrap() {
            BimElement::NurbsSurface { surface, .. } => {
                assert!(surface.is_valid_shape());
                let apex = eval_nurbs_surface(surface, 0.5, 0.5);
                assert!((apex.x - 6000.0).abs() < 1e-4);
                assert!((apex.y - 4000.0).abs() < 1e-4);
                assert!(
                    (apex.z - (3300.0 + 1800.0)).abs() < 1e-3,
                    "vault apex Z should reach 5100 mm, got {}",
                    apex.z
                );
            }
            other => panic!("expected vault NurbsSurface, got {other:?}"),
        }
    }

    #[test]
    fn nurbs_autocomplete_hints_and_failed_loft_macro_rollback() {
        assert_eq!(suggest_commands("cir")[0].alias, "CIRCLE");
        assert_eq!(suggest_commands("arc")[0].alias, "ARC");
        assert_eq!(suggest_commands("int")[0].alias, "INTERPCRV");
        assert_eq!(suggest_commands("lof")[0].alias, "LOFT");
        assert_eq!(suggest_commands("vau")[0].alias, "VAULT");
        assert_eq!(suggest_commands("canopy")[0].alias, "VAULT");

        let mut doc = Document::new("FailedLoftRollback");
        let exec = RhinoCommandExecutor::new();
        // Macro creating a curve then attempting an invalid 1-profile LOFT must roll back both doc and curve registry!
        let err = exec.execute_text(&mut doc, "CIRCLE 0,0,0 2000; LOFT 1");
        assert!(err.is_err());
        assert_eq!(doc.revision, 0);
        assert!(doc.elements.is_empty());
        assert!(exec.recorded_curve(1).is_none());
    }

    #[test]
    fn c17_c18_c20_loft_live_geometry_prune_ghosts_rational_3section_and_arc_sweep_extrude_zero() {
        use crate::nurbs_geom::{eval_nurbs_curve, eval_nurbs_surface};

        // 1. C17: Moving Circle #2 before LOFT 1 2 shifts the lofted top rim center to X = 500
        let mut doc = Document::new("LoftLiveMove");
        let exec = RhinoCommandExecutor::new();
        exec.execute_text(&mut doc, "CIRCLE 0,0,0 1000").unwrap();
        exec.execute_text(&mut doc, "CIRCLE 0,0,3000 1000").unwrap();
        exec.execute_text(&mut doc, "M 2 500,0,0").unwrap();
        let loft_rep = exec.execute_text(&mut doc, "LOFT 1 2").unwrap();
        let loft_id = loft_rep.added_ids[0];
        if let BimElement::NurbsSurface { surface, .. } = doc.elements.get(&loft_id).unwrap() {
            let p_east = eval_nurbs_surface(surface, 0.0, 1.0);
            let p_west = eval_nurbs_surface(surface, 0.5, 1.0);
            let top_center_x = 0.5 * (p_east.x + p_west.x);
            assert!(
                (top_center_x - 500.0).abs() < 1e-4,
                "expected top rim centered at X=500, got {top_center_x}"
            );
        } else {
            panic!("expected lofted NurbsSurface");
        }

        // Deleting or undoing a profile prunes CurveRegistry so implicit `LOFT` never lofts ghost curves
        let mut ghost_doc = Document::new("LoftPruneGhost");
        let exec2 = RhinoCommandExecutor::new();
        exec2
            .execute_text(&mut ghost_doc, "CIRCLE 0,0,0 2000")
            .unwrap();
        exec2
            .execute_text(&mut ghost_doc, "CIRCLE 0,0,3000 1500")
            .unwrap();
        exec2.execute_text(&mut ghost_doc, "DEL 2").unwrap();
        assert!(exec2.recorded_curve(2).is_none());
        assert!(exec2.execute_text(&mut ghost_doc, "LOFT").is_err());
        assert!(exec2.execute_text(&mut ghost_doc, "LOFT 1 2").is_err());

        exec2
            .execute_text(&mut ghost_doc, "CIRCLE 0,0,3000 1500")
            .unwrap();
        exec2.execute_text(&mut ghost_doc, "UNDO").unwrap();
        assert!(exec2.execute_text(&mut ghost_doc, "LOFT").is_err());
        exec2.execute_text(&mut ghost_doc, "REDO").unwrap();
        assert!(exec2.execute_text(&mut ghost_doc, "LOFT").is_ok());

        // 2. C18: 3-section rational LOFT (`r = 3000, 1000, 3000`) hits `r = 1000` waist at `v = 0.5`
        let mut waist_doc = Document::new("LoftRationalWaist");
        let exec3 = RhinoCommandExecutor::new();
        exec3
            .execute_text(
                &mut waist_doc,
                "CIRCLE 0,0,0 3000; CIRCLE 0,0,2000 1000; CIRCLE 0,0,4000 3000; LOFT 1 2 3",
            )
            .unwrap();
        if let BimElement::NurbsSurface { surface, .. } = waist_doc.elements.get(&4).unwrap() {
            let waist_pt = eval_nurbs_surface(surface, 0.0, 0.5);
            let waist_r = (waist_pt.x * waist_pt.x + waist_pt.y * waist_pt.y).sqrt();
            assert!((waist_r - 1000.0).abs() < 1e-4, "got waist_r={waist_r}");
        } else {
            panic!("expected 3-section lofted NurbsSurface");
        }

        // 3. C20: `ARC 0,0 1000 start=30 sweep=90` constructs a 90-deg delta (30 -> 120 deg),
        // and explicit `extrude=0` on ARC / INTERPCRV is rejected instead of silently building 300 mm!
        let mut arc_doc = Document::new("ArcSweepAndZeroExtrude");
        let exec4 = RhinoCommandExecutor::new();
        exec4
            .execute_text(&mut arc_doc, "ARC 0,0 1000 start=30 sweep=90")
            .unwrap();
        let crv = exec4.recorded_curve(1).unwrap();
        let p_start = eval_nurbs_curve(&crv, 0.0);
        let p_end = eval_nurbs_curve(&crv, 1.0);
        let ang_start = p_start.y.atan2(p_start.x).to_degrees();
        let ang_end = p_end.y.atan2(p_end.x).to_degrees();
        assert!((ang_start - 30.0).abs() < 1e-5, "got start={ang_start}");
        assert!((ang_end - 120.0).abs() < 1e-5, "got end={ang_end}");

        assert!(exec4
            .execute_text(&mut arc_doc, "INTERPCRV 0,0 1000,0 2000,500 extrude=0")
            .is_err());
        assert!(exec4
            .execute_text(&mut arc_doc, "ARC 0,0 1000 0 90 extrude=0")
            .is_err());
        assert!(exec4
            .execute_text(&mut arc_doc, "ARC 0,0 2000 0 720")
            .is_err());
    }
}
