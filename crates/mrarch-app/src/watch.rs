//! Live `.mrarch.json` file-watch poller with bounded content-digest change detection,
//! self-save `writer_nonce` suppression, selection reconciliation, and dirty-edit conflict guard.

use mrarch_core::{Document, ElementId};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Upper bound on bytes hashed per poll (16 MiB) to protect UI latency on malformed giant files.
const MAX_DIGEST_BYTES: usize = 16 * 1024 * 1024;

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
    Error(String),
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
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Records our own `Document::save_atomic` nonce and refreshes the file fingerprint so
    /// the poller skips our own write cleanly.
    pub fn record_self_save(&mut self, writer_nonce: u64) {
        self.last_self_nonce = writer_nonce;
        if let Ok((mtime, len, digest)) = probe_file(&self.path) {
            self.last_mtime = mtime;
            self.last_len = len;
            self.last_digest = digest;
        }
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

    /// Immediately probes `mtime` + file length + bounded content digest.
    ///
    /// Even if `mtime` AND file byte length match (common for same-second rewrites on coarse
    /// filesystems), the content digest detects the change reliably.
    pub fn poll_now(&mut self, local_dirty: bool) -> WatchEvent {
        self.last_poll = Some(Instant::now());
        let (mtime, len, digest) = match probe_file(&self.path) {
            Ok(info) => info,
            Err(e) => return WatchEvent::Error(e),
        };

        let mtime_changed = mtime != self.last_mtime;
        let len_changed = len != self.last_len;
        let digest_changed = digest != self.last_digest;

        if !mtime_changed && !len_changed && !digest_changed {
            return WatchEvent::NoChange;
        }

        // Update observed fingerprint
        self.last_mtime = mtime;
        self.last_len = len;
        self.last_digest = digest;

        let loaded = match Document::load(&self.path) {
            Ok(doc) => doc,
            Err(e) => return WatchEvent::Error(format!("Watch reload failed: {e}")),
        };

        // Skip self-saves using writer_nonce
        if self.last_self_nonce != 0 && loaded.writer_nonce == self.last_self_nonce {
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

/// Preserves valid element IDs across an external reload while dropping deleted IDs.
pub fn reconcile_selection(prev_selection: &[ElementId], reloaded: &Document) -> Vec<ElementId> {
    prev_selection
        .iter()
        .copied()
        .filter(|id| reloaded.elements.contains_key(id))
        .collect()
}

/// Computes `(mtime, len, bounded FNV-1a 64-bit content digest)` for `path`.
pub fn probe_file(path: &Path) -> Result<(Option<SystemTime>, u64, Option<u64>), String> {
    let meta = fs::metadata(path).map_err(|e| format!("metadata {}: {e}", path.display()))?;
    let mtime = meta.modified().ok();
    let len = meta.len();
    let digest = compute_bounded_digest(path)?;
    Ok((mtime, len, Some(digest)))
}

/// Deterministic 64-bit FNV-1a digest over up to `MAX_DIGEST_BYTES`.
pub fn compute_bounded_digest(path: &Path) -> Result<u64, String> {
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut reader = file.take(MAX_DIGEST_BYTES as u64);
    let mut buf = [0u8; 8192];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        for &byte in &buf[..n] {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Ok(hash)
}
