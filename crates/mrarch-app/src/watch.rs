//! Live `.mrarch.json` file-watch poller with single-handle content-digest change detection,
//! paired `(writer_nonce, content_digest)` self-save suppression, selection reconciliation,
//! and dirty-edit conflict guard.

use mrarch_core::{Document, ElementId};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Upper bound on bytes hashed per poll (16 MiB) to protect UI latency on malformed giant files.
/// For files larger than this bound, both head (8 MiB) and tail (8 MiB) plus total byte length
/// are hashed so same-mtime tail edits are still detected.
const MAX_DIGEST_BYTES: usize = 16 * 1024 * 1024;
const HALF_DIGEST_BYTES: usize = MAX_DIGEST_BYTES / 2;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug)]
pub enum WatchEvent {
    NoChange,
    /// Clean external update detected while local state is not dirty.
    Reloaded(Box<Document>),
    /// External file changed while local buffer has unsaved edits — NEVER silently overwrite!
    ConflictDetected {
        external_doc: Box<Document>,
    },
    /// Non-fatal parse/read error (e.g. external writer mid-flush on non-atomic write).
    /// Observed fingerprints are NOT latched on error so the next poll retries automatically.
    Error(String),
}

/// Atomic single-handle snapshot of a watched file.
#[derive(Debug, Clone)]
pub struct FileSnapshot {
    pub mtime: Option<SystemTime>,
    pub len: u64,
    pub digest: u64,
}

#[derive(Debug, Clone)]
pub struct FileWatcher {
    path: PathBuf,
    poll_interval: Duration,
    last_poll: Option<Instant>,
    last_mtime: Option<SystemTime>,
    last_len: u64,
    last_digest: Option<u64>,
    last_self_nonce: u64,
    last_self_digest: Option<u64>,
}

impl FileWatcher {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_interval(path, Duration::from_millis(250))
    }

    pub fn with_interval(path: impl Into<PathBuf>, poll_interval: Duration) -> Self {
        let path = path.into();
        let (last_mtime, last_len, last_digest) = probe_file(&path).unwrap_or((None, 0, None));
        Self {
            path,
            poll_interval,
            last_poll: None,
            last_mtime,
            last_len,
            last_digest,
            last_self_nonce: 0,
            last_self_digest: None,
        }
    }

    /// Creates a watcher initialized directly from an already-loaded `FileSnapshot` so there is
    /// zero TOCTOU window between loading a document and establishing the watch baseline.
    pub fn from_snapshot(path: impl Into<PathBuf>, snapshot: FileSnapshot) -> Self {
        Self {
            path: path.into(),
            poll_interval: Duration::from_millis(250),
            last_poll: None,
            last_mtime: snapshot.mtime,
            last_len: snapshot.len,
            last_digest: Some(snapshot.digest),
            last_self_nonce: 0,
            last_self_digest: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the last successfully loaded/accepted content digest.
    pub fn last_digest(&self) -> Option<u64> {
        self.last_digest
    }

    /// Records our own `Document::save_atomic` nonce and refreshes the file fingerprint.
    /// Prefer `record_self_save_bytes` when the exact serialized bytes are available.
    pub fn record_self_save(&mut self, writer_nonce: u64) {
        self.last_self_nonce = writer_nonce;
        if let Ok((mtime, len, digest)) = probe_file(&self.path) {
            self.last_mtime = mtime;
            self.last_len = len;
            self.last_digest = digest;
            self.last_self_digest = digest;
        }
        self.last_poll = Some(Instant::now());
    }

    /// Records our own `Document::save_atomic` write using the EXACT serialized bytes we wrote.
    ///
    /// If another process replaced the file immediately after our rename, we intentionally do NOT
    /// adopt the new file's digest/mtime, so the next poll immediately detects the external write.
    pub fn record_self_save_bytes(&mut self, writer_nonce: u64, written_bytes: &[u8]) {
        let written_digest = hash_bytes(written_bytes);
        let written_len = written_bytes.len() as u64;
        self.last_self_nonce = writer_nonce;
        self.last_self_digest = Some(written_digest);
        self.last_len = written_len;
        self.last_digest = Some(written_digest);
        self.last_mtime = match probe_file(&self.path) {
            Ok((mtime, len, Some(disk_digest)))
                if disk_digest == written_digest && len == written_len =>
            {
                mtime
            }
            _ => None,
        };
        self.last_poll = Some(Instant::now());
    }

    /// Polls if `poll_interval` has elapsed since the previous check.
    pub fn poll_if_due(&mut self, local_dirty: bool) -> WatchEvent {
        let now = Instant::now();
        if let Some(prev) = self.last_poll {
            if now.duration_since(prev) < self.poll_interval {
                return WatchEvent::NoChange;
            }
        }
        self.poll_now(local_dirty)
    }

    /// Immediately probes `mtime` + file length + content digest from a single open file handle.
    ///
    /// - Detects same-mtime, same-length rewrites via content digest.
    /// - Suppresses self-saves ONLY when BOTH `writer_nonce` AND exact `content_digest` match
    ///   our own save (never silently drops external saves on colliding `+1` sequential nonces).
    /// - Latches `(last_mtime, last_len, last_digest)` ONLY AFTER `Document` loads cleanly, so
    ///   transient mid-write read/parse errors retry automatically on the next poll.
    pub fn poll_now(&mut self, local_dirty: bool) -> WatchEvent {
        self.last_poll = Some(Instant::now());

        let (mut file, snapshot, buffered_bytes) = match read_handle_snapshot(&self.path) {
            Ok(data) => data,
            Err(e) => return WatchEvent::Error(e),
        };

        let mtime_changed = snapshot.mtime != self.last_mtime;
        let len_changed = snapshot.len != self.last_len;
        let digest_changed = Some(snapshot.digest) != self.last_digest;

        if !mtime_changed && !len_changed && !digest_changed {
            return WatchEvent::NoChange;
        }

        // Deserialize from the EXACT same file handle / byte buffer we just hashed.
        let loaded: Document = match buffered_bytes {
            Some(bytes) => match serde_json::from_slice(&bytes) {
                Ok(doc) => doc,
                Err(e) => return WatchEvent::Error(format!("Watch reload failed: {e}")),
            },
            None => {
                if let Err(e) = file.seek(SeekFrom::Start(0)) {
                    return WatchEvent::Error(format!("Watch seek failed: {e}"));
                }
                match serde_json::from_reader(&mut file) {
                    Ok(doc) => doc,
                    Err(e) => return WatchEvent::Error(format!("Watch reload failed: {e}")),
                }
            }
        };

        // Latch observed fingerprint ONLY after Document loaded cleanly!
        self.last_mtime = snapshot.mtime;
        self.last_len = snapshot.len;
        self.last_digest = Some(snapshot.digest);

        // Suppress self-saves ONLY when BOTH writer_nonce AND exact content digest match our save.
        if self.last_self_nonce != 0
            && loaded.writer_nonce == self.last_self_nonce
            && Some(snapshot.digest) == self.last_self_digest
        {
            return WatchEvent::NoChange;
        }

        if local_dirty {
            WatchEvent::ConflictDetected {
                external_doc: Box::new(loaded),
            }
        } else {
            WatchEvent::Reloaded(Box::new(loaded))
        }
    }
}

/// Atomically loads a `Document` and its matching `FileSnapshot` from a single open file handle.
pub fn load_document_with_snapshot(path: &Path) -> Result<(Document, FileSnapshot), String> {
    let (mut file, snapshot, buffered_bytes) = read_handle_snapshot(path)?;
    let doc: Document = match buffered_bytes {
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?
        }
        None => {
            file.seek(SeekFrom::Start(0))
                .map_err(|e| format!("seek {}: {e}", path.display()))?;
            serde_json::from_reader(&mut file)
                .map_err(|e| format!("parse {}: {e}", path.display()))?
        }
    };
    Ok((doc, snapshot))
}

