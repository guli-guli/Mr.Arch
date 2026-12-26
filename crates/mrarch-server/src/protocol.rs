//! Wire DTOs and structured error types shared between [`crate::TeamworkServer`]
//! and [`crate::TeamworkClient`].

use mrarch_core::{DeltaReport, Document, ElementId, Op};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TeamworkError {
    #[error("Project '{0}' not found")]
    ProjectNotFound(String),
    #[error("Element #{0} not found in project")]
    ElementNotFound(ElementId),
    #[error("Invalid request: {0}")]
    BadRequest(String),
    #[error("Reservation conflict: {message} (owners: {conflicts:?})")]
    ReservationConflict {
        message: String,
        conflicts: BTreeMap<ElementId, String>,
    },
    #[error("Unauthorized edit without reservation: {message}")]
    UnauthorizedReservation {
        message: String,
        unreserved_ids: Vec<ElementId>,
        conflicts: BTreeMap<ElementId, String>,
    },
    #[error("Rebase conflict against newer revision: {0}")]
    RebaseConflict(String),
    #[error("HTTP {status} error: {message}")]
    HttpStatus { status: u16, message: String },
    #[error("HTTP wire protocol error: {0}")]
    Protocol(String),
    #[error("Document core error: {0}")]
    Core(#[from] mrarch_core::CoreError),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub conflicts: BTreeMap<ElementId, String>,
    #[serde(default)]
    pub unreserved_ids: Vec<ElementId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub version: String,
    pub project_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishProjectRequest {
    #[serde(default)]
    pub project_id: Option<String>,
    pub document: Document,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishProjectResponse {
    pub project_id: String,
    pub project_name: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub project_id: String,
    pub project_name: String,
    pub author: String,
    pub revision: u64,
    pub element_count: usize,
    pub active_reservations: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListProjectsResponse {
    pub projects: Vec<ProjectSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequest {
    pub user: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinResponse {
    pub project_id: String,
    pub revision: u64,
    pub document: Document,
    pub reservations: BTreeMap<ElementId, String>,
    pub active_users: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReserveRequest {
    pub user: String,
    pub element_ids: Vec<ElementId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReserveResponse {
    pub project_id: String,
    pub user: String,
    /// Includes any auto-grouped host wall & hosted openings.
    pub reserved_ids: Vec<ElementId>,
    pub reservations: BTreeMap<ElementId, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRequest {
    pub user: String,
    /// When empty, releases all reservations currently held by `user`.
    #[serde(default)]
    pub element_ids: Vec<ElementId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseResponse {
    pub project_id: String,
    pub user: String,
    pub released_ids: Vec<ElementId>,
    pub reservations: BTreeMap<ElementId, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendRequest {
    pub user: String,
    pub base_revision: u64,
    pub ops: Vec<Op>,
    #[serde(default)]
    pub release_after_send: bool,
}

impl SendRequest {
    pub fn new(
        user: impl Into<String>,
        base_revision: u64,
        ops: Vec<Op>,
        release_after_send: bool,
    ) -> Self {
        Self {
            user: user.into(),
            base_revision,
            ops,
            release_after_send,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendResponse {
    pub project_id: String,
    pub revision: u64,
    pub base_revision: u64,
    pub rebased: bool,
    pub delta_report: DeltaReport,
    pub reservations: BTreeMap<ElementId, String>,
    #[serde(default)]
    pub id_remap: BTreeMap<ElementId, ElementId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeLogEntry {
    pub revision: u64,
    pub base_revision: u64,
    pub rebased: bool,
    pub user: String,
    pub timestamp_unix_ms: u64,
    pub ops: Vec<Op>,
    pub delta_report: DeltaReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReceiveResponse {
    pub project_id: String,
    pub revision: u64,
    pub changes: Vec<ChangeLogEntry>,
    pub reservations: BTreeMap<ElementId, String>,
}
