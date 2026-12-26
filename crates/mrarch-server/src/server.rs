//! Multi-threaded HTTP/1.1 Teamwork server handle (`TeamworkServer::bind`) with
//! instant wake-up graceful `.shutdown()`.

use crate::http::{percent_decode, read_http_request, write_http_response, HttpRequest};
use crate::protocol::{
    ErrorPayload, HealthResponse, JoinRequest, ListProjectsResponse, PublishProjectRequest,
    ReleaseRequest, ReserveRequest, SendRequest, TeamworkError,
};
use crate::store::TeamworkStore;
use mrarch_core::Document;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Running multi-threaded Teamwork BIM HTTP/1.1 server handle.
pub struct TeamworkServer {
    addr: SocketAddr,
    store: Arc<TeamworkStore>,
    shutdown_flag: Arc<AtomicBool>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
}

impl TeamworkServer {
    /// Binds a live multi-threaded Teamwork HTTP/1.1 server to `addr` (supports `127.0.0.1:0`
    /// ephemeral test ports), reloading any persisted projects inside `data_dir`.
    pub fn bind(
        addr: impl ToSocketAddrs,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, TeamworkError> {
        let store = Arc::new(TeamworkStore::open(data_dir)?);
        let listener = TcpListener::bind(addr)?;
        let bound_addr = listener.local_addr()?;
        let shutdown_flag = Arc::new(AtomicBool::new(false));

        let store_bg = Arc::clone(&store);
        let flag_bg = Arc::clone(&shutdown_flag);

        let accept_handle = thread::Builder::new()
            .name(format!("mrarch-server-{bound_addr}"))
            .spawn(move || {
                let mut workers: Vec<JoinHandle<()>> = Vec::new();
                while !flag_bg.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _peer)) => {
                            if flag_bg.load(Ordering::Acquire) {
                                break;
                            }
                            // Prune completed worker handles
                            workers.retain(|h| !h.is_finished());
                            let st = Arc::clone(&store_bg);
                            if let Ok(worker) = thread::Builder::new()
                                .name("mrarch-http-worker".into())
                                .spawn(move || {
                                    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                                    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                                    handle_connection(&mut stream, &st);
                                })
                            {
                                workers.push(worker);
                            }
                        }
                        Err(_) => {
                            if flag_bg.load(Ordering::Acquire) {
                                break;
                            }
                        }
                    }
                }
                for w in workers {
                    let _ = w.join();
                }
            })?;

        Ok(Self {
            addr: bound_addr,
            store,
            shutdown_flag,
            accept_thread: Mutex::new(Some(accept_handle)),
        })
    }

    /// Bound local socket address (resolves the OS-assigned port when bound to `:0`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Convenience base URL (`http://<addr>`).
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Backing persistence directory path.
    pub fn data_dir(&self) -> &Path {
        self.store.data_dir()
    }

    /// Gracefully stops accepting new connections and waits for all in-flight HTTP
    /// worker threads to finish flushing atomic disk persistence.
    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        let mut guard = self.accept_thread.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = guard.take() {
            // Wake blocking `listener.accept()` immediately via a loopback poke
            let wake_ip = match self.addr.ip() {
                IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
                other => other,
            };
            let wake_addr = SocketAddr::new(wake_ip, self.addr.port());
            let _ = TcpStream::connect_timeout(&wake_addr, Duration::from_millis(100));
            let _ = handle.join();
        }
    }

    /// Blocks until the server accept thread exits (used by standalone CLI `mrarch-server`).
    pub fn wait(&self) {
        let handle_opt = self
            .accept_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = handle_opt {
            let _ = h.join();
        }
    }
}

impl Drop for TeamworkServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn json_ok<T: Serialize>(val: &T) -> (u16, &'static str, Vec<u8>) {
    match serde_json::to_vec(val) {
        Ok(bytes) => (200, "OK", bytes),
        Err(e) => error_response(&TeamworkError::Json(e)),
    }
}

fn json_created<T: Serialize>(val: &T) -> (u16, &'static str, Vec<u8>) {
    match serde_json::to_vec(val) {
        Ok(bytes) => (201, "Created", bytes),
        Err(e) => error_response(&TeamworkError::Json(e)),
    }
}

