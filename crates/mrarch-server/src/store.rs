//! Authoritative Teamwork project store, exclusive wall + hosted-opening lock
//! grouping, disjoint concurrent `send` rebase engine, and Windows-safe atomic persistence.

use crate::protocol::{
    ChangeLogEntry, JoinResponse, ProjectSummary, PublishProjectResponse, ReceiveResponse,
    ReleaseRequest, ReleaseResponse, ReserveRequest, ReserveResponse, SendRequest, SendResponse,
    TeamworkError,
};
use mrarch_core::{BimElement, Document, ElementId, Op, StoryId};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_FILE_NONCE: AtomicU64 = AtomicU64::new(1);

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Thread-safe, Windows-safe atomic file replacement (`write -> sync_all -> rename` with
/// Windows existing-destination fallback).
pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nonce = TMP_FILE_NONCE.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("teamwork");
    let tmp_path = parent.join(format!(".{fname}.tmp-{}-{nonce}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            if let Err(retry_err) = fs::rename(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(retry_err);
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }
    Ok(())
}

fn validate_project_slug(id: &str) -> Result<String, TeamworkError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err(TeamworkError::BadRequest(
            "project_id must be 1..=96 characters".into(),
        ));
    }
    if trimmed.starts_with('.')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(TeamworkError::BadRequest(format!(
            "invalid project_id '{trimmed}' (use ASCII alphanumeric, '-', or '_')"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_user(user: &str) -> Result<String, TeamworkError> {
    let trimmed = user.trim();
    if trimmed.is_empty() {
        return Err(TeamworkError::BadRequest(
            "user name must not be empty".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Expands requested `element_ids` so every host `Wall` and all of its hosted `Opening`s
/// always lock and unlock as an indivisible BIM group.
fn expand_wall_opening_group(
    doc: &Document,
    requested_ids: &[ElementId],
    require_exists: bool,
) -> Result<BTreeSet<ElementId>, TeamworkError> {
    let mut expanded = BTreeSet::new();

    for &id in requested_ids {
        let Some(el) = doc.elements.get(&id) else {
            if require_exists {
                return Err(TeamworkError::ElementNotFound(id));
            }
            continue;
        };
        expanded.insert(id);
        match el {
            BimElement::Wall { .. } => {
                for (&oid, oel) in &doc.elements {
                    if matches!(
                        oel,
                        BimElement::Opening { host_wall_id, .. } if *host_wall_id == id
                    ) {
                        expanded.insert(oid);
                    }
                }
            }
            BimElement::Opening { host_wall_id, .. } => {
                let wid = *host_wall_id;
                if doc.elements.contains_key(&wid) {
                    expanded.insert(wid);
                }
                for (&oid, oel) in &doc.elements {
                    if matches!(
                        oel,
                        BimElement::Opening { host_wall_id: hw, .. } if *hw == wid
                    ) {
                        expanded.insert(oid);
                    }
                }
            }
            _ => {}
        }
    }

    Ok(expanded)
}

fn flatten_ops(ops: &[Op], out: &mut Vec<Op>) {
    for op in ops {
        match op {
            Op::Batch { ops: inner } => flatten_ops(inner, out),
            other => out.push(other.clone()),
        }
    }
}

fn rewrite_element_id(el: &mut BimElement, new_id: ElementId) {
    match el {
        BimElement::Wall { id, .. }
        | BimElement::Opening { id, .. }
        | BimElement::Slab { id, .. }
        | BimElement::Column { id, .. }
        | BimElement::Roof { id, .. }
        | BimElement::Stair { id, .. }
        | BimElement::Room { id, .. }
        | BimElement::NurbsSurface { id, .. } => *id = new_id,
        BimElement::DirectSolid { id, mesh, .. } => {
            *id = new_id;
            mesh.element_id = new_id;
        }
    }
}

struct ProjectState {
    project_id: String,
    dir: PathBuf,
    doc: Document,
    reservations: BTreeMap<ElementId, String>,
    changelog: Vec<ChangeLogEntry>,
    active_users: BTreeSet<String>,
}

impl ProjectState {
    fn snapshot_path(&self) -> PathBuf {
        self.dir.join("snapshot.mrarch.json")
    }

    fn reservations_path(&self) -> PathBuf {
        self.dir.join("reservations.json")
    }

    fn changelog_path(&self) -> PathBuf {
        self.dir.join("changelog.jsonl")
    }

    fn persist_snapshot_and_reservations(&mut self) -> Result<(), TeamworkError> {
        fs::create_dir_all(&self.dir)?;
        self.doc.teamwork_project_id = Some(self.project_id.clone());
        self.doc.reservations = self.reservations.clone();
        self.doc.writer_nonce = self.doc.writer_nonce.wrapping_add(1);

        let res_bytes = serde_json::to_vec_pretty(&self.reservations)?;
        write_atomic_bytes(&self.reservations_path(), &res_bytes)?;

        let doc_bytes = serde_json::to_vec_pretty(&self.doc)?;
        write_atomic_bytes(&self.snapshot_path(), &doc_bytes)?;
        Ok(())
    }

    fn append_changelog_disk(&self, entry: &ChangeLogEntry) -> Result<(), TeamworkError> {
        fs::create_dir_all(&self.dir)?;
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.changelog_path())?;
        file.write_all(&line)?;
        file.sync_data()?;
        Ok(())
    }

    fn load_from_project_dir(
        project_id: String,
        dir: PathBuf,
    ) -> Result<Option<Self>, TeamworkError> {
        let snap_path = dir.join("snapshot.mrarch.json");
        if !snap_path.is_file() {
            return Ok(None);
        }
        let mut doc = Document::load(&snap_path)?;
        let res_path = dir.join("reservations.json");
        let mut reservations: BTreeMap<ElementId, String> = if res_path.is_file() {
            let bytes = fs::read(&res_path)?;
            serde_json::from_slice(&bytes)?
        } else {
            doc.reservations.clone()
        };
        // Prune reservations pointing to non-existent elements
        reservations.retain(|eid, _| doc.elements.contains_key(eid));
        doc.reservations = reservations.clone();
        doc.teamwork_project_id = Some(project_id.clone());

        let mut changelog = Vec::new();
        let mut active_users: BTreeSet<String> = reservations.values().cloned().collect();
        let log_path = dir.join("changelog.jsonl");
        if log_path.is_file() {
            let f = fs::File::open(&log_path)?;
            let reader = BufReader::new(f);
            for line_res in reader.lines() {
                let line = line_res?;
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let entry: ChangeLogEntry = serde_json::from_str(trimmed)?;
                active_users.insert(entry.user.clone());
                changelog.push(entry);
            }
        }

        Ok(Some(Self {
            project_id,
            dir,
            doc,
            reservations,
            changelog,
            active_users,
        }))
    }

    fn summary(&self) -> ProjectSummary {
        ProjectSummary {
            project_id: self.project_id.clone(),
            project_name: self.doc.metadata.project_name.clone(),
            author: self.doc.metadata.author.clone(),
            revision: self.doc.revision,
            element_count: self.doc.elements.len(),
            active_reservations: self.reservations.len(),
        }
    }

    fn handle_join(&mut self, user_raw: &str) -> Result<JoinResponse, TeamworkError> {
        let user = validate_user(user_raw)?;
        self.active_users.insert(user);
        self.doc.reservations = self.reservations.clone();
        self.doc.teamwork_project_id = Some(self.project_id.clone());
        Ok(JoinResponse {
            project_id: self.project_id.clone(),
            revision: self.doc.revision,
            document: self.doc.clone(),
            reservations: self.reservations.clone(),
            active_users: self.active_users.iter().cloned().collect(),
        })
    }

    fn handle_reserve(&mut self, req: ReserveRequest) -> Result<ReserveResponse, TeamworkError> {
        let user = validate_user(&req.user)?;
        if req.element_ids.is_empty() {
            return Err(TeamworkError::BadRequest(
                "element_ids must not be empty for reserve".into(),
            ));
        }

        let expanded = expand_wall_opening_group(&self.doc, &req.element_ids, true)?;
        let mut conflicts = BTreeMap::new();
        for &eid in &expanded {
            if let Some(owner) = self.reservations.get(&eid) {
                if owner != &user {
                    conflicts.insert(eid, owner.clone());
                }
            }
        }

        if !conflicts.is_empty() {
            return Err(TeamworkError::ReservationConflict {
                message: format!(
                    "Cannot reserve elements {:?}: already reserved by another teammate",
                    conflicts.keys().collect::<Vec<_>>()
                ),
                conflicts,
            });
        }

        self.active_users.insert(user.clone());
        let reserved_ids: Vec<ElementId> = expanded.into_iter().collect();
        for &eid in &reserved_ids {
            self.reservations.insert(eid, user.clone());
        }
        self.persist_snapshot_and_reservations()?;

        Ok(ReserveResponse {
            project_id: self.project_id.clone(),
            user,
            reserved_ids,
            reservations: self.reservations.clone(),
        })
    }

    fn handle_release(&mut self, req: ReleaseRequest) -> Result<ReleaseResponse, TeamworkError> {
        let user = validate_user(&req.user)?;
        let mut released_ids = Vec::new();

        if req.element_ids.is_empty() {
            let owned: Vec<ElementId> = self
                .reservations
                .iter()
                .filter_map(|(&eid, owner)| (owner == &user).then_some(eid))
                .collect();
            for eid in owned {
                self.reservations.remove(&eid);
                released_ids.push(eid);
            }
        } else {
            let expanded = expand_wall_opening_group(&self.doc, &req.element_ids, false)?;
            let mut conflicts = BTreeMap::new();
            for &eid in &expanded {
                if let Some(owner) = self.reservations.get(&eid) {
                    if owner != &user {
                        conflicts.insert(eid, owner.clone());
                    }
                }
            }
            if !conflicts.is_empty() {
                return Err(TeamworkError::UnauthorizedReservation {
                    message: format!("User '{user}' cannot release reservations owned by others"),
                    unreserved_ids: Vec::new(),
                    conflicts,
                });
            }
            for eid in expanded {
                if self.reservations.get(&eid).is_some_and(|o| o == &user) {
                    self.reservations.remove(&eid);
                    released_ids.push(eid);
                }
            }
        }

        if !released_ids.is_empty() {
            self.persist_snapshot_and_reservations()?;
        }

        Ok(ReleaseResponse {
            project_id: self.project_id.clone(),
            user,
            released_ids,
            reservations: self.reservations.clone(),
        })
    }

    fn handle_send(&mut self, req: SendRequest) -> Result<SendResponse, TeamworkError> {
        let user = validate_user(&req.user)?;
        let current_rev = self.doc.revision;
        if req.base_revision > current_rev {
            return Err(TeamworkError::BadRequest(format!(
                "base_revision ({}) cannot exceed server revision ({current_rev})",
                req.base_revision
            )));
        }

        let mut leaf_ops = Vec::new();
        flatten_ops(&req.ops, &mut leaf_ops);
        if leaf_ops.is_empty() {
            return Err(TeamworkError::BadRequest(
                "send ops must not be empty".into(),
            ));
        }

        // Gather all IDs added, modified, or removed by teammates since `req.base_revision`
        let mut intervening_added = BTreeSet::new();
        let mut intervening_mutated_or_removed = BTreeSet::new();
        let mut intervening_stories = BTreeSet::new();

        for entry in &self.changelog {
            if entry.revision > req.base_revision {
                for &aid in &entry.delta_report.added_ids {
                    intervening_added.insert(aid);
                }
                for &mid in &entry.delta_report.modified_ids {
                    intervening_mutated_or_removed.insert(mid);
                }
                for &rid in &entry.delta_report.removed_ids {
                    intervening_mutated_or_removed.insert(rid);
                }
                for op in &entry.ops {
                    if let Op::AddStory { story } = op {
                        intervening_stories.insert(story.id);
                    }
                }
            }
        }

        let mut probe_doc = self.doc.clone();
        let mut id_remap: BTreeMap<ElementId, ElementId> = BTreeMap::new();
        let mut story_remap: BTreeMap<StoryId, StoryId> = BTreeMap::new();
        let mut batch_created_ids: BTreeSet<ElementId> = BTreeSet::new();
        let mut rebased_ops: Vec<Op> = Vec::with_capacity(leaf_ops.len());

        let mut unreserved_ids = Vec::new();
        let mut auth_conflicts = BTreeMap::new();

        let check_owned = |eid: ElementId,
                           reservations: &BTreeMap<ElementId, String>,
                           unreserved: &mut Vec<ElementId>,
                           conflicts: &mut BTreeMap<ElementId, String>| {
            match reservations.get(&eid) {
                Some(owner) if owner == &user => {}
                Some(other) => {
                    conflicts.insert(eid, other.clone());
                }
                None => {
                    if !unreserved.contains(&eid) {
                        unreserved.push(eid);
                    }
                }
            }
        };

        for op in leaf_ops {
            match op {
                Op::AddStory { mut story } => {
                    if intervening_stories.contains(&story.id)
                        && probe_doc
                            .stories
                            .get(&story.id)
                            .is_some_and(|existing| existing.name != story.name)
                    {
                        let old_sid = story.id;
                        let new_sid = probe_doc.alloc_story_id();
                        story.id = new_sid;
                        story_remap.insert(old_sid, new_sid);
                    }
                    probe_doc.apply_op(Op::AddStory {
                        story: story.clone(),
                    })?;
                    rebased_ops.push(Op::AddStory { story });
                }

                Op::AddElement { mut element } => {
                    // Remap story_id if rebased in this batch
                    if !story_remap.is_empty() {
                        match &mut element {
                            BimElement::Wall { story_id, .. }
                            | BimElement::Slab { story_id, .. }
                            | BimElement::Column { story_id, .. }
                            | BimElement::Roof { story_id, .. }
                            | BimElement::Stair { story_id, .. }
                            | BimElement::Room { story_id, .. }
                            | BimElement::DirectSolid { story_id, .. }
                            | BimElement::NurbsSurface { story_id, .. } => {
                                if let Some(&mapped_st) = story_remap.get(story_id) {
                                    *story_id = mapped_st;
                                }
                            }
                            BimElement::Opening { .. } => {}
                        }
                    }

                    // Remap or validate `host_wall_id` for newly added Openings
                    if let BimElement::Opening { host_wall_id, .. } = &mut element {
                        if let Some(&mapped_wall) = id_remap.get(host_wall_id) {
                            *host_wall_id = mapped_wall;
                        } else if !batch_created_ids.contains(host_wall_id) {
                            // Adding an opening onto an existing wall punches that wall ->
                            // sender must own the reservation on the host wall!
                            if !probe_doc.elements.contains_key(host_wall_id)
                                && intervening_mutated_or_removed.contains(host_wall_id)
                            {
                                return Err(TeamworkError::RebaseConflict(format!(
                                    "Host wall #{} was deleted in a newer revision",
                                    *host_wall_id
                                )));
                            }
                            check_owned(
                                *host_wall_id,
                                &self.reservations,
                                &mut unreserved_ids,
                                &mut auth_conflicts,
                            );
                        }
                    }

                    let orig_id = element.id();
                    if probe_doc.elements.contains_key(&orig_id) {
                        if req.base_revision < current_rev && intervening_added.contains(&orig_id) {
                            // Disjoint concurrent allocation collision -> rebase to fresh ElementId!
                            let new_id = probe_doc.alloc_element_id();
                            rewrite_element_id(&mut element, new_id);
                            id_remap.insert(orig_id, new_id);
                        } else if !batch_created_ids.contains(&orig_id) {
                            // Overwriting an already-existing element requires reservation & clean rebase
                            if intervening_mutated_or_removed.contains(&orig_id) {
                                return Err(TeamworkError::RebaseConflict(format!(
                                    "Element #{orig_id} was modified or deleted since base_revision {}",
                                    req.base_revision
                                )));
                            }
                            check_owned(
                                orig_id,
                                &self.reservations,
                                &mut unreserved_ids,
                                &mut auth_conflicts,
                            );
                        }
                    }

                    let final_id = element.id();
                    batch_created_ids.insert(final_id);
                    probe_doc.apply_op(Op::AddElement {
                        element: element.clone(),
                    })?;
                    rebased_ops.push(Op::AddElement { element });
                }

                Op::UpdateElement { mut element } => {
                    let orig_id = element.id();
                    if let Some(&mapped) = id_remap.get(&orig_id) {
                        rewrite_element_id(&mut element, mapped);
                    }
                    if let BimElement::Opening { host_wall_id, .. } = &mut element {
                        if let Some(&mapped_wall) = id_remap.get(host_wall_id) {
                            *host_wall_id = mapped_wall;
                        }
                    }

                    let target_id = element.id();
                    if !batch_created_ids.contains(&target_id) {
                        if intervening_mutated_or_removed.contains(&target_id) {
                            return Err(TeamworkError::RebaseConflict(format!(
                                "Element #{target_id} was modified or deleted since base_revision {}",
                                req.base_revision
                            )));
                        }
                        check_owned(
                            target_id,
                            &self.reservations,
                            &mut unreserved_ids,
                            &mut auth_conflicts,
                        );
                    }

                    probe_doc.apply_op(Op::UpdateElement {
                        element: element.clone(),
                    })?;
                    rebased_ops.push(Op::UpdateElement { element });
                }

                Op::RemoveElement { id: orig_id } => {
                    let target_id = id_remap.get(&orig_id).copied().unwrap_or(orig_id);
                    if !batch_created_ids.contains(&target_id) {
                        if intervening_mutated_or_removed.contains(&target_id) {
                            return Err(TeamworkError::RebaseConflict(format!(
                                "Element #{target_id} was modified or deleted since base_revision {}",
                                req.base_revision
                            )));
                        }
                        check_owned(
                            target_id,
                            &self.reservations,
                            &mut unreserved_ids,
                            &mut auth_conflicts,
                        );
                        // Ensure any openings hosted on a removed wall are not locked by another user
                        for (&oid, oel) in &probe_doc.elements {
                            if matches!(
                                oel,
                                BimElement::Opening { host_wall_id, .. } if *host_wall_id == target_id
                            ) && !batch_created_ids.contains(&oid)
                            {
                                if let Some(owner) = self.reservations.get(&oid) {
                                    if owner != &user {
                                        auth_conflicts.insert(oid, owner.clone());
                                    }
                                }
                            }
                        }
                    }

                    probe_doc.apply_op(Op::RemoveElement { id: target_id })?;
                    rebased_ops.push(Op::RemoveElement { id: target_id });
                }

                Op::SetSectionPlane { section } => {
                    probe_doc.apply_op(Op::SetSectionPlane { section })?;
                    rebased_ops.push(Op::SetSectionPlane { section });
                }

                Op::SetSelection { ids } => {
                    let mapped_ids: Vec<ElementId> = ids
                        .into_iter()
                        .map(|id| id_remap.get(&id).copied().unwrap_or(id))
                        .collect();
                    probe_doc.apply_op(Op::SetSelection {
                        ids: mapped_ids.clone(),
                    })?;
                    rebased_ops.push(Op::SetSelection { ids: mapped_ids });
                }

                Op::Batch { .. } => unreachable!("flattened above"),
            }
        }

        if !unreserved_ids.is_empty() || !auth_conflicts.is_empty() {
            return Err(TeamworkError::UnauthorizedReservation {
                message: format!(
                    "User '{user}' does not hold reservations on mutated/deleted elements (unreserved: {unreserved_ids:?}, conflicts: {auth_conflicts:?})"
                ),
                unreserved_ids,
                conflicts: auth_conflicts,
            });
        }

        // Apply all rebased ops as a single atomic transaction on a clean clone so `revision` increments by +1
        let mut committed_doc = self.doc.clone();
        let batch_op = if rebased_ops.len() == 1 {
            rebased_ops[0].clone()
        } else {
            Op::Batch {
                ops: rebased_ops.clone(),
            }
        };
        let delta_report = committed_doc.apply_op(batch_op)?;
        let rebased = req.base_revision < current_rev;

        // Clean up reservations for removed elements & maintain wall/opening group lock invariant
        let mut next_reservations = self.reservations.clone();
        for rid in &delta_report.removed_ids {
            next_reservations.remove(rid);
        }
        if req.release_after_send {
            next_reservations.retain(|_, owner| owner != &user);
        } else {
            for &aid in &delta_report.added_ids {
                if let Some(BimElement::Opening { host_wall_id, .. }) =
                    committed_doc.elements.get(&aid)
                {
                    if next_reservations
                        .get(host_wall_id)
                        .is_some_and(|o| o == &user)
                    {
                        next_reservations.insert(aid, user.clone());
                    }
                }
            }
        }

        let entry = ChangeLogEntry {
            revision: committed_doc.revision,
            base_revision: req.base_revision,
            rebased,
            user: user.clone(),
            timestamp_unix_ms: now_unix_ms(),
            ops: rebased_ops,
            delta_report: delta_report.clone(),
        };

        // Persist changelog first, then commit in-memory + atomic snapshot & reservations
        self.append_changelog_disk(&entry)?;
        self.active_users.insert(user);
        self.reservations = next_reservations;
        self.doc = committed_doc;
        self.changelog.push(entry);
        self.persist_snapshot_and_reservations()?;

        Ok(SendResponse {
            project_id: self.project_id.clone(),
            revision: self.doc.revision,
            base_revision: req.base_revision,
            rebased,
            delta_report,
            reservations: self.reservations.clone(),
        })
    }

    fn handle_receive(&self, since_rev: u64) -> ReceiveResponse {
        let changes: Vec<ChangeLogEntry> = self
            .changelog
            .iter()
            .filter(|c| c.revision > since_rev)
            .cloned()
            .collect();
        ReceiveResponse {
            project_id: self.project_id.clone(),
            revision: self.doc.revision,
            changes,
            reservations: self.reservations.clone(),
        }
    }

    fn snapshot(&self) -> Document {
        let mut snap = self.doc.clone();
        snap.reservations = self.reservations.clone();
        snap.teamwork_project_id = Some(self.project_id.clone());
        snap
    }
}

/// Multi-project thread-safe Teamwork repository backed by `<data_dir>/<project_id>/`.
pub struct TeamworkStore {
    data_dir: PathBuf,
    projects: RwLock<BTreeMap<String, Mutex<ProjectState>>>,
    next_seq: AtomicU64,
}

impl TeamworkStore {
    pub fn open(data_dir: impl Into<PathBuf>) -> Result<Self, TeamworkError> {
        let data_dir = data_dir.into();
        fs::create_dir_all(&data_dir)?;

        let mut map = BTreeMap::new();
        let mut max_seq = 0u64;

        for entry_res in fs::read_dir(&data_dir)? {
            let entry = entry_res?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(dir_name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(ToString::to_string)
            else {
                continue;
            };
            if dir_name.starts_with('.') {
                continue;
            }
            if let Some(num_str) = dir_name.strip_prefix("proj-") {
                if let Ok(n) = num_str.parse::<u64>() {
                    max_seq = max_seq.max(n);
                }
            }
            if let Some(proj) = ProjectState::load_from_project_dir(dir_name.clone(), path)? {
                map.insert(dir_name, Mutex::new(proj));
            }
        }

        Ok(Self {
            data_dir,
            projects: RwLock::new(map),
            next_seq: AtomicU64::new(max_seq + 1),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn project_count(&self) -> usize {
        self.projects
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn publish_project(
        &self,
        requested_id: Option<String>,
        mut doc: Document,
    ) -> Result<PublishProjectResponse, TeamworkError> {
        let mut projects = self.projects.write().unwrap_or_else(|e| e.into_inner());
        let project_id = match requested_id {
            Some(raw) if !raw.trim().is_empty() => {
                let slug = validate_project_slug(&raw)?;
                if projects.contains_key(&slug) {
                    return Err(TeamworkError::BadRequest(format!(
                        "project_id '{slug}' already exists"
                    )));
                }
                slug
            }
            _ => loop {
                let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
                let candidate = format!("proj-{seq}");
                if !projects.contains_key(&candidate) {
                    break candidate;
                }
            },
        };

        let dir = self.data_dir.join(&project_id);
        let mut reservations = doc.reservations.clone();
        reservations.retain(|eid, _| doc.elements.contains_key(eid));
        doc.reservations = reservations.clone();
        doc.teamwork_project_id = Some(project_id.clone());

        let mut state = ProjectState {
            project_id: project_id.clone(),
            dir,
            doc,
            reservations,
            changelog: Vec::new(),
            active_users: BTreeSet::new(),
        };
        // Create empty changelog.jsonl alongside snapshot.mrarch.json and reservations.json
        state.persist_snapshot_and_reservations()?;
        write_atomic_bytes(&state.changelog_path(), b"")?;

        let resp = PublishProjectResponse {
            project_id: project_id.clone(),
            project_name: state.doc.metadata.project_name.clone(),
            revision: state.doc.revision,
        };
        projects.insert(project_id, Mutex::new(state));
        Ok(resp)
    }

    pub fn list_projects(&self) -> Vec<ProjectSummary> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        projects
            .values()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).summary())
            .collect()
    }

    pub fn join(&self, project_id: &str, user: &str) -> Result<JoinResponse, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_join(user)
    }

    pub fn reserve(
        &self,
        project_id: &str,
        req: ReserveRequest,
    ) -> Result<ReserveResponse, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_reserve(req)
    }

    pub fn release(
        &self,
        project_id: &str,
        req: ReleaseRequest,
    ) -> Result<ReleaseResponse, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_release(req)
    }

    pub fn send(&self, project_id: &str, req: SendRequest) -> Result<SendResponse, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_send(req)
    }

    pub fn receive(
        &self,
        project_id: &str,
        since_rev: u64,
    ) -> Result<ReceiveResponse, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state.handle_receive(since_rev))
    }

    pub fn snapshot(&self, project_id: &str) -> Result<Document, TeamworkError> {
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(project_id)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state.snapshot())
    }
}