/// Preserves valid element IDs across an external reload while dropping deleted IDs.
pub fn reconcile_selection(prev_selection: &[ElementId], reloaded: &Document) -> Vec<ElementId> {
    prev_selection
        .iter()
        .copied()
        .filter(|id| reloaded.elements.contains_key(id))
        .collect()
}

/// Computes `(mtime, len, 64-bit content digest)` for `path` using a single open file handle.
pub fn probe_file(path: &Path) -> Result<(Option<SystemTime>, u64, Option<u64>), String> {
    let (_, snap, _) = read_handle_snapshot(path)?;
    Ok((snap.mtime, snap.len, Some(snap.digest)))
}

/// Deterministic 64-bit FNV-1a digest over `path` (hashing full file up to `MAX_DIGEST_BYTES`,
/// or head + tail + total length for files exceeding `MAX_DIGEST_BYTES`).
pub fn compute_bounded_digest(path: &Path) -> Result<u64, String> {
    let (_, snap, _) = read_handle_snapshot(path)?;
    Ok(snap.digest)
}

/// Deterministic 64-bit FNV-1a digest over an in-memory byte slice.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    hash_update(&mut hash, bytes);
    hash
}

fn hash_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn read_handle_snapshot(path: &Path) -> Result<(File, FileSnapshot, Option<Vec<u8>>), String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("metadata {}: {e}", path.display()))?;
    let mtime = meta.modified().ok();
    let len = meta.len();

    if len <= MAX_DIGEST_BYTES as u64 {
        let mut bytes = Vec::with_capacity(len as usize);
        file.read_to_end(&mut bytes)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let actual_len = bytes.len() as u64;
        let digest = hash_bytes(&bytes);
        Ok((
            file,
            FileSnapshot {
                mtime,
                len: actual_len,
                digest,
            },
            Some(bytes),
        ))
    } else {
        // Large file (> 16 MiB): hash head (8 MiB) + tail (8 MiB) + total byte length
        // so both prefix and tail edits are caught within bounded O(16 MiB) I/O.
        let mut hash = FNV_OFFSET_BASIS;
        hash_update(&mut hash, &len.to_le_bytes());
        hash_stream_chunk(&mut file, HALF_DIGEST_BYTES, &mut hash, path)?;
        let tail_start = len.saturating_sub(HALF_DIGEST_BYTES as u64);
        file.seek(SeekFrom::Start(tail_start))
            .map_err(|e| format!("seek {}: {e}", path.display()))?;
        hash_stream_chunk(&mut file, HALF_DIGEST_BYTES, &mut hash, path)?;
        Ok((
            file,
            FileSnapshot {
                mtime,
                len,
                digest: hash,
            },
            None,
        ))
    }
}

fn hash_stream_chunk(
    file: &mut File,
    max_bytes: usize,
    hash: &mut u64,
    path: &Path,
) -> Result<(), String> {
    let mut remaining = max_bytes;
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let to_read = buf.len().min(remaining);
        let n = file
            .read(&mut buf[..to_read])
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hash_update(hash, &buf[..n]);
        remaining -= n;
    }
    Ok(())
}
