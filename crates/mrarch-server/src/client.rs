//! Synchronous pure-Rust HTTP/1.1 JSON [`TeamworkClient`] over `std::net::TcpStream`
//! with configurable timeouts and full `Content-Length` / `Transfer-Encoding: chunked` support.

use crate::http::{percent_encode_segment, read_http_response, HttpResponse};
use crate::protocol::{
    ErrorPayload, HealthResponse, JoinRequest, JoinResponse, ListProjectsResponse, ProjectSummary,
    PublishProjectRequest, PublishProjectResponse, ReceiveResponse, ReleaseRequest,
    ReleaseResponse, ReserveRequest, ReserveResponse, SendRequest, SendResponse, TeamworkError,
};
use mrarch_core::{Document, ElementId};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::Write;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct TeamworkClient {
    host_authority: String,
    base_prefix: String,
    timeout: Duration,
}

impl TeamworkClient {
    /// Creates a synchronous HTTP/1.1 client targeting `base_url` (e.g., `"http://127.0.0.1:7878"`
    /// or `"127.0.0.1:7878"`).
    pub fn new(base_url: impl Into<String>) -> Result<Self, TeamworkError> {
        let raw = base_url.into();
        let trimmed = raw.trim().trim_end_matches('/');
        let without_scheme = if let Some(s) = trimmed.strip_prefix("http://") {
            s
        } else if trimmed.starts_with("https://") {
            return Err(TeamworkError::BadRequest(
                "TeamworkClient uses plain HTTP/1.1 over TcpStream; use http://...".into(),
            ));
        } else {
            trimmed
        };

        let (authority, prefix) = match without_scheme.split_once('/') {
            Some((auth, p)) => (auth.to_string(), format!("/{}", p.trim_matches('/'))),
            None => (without_scheme.to_string(), String::new()),
        };

        if authority.is_empty() {
            return Err(TeamworkError::BadRequest("empty server authority".into()));
        }

        let host_authority = if authority.contains(':') || authority.ends_with(']') {
            authority
        } else {
            format!("{authority}:80")
        };

        Ok(Self {
            host_authority,
            base_prefix: prefix,
            timeout: Duration::from_secs(10),
        })
    }

