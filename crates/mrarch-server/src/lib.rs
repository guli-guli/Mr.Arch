//! Cross-platform Teamwork Collaborative BIM HTTP/1.1 + JSON Server & Client
//! for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Pure-Rust standard-library networking (`std::net::TcpListener` / `std::net::TcpStream`)
//! with atomic Windows/macOS/Linux disk persistence (`snapshot.mrarch.json`,
//! `changelog.jsonl`, `reservations.json`), wall + hosted-opening lock grouping,
//! and disjoint concurrent `send` rebasing.

pub mod client;
pub mod http;
pub mod protocol;
pub mod server;
pub mod store;

pub use client::TeamworkClient;
pub use protocol::{
    ChangeLogEntry, ErrorPayload, HealthResponse, JoinRequest, JoinResponse, ListProjectsResponse,
    ProjectSummary, PublishProjectRequest, PublishProjectResponse, ReceiveResponse, ReleaseRequest,
    ReleaseResponse, ReserveRequest, ReserveResponse, SendRequest, SendResponse, TeamworkError,
};
pub use server::TeamworkServer;
pub use store::TeamworkStore;

#[cfg(test)]
mod tests;