fn error_response(err: &TeamworkError) -> (u16, &'static str, Vec<u8>) {
    let (status, reason, payload) = match err {
        TeamworkError::ProjectNotFound(id) => (
            404,
            "Not Found",
            ErrorPayload {
                code: "project_not_found".into(),
                message: format!("Project '{id}' not found"),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::ElementNotFound(eid) => (
            404,
            "Not Found",
            ErrorPayload {
                code: "element_not_found".into(),
                message: format!("Element #{eid} not found"),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::BadRequest(msg) => (
            400,
            "Bad Request",
            ErrorPayload {
                code: "bad_request".into(),
                message: msg.clone(),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::ReservationConflict { message, conflicts } => (
            409,
            "Conflict",
            ErrorPayload {
                code: "reservation_conflict".into(),
                message: message.clone(),
                conflicts: conflicts.clone(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::UnauthorizedReservation {
            message,
            unreserved_ids,
            conflicts,
        } => (
            403,
            "Forbidden",
            ErrorPayload {
                code: "unauthorized_reservation".into(),
                message: message.clone(),
                conflicts: conflicts.clone(),
                unreserved_ids: unreserved_ids.clone(),
            },
        ),
        TeamworkError::RebaseConflict(msg) => (
            409,
            "Conflict",
            ErrorPayload {
                code: "rebase_conflict".into(),
                message: msg.clone(),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::Core(ce) => (
            422,
            "Unprocessable Entity",
            ErrorPayload {
                code: "domain_error".into(),
                message: ce.to_string(),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        TeamworkError::Json(je) => (
            400,
            "Bad Request",
            ErrorPayload {
                code: "invalid_json".into(),
                message: je.to_string(),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
        other => (
            500,
            "Internal Server Error",
            ErrorPayload {
                code: "internal_error".into(),
                message: other.to_string(),
                conflicts: BTreeMap::new(),
                unreserved_ids: Vec::new(),
            },
        ),
    };

    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| {
        br#"{"code":"internal_error","message":"serialization failed"}"#.to_vec()
    });
    (status, reason, bytes)
}

fn route_request(req: HttpRequest, store: &TeamworkStore) -> (u16, &'static str, Vec<u8>) {
    let trimmed_path = req.path.trim_end_matches('/');
    let path = if trimmed_path.is_empty() {
        "/"
    } else {
        trimmed_path
    };

    // 1. GET /health
    if req.method == "GET" && path == "/health" {
        return json_ok(&HealthResponse {
            status: "ok".into(),
            service: "mrarch-server".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            project_count: store.project_count(),
        });
    }

    // 2. POST /api/v1/projects & GET /api/v1/projects
    if path == "/api/v1/projects" {
        return match req.method.as_str() {
            "GET" => json_ok(&ListProjectsResponse {
                projects: store.list_projects(),
            }),
            "POST" => {
                // Accept either `{ "project_id": ..., "document": ... }` OR direct `Document` JSON
                let parsed_val: Value = match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(e) => return error_response(&TeamworkError::Json(e)),
                };
                let (req_id, doc) = if parsed_val.get("document").is_some() {
                    match serde_json::from_value::<PublishProjectRequest>(parsed_val) {
                        Ok(pr) => (pr.project_id, pr.document),
                        Err(e) => return error_response(&TeamworkError::Json(e)),
                    }
                } else {
                    match serde_json::from_value::<Document>(parsed_val) {
                        Ok(d) => (None, d),
                        Err(e) => return error_response(&TeamworkError::Json(e)),
                    }
                };
                match store.publish_project(req_id, doc) {
                    Ok(resp) => json_created(&resp),
                    Err(e) => error_response(&e),
                }
            }
            _ => error_response(&TeamworkError::BadRequest(format!(
                "Unsupported method '{}' on /api/v1/projects",
                req.method
            ))),
        };
    }

    // 3. Project-scoped routes `/api/v1/projects/{id}/{action}`
    if let Some(rest) = path.strip_prefix("/api/v1/projects/") {
        let segments: Vec<&str> = rest.split('/').collect();
        if segments.len() == 2 {
            let project_id = percent_decode(segments[0]);
            let action = segments[1];
            return match (req.method.as_str(), action) {
                ("POST", "join") => match serde_json::from_slice::<JoinRequest>(&req.body) {
                    Ok(jr) => match store.join(&project_id, &jr.user) {
                        Ok(resp) => json_ok(&resp),
                        Err(e) => error_response(&e),
                    },
                    Err(e) => error_response(&TeamworkError::Json(e)),
                },
                ("POST", "reserve") => match serde_json::from_slice::<ReserveRequest>(&req.body) {
                    Ok(rr) => match store.reserve(&project_id, rr) {
                        Ok(resp) => json_ok(&resp),
                        Err(e) => error_response(&e),
                    },
                    Err(e) => error_response(&TeamworkError::Json(e)),
                },
                ("POST", "release") => match serde_json::from_slice::<ReleaseRequest>(&req.body) {
                    Ok(rr) => match store.release(&project_id, rr) {
                        Ok(resp) => json_ok(&resp),
                        Err(e) => error_response(&e),
                    },
                    Err(e) => error_response(&TeamworkError::Json(e)),
                },
                ("POST", "send") => match serde_json::from_slice::<SendRequest>(&req.body) {
                    Ok(sr) => match store.send(&project_id, sr) {
                        Ok(resp) => json_ok(&resp),
                        Err(e) => error_response(&e),
                    },
                    Err(e) => error_response(&TeamworkError::Json(e)),
                },
                ("GET", "receive") => {
                    let since = match req.query.get("since") {
                        None => 0,
                        Some(raw) => match raw.parse::<u64>() {
                            Ok(v) => v,
                            Err(_) => {
                                return error_response(&TeamworkError::BadRequest(format!(
                                    "invalid 'since' query revision '{raw}'"
                                )))
                            }
                        },
                    };
                    match store.receive(&project_id, since) {
                        Ok(resp) => json_ok(&resp),
                        Err(e) => error_response(&e),
                    }
                }
                ("GET", "snapshot") => match store.snapshot(&project_id) {
                    Ok(doc) => json_ok(&doc),
                    Err(e) => error_response(&e),
                },
                _ => (
                    404,
                    "Not Found",
                    br#"{"code":"not_found","message":"Unknown project endpoint"}"#.to_vec(),
                ),
            };
        }
    }

    (
        404,
        "Not Found",
        br#"{"code":"not_found","message":"Route not found"}"#.to_vec(),
    )
}

fn handle_connection(stream: &mut TcpStream, store: &TeamworkStore) {
    let (status, reason, body) = match read_http_request(stream) {
        Ok(req) => route_request(req, store),
        Err(err) => error_response(&TeamworkError::BadRequest(err.to_string())),
    };
    let _ = write_http_response(stream, status, reason, &body);
}