    pub fn from_addr(addr: SocketAddr) -> Self {
        Self {
            host_authority: addr.to_string(),
            base_prefix: String::new(),
            timeout: Duration::from_secs(10),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    fn connect(&self) -> Result<TcpStream, TeamworkError> {
        let mut addrs = self.host_authority.to_socket_addrs()?;
        let first = addrs.next().ok_or_else(|| {
            TeamworkError::Protocol(format!("could not resolve '{}'", self.host_authority))
        })?;
        let stream = TcpStream::connect_timeout(&first, self.timeout)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        Ok(stream)
    }

    fn request_raw(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, TeamworkError> {
        let mut stream = self.connect()?;
        let full_target = format!("{}{}", self.base_prefix, path_and_query);
        let payload = body.unwrap_or(&[]);

        let req_head = if body.is_some() {
            format!(
                "{method} {full_target} HTTP/1.1\r\n\
                 Host: {}\r\n\
                 Accept: application/json\r\n\
                 Content-Type: application/json; charset=utf-8\r\n\
                 Content-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                self.host_authority,
                payload.len()
            )
        } else {
            format!(
                "{method} {full_target} HTTP/1.1\r\n\
                 Host: {}\r\n\
                 Accept: application/json\r\n\
                 Connection: close\r\n\r\n",
                self.host_authority
            )
        };

        stream.write_all(req_head.as_bytes())?;
        if !payload.is_empty() {
            stream.write_all(payload)?;
        }
        stream.flush()?;

        read_http_response(&mut stream)
    }

    fn decode_response<T: DeserializeOwned>(&self, resp: HttpResponse) -> Result<T, TeamworkError> {
        if (200..300).contains(&resp.status) {
            return Ok(serde_json::from_slice(&resp.body)?);
        }

        if let Ok(err_payload) = serde_json::from_slice::<ErrorPayload>(&resp.body) {
            return Err(match err_payload.code.as_str() {
                "project_not_found" => TeamworkError::ProjectNotFound(err_payload.message),
                "element_not_found" => TeamworkError::BadRequest(err_payload.message),
                "bad_request" | "invalid_json" => TeamworkError::BadRequest(err_payload.message),
                "reservation_conflict" => TeamworkError::ReservationConflict {
                    message: err_payload.message,
                    conflicts: err_payload.conflicts,
                },
                "unauthorized_reservation" => TeamworkError::UnauthorizedReservation {
                    message: err_payload.message,
                    unreserved_ids: err_payload.unreserved_ids,
                    conflicts: err_payload.conflicts,
                },
                "rebase_conflict" => TeamworkError::RebaseConflict(err_payload.message),
                _ => TeamworkError::HttpStatus {
                    status: resp.status,
                    message: err_payload.message,
                },
            });
        }

        Err(TeamworkError::HttpStatus {
            status: resp.status,
            message: String::from_utf8_lossy(&resp.body).into_owned(),
        })
    }

    fn get_json<T: DeserializeOwned>(&self, path_and_query: &str) -> Result<T, TeamworkError> {
        let resp = self.request_raw("GET", path_and_query, None)?;
        self.decode_response(resp)
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, TeamworkError> {
        let bytes = serde_json::to_vec(body)?;
        let resp = self.request_raw("POST", path, Some(&bytes))?;
        self.decode_response(resp)
    }

    pub fn health(&self) -> Result<HealthResponse, TeamworkError> {
        self.get_json("/health")
    }

    pub fn publish_project(&self, doc: &Document) -> Result<PublishProjectResponse, TeamworkError> {
        self.publish_project_with_id(None, doc)
    }

    pub fn publish_project_with_id(
        &self,
        project_id: Option<&str>,
        doc: &Document,
    ) -> Result<PublishProjectResponse, TeamworkError> {
        let req = PublishProjectRequest {
            project_id: project_id.map(ToString::to_string),
            document: doc.clone(),
        };
        self.post_json("/api/v1/projects", &req)
    }

    pub fn list_projects(&self) -> Result<Vec<ProjectSummary>, TeamworkError> {
        let resp: ListProjectsResponse = self.get_json("/api/v1/projects")?;
        Ok(resp.projects)
    }

    pub fn join(&self, project_id: &str, user: &str) -> Result<JoinResponse, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.post_json(
            &format!("/api/v1/projects/{seg}/join"),
            &JoinRequest {
                user: user.to_string(),
            },
        )
    }

    pub fn reserve(
        &self,
        project_id: &str,
        user: &str,
        element_ids: &[ElementId],
    ) -> Result<ReserveResponse, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.post_json(
            &format!("/api/v1/projects/{seg}/reserve"),
            &ReserveRequest {
                user: user.to_string(),
                element_ids: element_ids.to_vec(),
            },
        )
    }

    pub fn release(
        &self,
        project_id: &str,
        user: &str,
        element_ids: &[ElementId],
    ) -> Result<ReleaseResponse, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.post_json(
            &format!("/api/v1/projects/{seg}/release"),
            &ReleaseRequest {
                user: user.to_string(),
                element_ids: element_ids.to_vec(),
            },
        )
    }

    pub fn send(&self, project_id: &str, req: &SendRequest) -> Result<SendResponse, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.post_json(&format!("/api/v1/projects/{seg}/send"), req)
    }

    pub fn receive(
        &self,
        project_id: &str,
        since_revision: u64,
    ) -> Result<ReceiveResponse, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.get_json(&format!(
            "/api/v1/projects/{seg}/receive?since={since_revision}"
        ))
    }

    pub fn fetch_snapshot(&self, project_id: &str) -> Result<Document, TeamworkError> {
        let seg = percent_encode_segment(project_id);
        self.get_json(&format!("/api/v1/projects/{seg}/snapshot"))
    }
}
