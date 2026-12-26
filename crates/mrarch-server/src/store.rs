//! Authoritative Teamwork project store, exclusive wall + hosted-opening lock
//! grouping, disjoint concurrent `send` rebase engine, and crash-safe atomic persistence.

use crate::protocol::{
    ChangeLogEntry, JoinResponse, ProjectSummary, PublishProjectResponse, ReceiveResponse,
    ReleaseRequest, ReleaseResponse, ReserveRequest, ReserveResponse, SendRequest, SendResponse,
    TeamworkError,
};
use mrarch_core::{BimElement, CoreError, Document, ElementId, Op, Story, StoryId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_FILE_NONCE: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultPoint {
    AtomicWrite,
    AtomicSync,
    AtomicReplace,
    ChangelogWrite,
    ChangelogSync,
    CommitReplace,
}

#[cfg(test)]
std::thread_local! {
    static INJECTED_FAULT: std::cell::Cell<Option<FaultPoint>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_injected_fault(fp: Option<FaultPoint>) {
    INJECTED_FAULT.with(|c| c.set(fp));
}

#[cfg(test)]
fn check_fault(fp: FaultPoint) -> std::io::Result<()> {
    let hit = INJECTED_FAULT.with(|c| {
        if c.get() == Some(fp) {
            c.set(None);
            true
        } else {
            false
        }
    });
    if hit {
        Err(std::io::Error::other(format!("injected fault at {fp:?}")))
    } else {
        Ok(())
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn create_exclusive_sibling_temp(path: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("teamwork");
    let pid = std::process::id();
    for _ in 0..1024 {
        let nonce = TMP_FILE_NONCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{fname}.tmp-{pid}-{nonce}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "exhausted unique temp file attempts",
    ))
}

/// Thread-safe, cross-platform atomic file replacement:
/// creates a unique exclusively-owned sibling temp file, writes & `sync_all`s,
/// and performs a single atomic `fs::rename` without EVER unlinking an existing destination.
pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_bytes_impl(path, bytes, false)
}

fn write_atomic_bytes_impl(
    path: &Path,
    bytes: &[u8],
    #[allow(unused_variables)] is_commit_pointer: bool,
) -> std::io::Result<()> {
    let (tmp_path, mut file) = create_exclusive_sibling_temp(path)?;

    let write_and_sync = (|| -> std::io::Result<()> {
        #[cfg(test)]
        check_fault(FaultPoint::AtomicWrite)?;
        file.write_all(bytes)?;
        #[cfg(test)]
        check_fault(FaultPoint::AtomicSync)?;
        file.sync_all()?;
        Ok(())
    })();

    drop(file);

    if let Err(err) = write_and_sync {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(test)]
    {
        let fault = if is_commit_pointer {
            check_fault(FaultPoint::CommitReplace)
        } else {
            Ok(())
        }
        .and_then(|()| check_fault(FaultPoint::AtomicReplace));
        if let Err(err) = fault {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn canonical_project_key(id: &str) -> String {
    id.trim().to_ascii_lowercase()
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
    if is_windows_reserved_device_name(trimmed) {
        return Err(TeamworkError::BadRequest(format!(
            "invalid project_id '{trimmed}': reserved device name"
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

/// Ensures every `(Wall, hosted Openings)` group in `doc` is either completely unreserved
/// or wholly owned by a single architect.
fn normalize_wall_opening_reservations(
    doc: &Document,
    reservations: &mut BTreeMap<ElementId, String>,
) -> Result<(), TeamworkError> {
    reservations.retain(|eid, _| doc.elements.contains_key(eid));
    let wall_ids: Vec<ElementId> = doc
        .elements
        .iter()
        .filter_map(|(&id, el)| matches!(el, BimElement::Wall { .. }).then_some(id))
        .collect();

    for wid in wall_ids {
        let mut group = vec![wid];
        for (&oid, oel) in &doc.elements {
            if matches!(oel, BimElement::Opening { host_wall_id, .. } if *host_wall_id == wid) {
                group.push(oid);
            }
        }
        let mut distinct_owners: BTreeSet<String> = BTreeSet::new();
        let mut conflicts = BTreeMap::new();
        for &gid in &group {
            if let Some(owner) = reservations.get(&gid) {
                distinct_owners.insert(owner.clone());
                conflicts.insert(gid, owner.clone());
            }
        }
        if distinct_owners.len() > 1 {
            return Err(TeamworkError::UnauthorizedReservation {
                message: format!("Conflicting reservation owners across wall #{wid} group"),
                unreserved_ids: Vec::new(),
                conflicts,
            });
        }
        if let Some(owner) = distinct_owners.into_iter().next() {
            for gid in group {
                reservations.insert(gid, owner.clone());
            }
        }
    }

    Ok(())
}

/// Validates complete element ID integrity, story references, and host-wall graph invariants.
fn validate_document_graph(doc: &Document) -> Result<(), TeamworkError> {
    for (&key_id, el) in &doc.elements {
        if el.id() != key_id {
            return Err(TeamworkError::Core(CoreError::InvalidGeometry(format!(
                "element map key #{key_id} mismatches payload id #{}",
                el.id()
            ))));
        }
        match el {
            BimElement::Opening {
                id, host_wall_id, ..
            } => {
                if *host_wall_id == *id
                    || !matches!(
                        doc.elements.get(host_wall_id),
                        Some(BimElement::Wall { .. })
                    )
                {
                    return Err(TeamworkError::Core(CoreError::InvalidHostWall(
                        *host_wall_id,
                    )));
                }
            }
            BimElement::DirectSolid {
                id, story_id, mesh, ..
            } => {
                if !doc.stories.contains_key(story_id) {
                    return Err(TeamworkError::Core(CoreError::StoryNotFound(*story_id)));
                }
                if mesh.element_id != *id {
                    return Err(TeamworkError::Core(CoreError::InvalidGeometry(format!(
                        "DirectSolid #{id} mesh.element_id #{} mismatch",
                        mesh.element_id
                    ))));
                }
            }
            BimElement::Wall { story_id, .. }
            | BimElement::Slab { story_id, .. }
            | BimElement::Column { story_id, .. }
            | BimElement::Roof { story_id, .. }
            | BimElement::Stair { story_id, .. }
            | BimElement::Room { story_id, .. }
            | BimElement::NurbsSurface { story_id, .. } => {
                if !doc.stories.contains_key(story_id) {
                    return Err(TeamworkError::Core(CoreError::StoryNotFound(*story_id)));
                }
            }
        }
    }
    Ok(())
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

fn normalize_element_internal_ids(el: &mut BimElement) {
    if let BimElement::DirectSolid { id, mesh, .. } = el {
        mesh.element_id = *id;
    }
}

fn rewrite_element_story_id(el: &mut BimElement, story_remap: &BTreeMap<StoryId, StoryId>) {
    if story_remap.is_empty() {
        return;
    }
    match el {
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

fn stories_equivalent(a: &Story, b: &Story) -> bool {
    a.id == b.id
        && a.name == b.name
        && a.elevation_mm.is_finite()
        && b.elevation_mm.is_finite()
        && a.height_mm.is_finite()
        && b.height_mm.is_finite()
        && (a.elevation_mm - b.elevation_mm).abs() <= 1e-9
        && (a.height_mm - b.height_mm).abs() <= 1e-9
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CommitPointer {
    generation: u64,
    revision: u64,
    snapshot_file: String,
    reservations_file: String,
}

struct ProjectState {
    project_id: String,
    dir: PathBuf,
    generation: u64,
    doc: Document,
    reservations: BTreeMap<ElementId, String>,
    changelog: Vec<ChangeLogEntry>,
    active_users: BTreeSet<String>,
}

impl ProjectState {
    fn snapshot_path(dir: &Path) -> PathBuf {
        dir.join("snapshot.mrarch.json")
    }

    fn reservations_path(dir: &Path) -> PathBuf {
        dir.join("reservations.json")
    }

    fn changelog_path(dir: &Path) -> PathBuf {
        dir.join("changelog.jsonl")
    }

    fn commit_pointer_path(dir: &Path) -> PathBuf {
        dir.join(".teamwork-commit.json")
    }

    fn gen_snapshot_name(gen_num: u64) -> String {
        format!(".gen-{gen_num}.snapshot.json")
    }

    fn gen_reservations_name(gen_num: u64) -> String {
        format!(".gen-{gen_num}.reservations.json")
    }

    /// Stages `(next_doc, next_reservations)` and optional `changelog_entry`, commits
    /// via a single atomic replacement of `.teamwork-commit.json`, and materializes
    /// `snapshot.mrarch.json` and `reservations.json` without ever leaving split-brain state.
    fn commit_durable_state(
        dir: &Path,
        project_id: &str,
        prev_generation: u64,
        mut next_doc: Document,
        next_reservations: &BTreeMap<ElementId, String>,
        changelog_entry: Option<&ChangeLogEntry>,
    ) -> Result<(u64, Document), TeamworkError> {
        let next_gen = prev_generation + 1;
        next_doc.teamwork_project_id = Some(project_id.to_string());
        next_doc.reservations = next_reservations.clone();
        next_doc.writer_nonce = next_doc.writer_nonce.wrapping_add(1);

        let snap_bytes = serde_json::to_vec_pretty(&next_doc)?;
        let res_bytes = serde_json::to_vec_pretty(next_reservations)?;

        let gen_snap_name = Self::gen_snapshot_name(next_gen);
        let gen_res_name = Self::gen_reservations_name(next_gen);
        let gen_snap_path = dir.join(&gen_snap_name);
        let gen_res_path = dir.join(&gen_res_name);

        if let Err(err) = write_atomic_bytes(&gen_snap_path, &snap_bytes) {
            let _ = fs::remove_file(&gen_snap_path);
            return Err(TeamworkError::Io(err));
        }
        if let Err(err) = write_atomic_bytes(&gen_res_path, &res_bytes) {
            let _ = fs::remove_file(&gen_snap_path);
            let _ = fs::remove_file(&gen_res_path);
            return Err(TeamworkError::Io(err));
        }

        let log_path = Self::changelog_path(dir);
        let prev_log_len = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        if let Some(entry) = changelog_entry {
            if let Err(err) = Self::append_changelog_file(&log_path, prev_log_len, entry) {
                let _ = fs::remove_file(&gen_snap_path);
                let _ = fs::remove_file(&gen_res_path);
                return Err(err);
            }
        } else if !log_path.exists() {
            if let Err(err) = write_atomic_bytes(&log_path, b"") {
                let _ = fs::remove_file(&gen_snap_path);
                let _ = fs::remove_file(&gen_res_path);
                return Err(TeamworkError::Io(err));
            }
        }

        let pointer = CommitPointer {
            generation: next_gen,
            revision: next_doc.revision,
            snapshot_file: gen_snap_name,
            reservations_file: gen_res_name,
        };
        let pointer_bytes = serde_json::to_vec(&pointer)?;
        if let Err(err) =
            write_atomic_bytes_impl(&Self::commit_pointer_path(dir), &pointer_bytes, true)
        {
            if changelog_entry.is_some() {
                if let Ok(f) = OpenOptions::new().write(true).open(&log_path) {
                    let _ = f.set_len(prev_log_len);
                    let _ = f.sync_data();
                }
            }
            let _ = fs::remove_file(&gen_snap_path);
            let _ = fs::remove_file(&gen_res_path);
            return Err(TeamworkError::Io(err));
        }

        // Single durable commit point succeeded! Materialize canonical views and retire old generations.
        let _ = write_atomic_bytes(&Self::reservations_path(dir), &res_bytes);
        let _ = write_atomic_bytes(&Self::snapshot_path(dir), &snap_bytes);
        if prev_generation > 0 {
            let _ = fs::remove_file(dir.join(Self::gen_snapshot_name(prev_generation)));
            let _ = fs::remove_file(dir.join(Self::gen_reservations_name(prev_generation)));
        }

        Ok((next_gen, next_doc))
    }

    fn append_changelog_file(
        log_path: &Path,
        prev_len: u64,
        entry: &ChangeLogEntry,
    ) -> Result<(), TeamworkError> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)?;

        let res = (|| -> std::io::Result<()> {
            #[cfg(test)]
            check_fault(FaultPoint::ChangelogWrite)?;
            file.write_all(&line)?;
            #[cfg(test)]
            check_fault(FaultPoint::ChangelogSync)?;
            file.sync_data()?;
            Ok(())
        })();

        if let Err(err) = res {
            // Drop the append-only handle first: on Windows, SetEndOfFile fails with
            // ERROR_ACCESS_DENIED on FILE_APPEND_DATA handles without FILE_WRITE_DATA.
            drop(file);
            if let Ok(trunc_file) = OpenOptions::new().write(true).open(log_path) {
                let _ = trunc_file.set_len(prev_len);
                let _ = trunc_file.sync_data();
            }
            return Err(TeamworkError::Io(err));
        }
        Ok(())
    }

    fn read_and_recover_changelog(
        log_path: &Path,
    ) -> Result<(Vec<ChangeLogEntry>, bool), TeamworkError> {
        if !log_path.is_file() {
            return Ok((Vec::new(), false));
        }
        let raw = fs::read(log_path)?;
        let mut entries = Vec::new();
        let mut truncated_tail = false;
        let mut offset = 0usize;

        while offset < raw.len() {
            match raw[offset..].iter().position(|&b| b == b'\n') {
                Some(rel_nl) => {
                    let end = offset + rel_nl + 1;
                    let line_bytes = &raw[offset..offset + rel_nl];
                    let line_str = std::str::from_utf8(line_bytes).map_err(|e| {
                        TeamworkError::Protocol(format!("corrupted UTF-8 in changelog.jsonl: {e}"))
                    })?;
                    let trimmed = line_str.trim();
                    if !trimmed.is_empty() {
                        let entry: ChangeLogEntry = serde_json::from_str(trimmed).map_err(|e| {
                            TeamworkError::Protocol(format!(
                                "corrupted changelog entry at byte {offset}: {e}"
                            ))
                        })?;
                        entries.push(entry);
                    }
                    offset = end;
                }
                None => {
                    // Trailing bytes without newline terminator at EOF
                    let tail_bytes = &raw[offset..];
                    let tail_ok = std::str::from_utf8(tail_bytes)
                        .ok()
                        .map(str::trim)
                        .and_then(|t| {
                            if t.is_empty() {
                                None
                            } else {
                                serde_json::from_str::<ChangeLogEntry>(t).ok()
                            }
                        });
                    if let Some(valid_entry) = tail_ok {
                        entries.push(valid_entry);
                        // Normalize missing trailing newline on disk
                        if let Ok(mut f) = OpenOptions::new().append(true).open(log_path) {
                            let _ = f.write_all(b"\n");
                            let _ = f.sync_data();
                        }
                    } else {
                        // Incomplete tail write -> truncate cleanly back to last complete newline
                        let f = OpenOptions::new().write(true).open(log_path)?;
                        f.set_len(offset as u64)?;
                        f.sync_data()?;
                        truncated_tail = true;
                    }
                    break;
                }
            }
        }

        // Reject interior gaps, duplicates, or out-of-order revisions
        for pair in entries.windows(2) {
            if pair[1].revision != pair[0].revision + 1 {
                return Err(TeamworkError::Protocol(format!(
                    "inconsistent changelog history: revision {} followed by {}",
                    pair[0].revision, pair[1].revision
                )));
            }
        }

        Ok((entries, truncated_tail))
    }

    fn load_from_project_dir(
        project_id: String,
        dir: PathBuf,
    ) -> Result<Option<Self>, TeamworkError> {
        let snap_path = Self::snapshot_path(&dir);
        let res_path = Self::reservations_path(&dir);
        let ptr_path = Self::commit_pointer_path(&dir);

        let mut generation = 0u64;
        let mut committed_rev: Option<u64> = None;
        let (mut doc, mut reservations) = if ptr_path.is_file() {
            let ptr_bytes = fs::read(&ptr_path)?;
            let ptr: CommitPointer = serde_json::from_slice(&ptr_bytes).map_err(|e| {
                TeamworkError::Protocol(format!(
                    "corrupted commit pointer in {}: {e}",
                    dir.display()
                ))
            })?;
            generation = ptr.generation;
            committed_rev = Some(ptr.revision);
            let gen_snap = dir.join(&ptr.snapshot_file);
            let chosen_snap = if gen_snap.is_file() {
                gen_snap
            } else if snap_path.is_file() {
                snap_path.clone()
            } else {
                return Err(TeamworkError::Protocol(format!(
                    "missing committed snapshot '{}' in {}",
                    ptr.snapshot_file,
                    dir.display()
                )));
            };
            let loaded_doc = Document::load(&chosen_snap)?;
            let gen_res = dir.join(&ptr.reservations_file);
            let loaded_res: BTreeMap<ElementId, String> = if gen_res.is_file() {
                serde_json::from_slice(&fs::read(&gen_res)?)?
            } else if res_path.is_file() {
                serde_json::from_slice(&fs::read(&res_path)?)?
            } else {
                loaded_doc.reservations.clone()
            };
            (loaded_doc, loaded_res)
        } else {
            if !snap_path.is_file() {
                return Ok(None);
            }
            let loaded_doc = Document::load(&snap_path)?;
            let loaded_res: BTreeMap<ElementId, String> = if res_path.is_file() {
                serde_json::from_slice(&fs::read(&res_path)?)?
            } else {
                loaded_doc.reservations.clone()
            };
            (loaded_doc, loaded_res)
        };

        let log_path = Self::changelog_path(&dir);
        let (mut changelog, mut truncated_tail) = Self::read_and_recover_changelog(&log_path)?;

        // When `.teamwork-commit.json` exists, it is the authoritative commit boundary:
        // prune any uncommitted staged WAL entries past `ptr.revision`.
        if let Some(max_rev) = committed_rev {
            if changelog.iter().any(|e| e.revision > max_rev) {
                changelog.retain(|e| e.revision <= max_rev);
                let mut rewritten = Vec::new();
                for entry in &changelog {
                    let mut line = serde_json::to_vec(entry)?;
                    line.push(b'\n');
                    rewritten.extend_from_slice(&line);
                }
                write_atomic_bytes(&log_path, &rewritten)?;
                truncated_tail = true;
            }
        }

        if let Some(first) = changelog.first() {
            let last = changelog.last().unwrap();
            if first.revision > doc.revision + 1 {
                return Err(TeamworkError::Protocol(format!(
                    "changelog gap: snapshot is at revision {} while first log entry is {}",
                    doc.revision, first.revision
                )));
            }
            if last.revision < doc.revision {
                return Err(TeamworkError::Protocol(format!(
                    "changelog behind snapshot: log ends at revision {} while snapshot is at {}",
                    last.revision, doc.revision
                )));
            }
        }

        let mut replayed_any = false;
        let mut active_users: BTreeSet<String> = reservations.values().cloned().collect();
        for entry in &changelog {
            active_users.insert(entry.user.clone());
            if entry.revision > doc.revision {
                if entry.revision != doc.revision + 1 {
                    return Err(TeamworkError::Protocol(format!(
                        "non-contiguous replay revision {} after {}",
                        entry.revision, doc.revision
                    )));
                }
                if entry.ops.is_empty() {
                    return Err(TeamworkError::Protocol(format!(
                        "empty ops in changelog revision {}",
                        entry.revision
                    )));
                }
                let op = if entry.ops.len() == 1 {
                    entry.ops[0].clone()
                } else {
                    Op::Batch {
                        ops: entry.ops.clone(),
                    }
                };
                doc.apply_op(op)?;
                validate_document_graph(&doc)?;
                reservations.retain(|eid, _| doc.elements.contains_key(eid));
                normalize_wall_opening_reservations(&doc, &mut reservations)?;
                replayed_any = true;
            }
        }

        reservations.retain(|eid, _| doc.elements.contains_key(eid));
        normalize_wall_opening_reservations(&doc, &mut reservations)?;
        validate_document_graph(&doc)?;
        doc.reservations = reservations.clone();
        doc.teamwork_project_id = Some(project_id.clone());

        if replayed_any || truncated_tail || !snap_path.is_file() || !res_path.is_file() {
            let (new_gen, synced_doc) = Self::commit_durable_state(
                &dir,
                &project_id,
                generation,
                doc,
                &reservations,
                None,
            )?;
            generation = new_gen;
            doc = synced_doc;
        }

        Ok(Some(Self {
            project_id,
            dir,
            generation,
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

        let reserved_ids: Vec<ElementId> = expanded.into_iter().collect();
        let mut next_reservations = self.reservations.clone();
        for &eid in &reserved_ids {
            next_reservations.insert(eid, user.clone());
        }

        // Persist durably from cloned state BEFORE mutating live maps in memory.
        let (next_gen, committed_doc) = Self::commit_durable_state(
            &self.dir,
            &self.project_id,
            self.generation,
            self.doc.clone(),
            &next_reservations,
            None,
        )?;

        self.generation = next_gen;
        self.doc = committed_doc;
        self.reservations = next_reservations;
        self.active_users.insert(user.clone());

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
        let mut next_reservations = self.reservations.clone();

        if req.element_ids.is_empty() {
            let owned: Vec<ElementId> = next_reservations
                .iter()
                .filter_map(|(&eid, owner)| (owner == &user).then_some(eid))
                .collect();
            for eid in owned {
                next_reservations.remove(&eid);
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
                if next_reservations.get(&eid).is_some_and(|o| o == &user) {
                    next_reservations.remove(&eid);
                    released_ids.push(eid);
                }
            }
        }

        if !released_ids.is_empty() {
            let (next_gen, committed_doc) = Self::commit_durable_state(
                &self.dir,
                &self.project_id,
                self.generation,
                self.doc.clone(),
                &next_reservations,
                None,
            )?;
            self.generation = next_gen;
            self.doc = committed_doc;
            self.reservations = next_reservations;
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

        // 1. Gather all IDs added, modified, or removed by teammates since `req.base_revision`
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

        // 2. Pre-pass: validate incoming creations, reserve all incoming IDs alongside server IDs,
        // and allocate a one-to-one `id_remap` & `story_remap` outside both occupied sets.
        let mut incoming_add_ids = BTreeSet::new();
        let mut incoming_story_ids = BTreeSet::new();
        for op in &leaf_ops {
            match op {
                Op::AddElement { element } => {
                    let orig_id = element.id();
                    if !incoming_add_ids.insert(orig_id) {
                        return Err(TeamworkError::BadRequest(format!(
                            "duplicate creation of element #{orig_id} in send batch"
                        )));
                    }
                    if self.doc.elements.contains_key(&orig_id)
                        && !(req.base_revision < current_rev
                            && intervening_added.contains(&orig_id))
                    {
                        return Err(TeamworkError::BadRequest(format!(
                            "cannot create element #{orig_id}: element already exists (use UpdateElement)"
                        )));
                    }
                }
                Op::AddStory { story } => {
                    incoming_story_ids.insert(story.id);
                }
                _ => {}
            }
        }

        let mut server_occupied_elements: BTreeSet<ElementId> =
            self.doc.elements.keys().copied().collect();
        server_occupied_elements.extend(intervening_added.iter().copied());
        server_occupied_elements.extend(intervening_mutated_or_removed.iter().copied());

        let mut reserved_element_pool = server_occupied_elements.clone();
        reserved_element_pool.extend(incoming_add_ids.iter().copied());

        let mut id_remap: BTreeMap<ElementId, ElementId> = BTreeMap::new();
        let mut next_el_alloc = self.doc.next_element_id.max(1);
        for &orig_id in &incoming_add_ids {
            if server_occupied_elements.contains(&orig_id) {
                while reserved_element_pool.contains(&next_el_alloc) {
                    next_el_alloc = next_el_alloc.checked_add(1).ok_or_else(|| {
                        TeamworkError::BadRequest("ElementId allocation overflow".into())
                    })?;
                }
                reserved_element_pool.insert(next_el_alloc);
                id_remap.insert(orig_id, next_el_alloc);
                next_el_alloc = next_el_alloc.saturating_add(1);
            }
        }

        let mut reserved_story_pool: BTreeSet<StoryId> = self.doc.stories.keys().copied().collect();
        reserved_story_pool.extend(intervening_stories.iter().copied());
        reserved_story_pool.extend(incoming_story_ids.iter().copied());

        let mut story_remap: BTreeMap<StoryId, StoryId> = BTreeMap::new();
        let mut next_story_alloc = self.doc.next_story_id.max(1);
        for op in &leaf_ops {
            if let Op::AddStory { story } = op {
                if story_remap.contains_key(&story.id) {
                    continue;
                }
                if req.base_revision < current_rev && intervening_stories.contains(&story.id) {
                    let is_same = self
                        .doc
                        .stories
                        .get(&story.id)
                        .is_some_and(|existing| stories_equivalent(existing, story));
                    if !is_same {
                        while reserved_story_pool.contains(&next_story_alloc) {
                            next_story_alloc =
                                next_story_alloc.checked_add(1).ok_or_else(|| {
                                    TeamworkError::BadRequest("StoryId allocation overflow".into())
                                })?;
                        }
                        reserved_story_pool.insert(next_story_alloc);
                        story_remap.insert(story.id, next_story_alloc);
                        next_story_alloc = next_story_alloc.saturating_add(1);
                    }
                }
            }
        }

        // 3. Apply remaps consistently across all ops, check reservations on both old and
        // proposed wall/opening groups, and probe transaction validity.
        let mut probe_doc = self.doc.clone();
        let mut batch_created_orig_ids: BTreeSet<ElementId> = BTreeSet::new();
        let mut batch_created_final_ids: BTreeSet<ElementId> = BTreeSet::new();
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

        let check_existing_group_owned = |seed_id: ElementId,
                                          base_doc: &Document,
                                          reservations: &BTreeMap<ElementId, String>,
                                          unreserved: &mut Vec<ElementId>,
                                          conflicts: &mut BTreeMap<ElementId, String>|
         -> Result<(), TeamworkError> {
            if base_doc.elements.contains_key(&seed_id) {
                let group = expand_wall_opening_group(base_doc, &[seed_id], false)?;
                for gid in group {
                    check_owned(gid, reservations, unreserved, conflicts);
                }
            } else {
                check_owned(seed_id, reservations, unreserved, conflicts);
            }
            Ok(())
        };

        for op in leaf_ops {
            match op {
                Op::AddStory { mut story } => {
                    if let Some(&mapped_sid) = story_remap.get(&story.id) {
                        story.id = mapped_sid;
                    }
                    probe_doc.apply_op(Op::AddStory {
                        story: story.clone(),
                    })?;
                    rebased_ops.push(Op::AddStory { story });
                }

                Op::AddElement { mut element } => {
                    let orig_id = element.id();
                    if let Some(&mapped_id) = id_remap.get(&orig_id) {
                        rewrite_element_id(&mut element, mapped_id);
                    }
                    normalize_element_internal_ids(&mut element);
                    rewrite_element_story_id(&mut element, &story_remap);

                    if let BimElement::Opening { host_wall_id, .. } = &mut element {
                        let orig_host = *host_wall_id;
                        if incoming_add_ids.contains(&orig_host) {
                            if let Some(&mapped_wall) = id_remap.get(&orig_host) {
                                *host_wall_id = mapped_wall;
                            }
                        } else {
                            if batch_created_final_ids.contains(&orig_host) {
                                return Err(TeamworkError::Core(CoreError::InvalidHostWall(
                                    orig_host,
                                )));
                            }
                            if !probe_doc.elements.contains_key(&orig_host)
                                && intervening_mutated_or_removed.contains(&orig_host)
                            {
                                return Err(TeamworkError::RebaseConflict(format!(
                                    "Host wall #{orig_host} was deleted in a newer revision"
                                )));
                            }
                            if self.doc.elements.contains_key(&orig_host) {
                                check_existing_group_owned(
                                    orig_host,
                                    &self.doc,
                                    &self.reservations,
                                    &mut unreserved_ids,
                                    &mut auth_conflicts,
                                )?;
                            }
                        }
                    }

                    let final_id = element.id();
                    batch_created_orig_ids.insert(orig_id);
                    batch_created_final_ids.insert(final_id);
                    probe_doc.apply_op(Op::AddElement {
                        element: element.clone(),
                    })?;
                    rebased_ops.push(Op::AddElement { element });
                }

                Op::UpdateElement { mut element } => {
                    let orig_id = element.id();
                    let created_in_batch = batch_created_orig_ids.contains(&orig_id);
                    if created_in_batch {
                        if let Some(&mapped_id) = id_remap.get(&orig_id) {
                            rewrite_element_id(&mut element, mapped_id);
                        }
                    } else if batch_created_final_ids.contains(&orig_id) {
                        return Err(TeamworkError::ElementNotFound(orig_id));
                    }
                    normalize_element_internal_ids(&mut element);
                    rewrite_element_story_id(&mut element, &story_remap);

                    let mut host_created_in_batch = false;
                    if let BimElement::Opening { host_wall_id, .. } = &mut element {
                        let orig_host = *host_wall_id;
                        if incoming_add_ids.contains(&orig_host) {
                            host_created_in_batch = true;
                            if let Some(&mapped_wall) = id_remap.get(&orig_host) {
                                *host_wall_id = mapped_wall;
                            }
                        } else if batch_created_final_ids.contains(&orig_host) {
                            return Err(TeamworkError::Core(CoreError::InvalidHostWall(orig_host)));
                        }
                    }

                    let target_id = element.id();
                    if !created_in_batch {
                        if intervening_mutated_or_removed.contains(&target_id)
                            || intervening_added.contains(&target_id)
                        {
                            return Err(TeamworkError::RebaseConflict(format!(
                                "Element #{target_id} was modified or deleted since base_revision {}",
                                req.base_revision
                            )));
                        }
                        if !probe_doc.elements.contains_key(&target_id) {
                            return Err(TeamworkError::ElementNotFound(target_id));
                        }
                        // Validate ownership of target AND its existing host-wall group
                        check_existing_group_owned(
                            target_id,
                            &self.doc,
                            &self.reservations,
                            &mut unreserved_ids,
                            &mut auth_conflicts,
                        )?;
                    }

                    // If updating/rehosting an Opening, ALSO validate ownership of the proposed host wall group!
                    if let BimElement::Opening {
                        host_wall_id: new_host_id,
                        ..
                    } = &element
                    {
                        if !host_created_in_batch {
                            if !probe_doc.elements.contains_key(new_host_id)
                                && intervening_mutated_or_removed.contains(new_host_id)
                            {
                                return Err(TeamworkError::RebaseConflict(format!(
                                    "Host wall #{new_host_id} was deleted in a newer revision"
                                )));
                            }
                            if self.doc.elements.contains_key(new_host_id) {
                                check_existing_group_owned(
                                    *new_host_id,
                                    &self.doc,
                                    &self.reservations,
                                    &mut unreserved_ids,
                                    &mut auth_conflicts,
                                )?;
                            }
                        }
                    }

                    probe_doc.apply_op(Op::UpdateElement {
                        element: element.clone(),
                    })?;
                    rebased_ops.push(Op::UpdateElement { element });
                }

                Op::RemoveElement { id: orig_id } => {
                    let created_in_batch = batch_created_orig_ids.contains(&orig_id);
                    let target_id = if created_in_batch {
                        id_remap.get(&orig_id).copied().unwrap_or(orig_id)
                    } else if batch_created_final_ids.contains(&orig_id) {
                        return Err(TeamworkError::ElementNotFound(orig_id));
                    } else {
                        orig_id
                    };
                    if !created_in_batch {
                        if intervening_mutated_or_removed.contains(&target_id)
                            || intervening_added.contains(&target_id)
                        {
                            return Err(TeamworkError::RebaseConflict(format!(
                                "Element #{target_id} was modified or deleted since base_revision {}",
                                req.base_revision
                            )));
                        }
                        if !probe_doc.elements.contains_key(&target_id) {
                            return Err(TeamworkError::ElementNotFound(target_id));
                        }
                        check_existing_group_owned(
                            target_id,
                            &self.doc,
                            &self.reservations,
                            &mut unreserved_ids,
                            &mut auth_conflicts,
                        )?;
                        // Also check any openings hosted on `target_id` in `probe_doc`
                        for (&oid, oel) in &probe_doc.elements {
                            if matches!(
                                oel,
                                BimElement::Opening { host_wall_id, .. } if *host_wall_id == target_id
                            ) && !batch_created_final_ids.contains(&oid)
                            {
                                check_owned(
                                    oid,
                                    &self.reservations,
                                    &mut unreserved_ids,
                                    &mut auth_conflicts,
                                );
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

        // 4. Apply all rebased ops as a single atomic transaction on a clean clone and validate final host graph.
        let mut staged_doc = self.doc.clone();
        let batch_op = if rebased_ops.len() == 1 {
            rebased_ops[0].clone()
        } else {
            Op::Batch {
                ops: rebased_ops.clone(),
            }
        };
        let delta_report = staged_doc.apply_op(batch_op)?;
        validate_document_graph(&staged_doc)?;
        let rebased = req.base_revision < current_rev;

        // 5. Rebuild reservations preserving indivisible wall + hosted-opening groups.
        let mut next_reservations = self.reservations.clone();
        for rid in &delta_report.removed_ids {
            next_reservations.remove(rid);
        }
        next_reservations.retain(|eid, _| staged_doc.elements.contains_key(eid));
        if req.release_after_send {
            next_reservations.retain(|_, owner| owner != &user);
        }
        normalize_wall_opening_reservations(&staged_doc, &mut next_reservations)?;

        let entry = ChangeLogEntry {
            revision: staged_doc.revision,
            base_revision: req.base_revision,
            rebased,
            user: user.clone(),
            timestamp_unix_ms: now_unix_ms(),
            ops: rebased_ops,
            delta_report: delta_report.clone(),
        };

        // 6. Persist durably with a single commit point BEFORE mutating `self.*` in memory.
        let (next_gen, committed_doc) = Self::commit_durable_state(
            &self.dir,
            &self.project_id,
            self.generation,
            staged_doc,
            &next_reservations,
            Some(&entry),
        )?;

        self.generation = next_gen;
        self.active_users.insert(user);
        self.reservations = next_reservations;
        self.doc = committed_doc;
        self.changelog.push(entry);

        Ok(SendResponse {
            project_id: self.project_id.clone(),
            revision: self.doc.revision,
            base_revision: req.base_revision,
            rebased,
            delta_report,
            reservations: self.reservations.clone(),
            id_remap,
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
    /// Keyed by canonical ASCII-lowercased project key to prevent case-insensitive FS collisions.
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
            let canonical_key = canonical_project_key(&dir_name);
            if let Some(num_str) = canonical_key.strip_prefix("proj-") {
                if let Ok(n) = num_str.parse::<u64>() {
                    max_seq = max_seq.max(n);
                }
            }
            if let Some(proj) = ProjectState::load_from_project_dir(dir_name.clone(), path)? {
                if map.contains_key(&canonical_key) {
                    return Err(TeamworkError::BadRequest(format!(
                        "case-colliding project directories for '{dir_name}'"
                    )));
                }
                map.insert(canonical_key, Mutex::new(proj));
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

    fn has_case_insensitive_disk_collision(&self, canonical_key: &str) -> std::io::Result<bool> {
        for entry_res in fs::read_dir(&self.data_dir)? {
            let entry = entry_res?;
            if let Some(name) = entry.file_name().to_str() {
                if canonical_project_key(name) == canonical_key {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn publish_project(
        &self,
        requested_id: Option<String>,
        mut doc: Document,
    ) -> Result<PublishProjectResponse, TeamworkError> {
        validate_document_graph(&doc)?;
        fs::create_dir_all(&self.data_dir)?;
        let mut projects = self.projects.write().unwrap_or_else(|e| e.into_inner());

        let (project_id, canonical_key, dir) = match requested_id {
            Some(raw) if !raw.trim().is_empty() => {
                let slug = validate_project_slug(&raw)?;
                let key = canonical_project_key(&slug);
                if projects.contains_key(&key) || self.has_case_insensitive_disk_collision(&key)? {
                    return Err(TeamworkError::BadRequest(format!(
                        "project_id '{slug}' already exists"
                    )));
                }
                let target_dir = self.data_dir.join(&slug);
                match fs::create_dir(&target_dir) {
                    Ok(()) => (slug, key, target_dir),
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                        return Err(TeamworkError::BadRequest(format!(
                            "project_id '{slug}' already exists"
                        )));
                    }
                    Err(err) => return Err(TeamworkError::Io(err)),
                }
            }
            _ => loop {
                let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
                let candidate = format!("proj-{seq}");
                let key = canonical_project_key(&candidate);
                if projects.contains_key(&key) || self.has_case_insensitive_disk_collision(&key)? {
                    continue;
                }
                let target_dir = self.data_dir.join(&candidate);
                match fs::create_dir(&target_dir) {
                    Ok(()) => break (candidate, key, target_dir),
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => return Err(TeamworkError::Io(err)),
                }
            },
        };

        let mut reservations = doc.reservations.clone();
        reservations.retain(|eid, _| doc.elements.contains_key(eid));
        if let Err(err) = normalize_wall_opening_reservations(&doc, &mut reservations) {
            let _ = fs::remove_dir_all(&dir);
            return Err(err);
        }
        doc.reservations = reservations.clone();
        doc.teamwork_project_id = Some(project_id.clone());

        let (generation, committed_doc) = match ProjectState::commit_durable_state(
            &dir,
            &project_id,
            0,
            doc,
            &reservations,
            None,
        ) {
            Ok(res) => res,
            Err(err) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(err);
            }
        };

        let state = ProjectState {
            project_id: project_id.clone(),
            dir,
            generation,
            doc: committed_doc,
            reservations,
            changelog: Vec::new(),
            active_users: BTreeSet::new(),
        };

        let resp = PublishProjectResponse {
            project_id: project_id.clone(),
            project_name: state.doc.metadata.project_name.clone(),
            revision: state.doc.revision,
        };
        projects.insert(canonical_key, Mutex::new(state));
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
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_join(user)
    }

    pub fn reserve(
        &self,
        project_id: &str,
        req: ReserveRequest,
    ) -> Result<ReserveResponse, TeamworkError> {
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_reserve(req)
    }

    pub fn release(
        &self,
        project_id: &str,
        req: ReleaseRequest,
    ) -> Result<ReleaseResponse, TeamworkError> {
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_release(req)
    }

    pub fn send(&self, project_id: &str, req: SendRequest) -> Result<SendResponse, TeamworkError> {
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let mut state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        state.handle_send(req)
    }

    pub fn receive(
        &self,
        project_id: &str,
        since_rev: u64,
    ) -> Result<ReceiveResponse, TeamworkError> {
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state.handle_receive(since_rev))
    }

    pub fn snapshot(&self, project_id: &str) -> Result<Document, TeamworkError> {
        let key = canonical_project_key(project_id);
        let projects = self.projects.read().unwrap_or_else(|e| e.into_inner());
        let mutex = projects
            .get(&key)
            .ok_or_else(|| TeamworkError::ProjectNotFound(project_id.to_string()))?;
        let state = mutex.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state.snapshot())
    }
}
