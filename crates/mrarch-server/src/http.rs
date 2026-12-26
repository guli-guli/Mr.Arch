//! Pure-Rust HTTP/1.1 request/response wire parser & serializer supporting both
//! `Content-Length` and `Transfer-Encoding: chunked` over `std::net::TcpStream`.

use crate::protocol::TeamworkError;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub const MAX_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 4 * 1024;

#[derive(Debug)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Wraps a `TcpStream` so all reads and writes share a single wall-clock deadline.
pub(crate) struct DeadlineStream<'a> {
    stream: &'a mut TcpStream,
    deadline: Instant,
}

impl<'a> DeadlineStream<'a> {
    pub(crate) fn new(stream: &'a mut TcpStream, deadline: Instant) -> Self {
        Self { stream, deadline }
    }

    fn remaining(&self) -> std::io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.max(Duration::from_millis(1)))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "HTTP connection exceeded overall deadline",
                )
            })
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let rem = self.remaining()?;
        self.stream.set_read_timeout(Some(rem))?;
        self.stream.read(buf)
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let rem = self.remaining()?;
        self.stream.set_write_timeout(Some(rem))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let rem = self.remaining()?;
        self.stream.set_write_timeout(Some(rem))?;
        self.stream.flush()
    }
}

pub fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn percent_encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn parse_query(q: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(percent_decode(k), percent_decode(v));
        } else {
            map.insert(percent_decode(pair), String::new());
        }
    }
    map
}

/// Reads a single LF-terminated line bounded strictly by `*remaining_budget` bytes.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    remaining_budget: &mut usize,
    line_cap: usize,
    limit_err: &'static str,
) -> Result<Option<String>, TeamworkError> {
    let effective_cap = (*remaining_budget).min(line_cap);
    let max_read = effective_cap.saturating_add(1);
    let mut raw = Vec::new();
    let n = reader
        .by_ref()
        .take(max_read as u64)
        .read_until(b'\n', &mut raw)?;
    if n == 0 {
        return Ok(None);
    }
    if n > effective_cap {
        return Err(TeamworkError::Protocol(limit_err.into()));
    }
    if raw.last().copied() != Some(b'\n') {
        return Err(TeamworkError::Protocol(
            "incomplete HTTP line before EOF".into(),
        ));
    }
    *remaining_budget -= n;
    let line = std::str::from_utf8(&raw)
        .map_err(|_| TeamworkError::Protocol("invalid UTF-8 in HTTP metadata line".into()))?
        .to_string();
    Ok(Some(line))
}

fn insert_or_combine_header(headers: &mut BTreeMap<String, String>, key_raw: &str, val_raw: &str) {
    let key = key_raw.trim().to_ascii_lowercase();
    let val = val_raw.trim();
    headers
        .entry(key)
        .and_modify(|existing| {
            existing.push_str(", ");
            existing.push_str(val);
        })
        .or_insert_with(|| val.to_string());
}

fn read_header_lines<R: BufRead>(
    reader: &mut R,
    remaining_meta_budget: &mut usize,
) -> Result<(String, BTreeMap<String, String>), TeamworkError> {
    let first_line = loop {
        let Some(line) = read_bounded_line(
            reader,
            remaining_meta_budget,
            MAX_HEADER_BYTES,
            "HTTP header exceeds 64 KiB limit",
        )?
        else {
            return Err(TeamworkError::Protocol(
                "connection closed before HTTP start line".into(),
            ));
        };
        if !line.trim().is_empty() {
            break line;
        }
    };

    let mut headers = BTreeMap::new();
    loop {
        let Some(line) = read_bounded_line(
            reader,
            remaining_meta_budget,
            MAX_HEADER_BYTES,
            "HTTP headers exceed 64 KiB limit",
        )?
        else {
            return Err(TeamworkError::Protocol(
                "unexpected EOF before end of HTTP headers".into(),
            ));
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            return Err(TeamworkError::Protocol(
                "malformed HTTP header line missing ':'".into(),
            ));
        };
        if k.trim().is_empty() {
            return Err(TeamworkError::Protocol("empty HTTP header name".into()));
        }
        insert_or_combine_header(&mut headers, k, v);
    }

    Ok((
        first_line.trim_end_matches(['\r', '\n']).to_string(),
        headers,
    ))
}

fn read_chunked_body<R: BufRead>(
    reader: &mut R,
    remaining_meta_budget: &mut usize,
    headers: &mut BTreeMap<String, String>,
) -> Result<Vec<u8>, TeamworkError> {
    let mut body = Vec::new();

    loop {
        let Some(line) = read_bounded_line(
            reader,
            remaining_meta_budget,
            MAX_CHUNK_LINE_BYTES,
            "HTTP chunk metadata exceeds size limit",
        )?
        else {
            return Err(TeamworkError::Protocol(
                "unexpected EOF in chunked body".into(),
            ));
        };
        let size_token = line.trim().split(';').next().unwrap_or("").trim();
        if size_token.is_empty() {
            return Err(TeamworkError::Protocol("empty chunk size".into()));
        }
        let chunk_len = usize::from_str_radix(size_token, 16).map_err(|_| {
            TeamworkError::Protocol(format!("invalid chunk size hex '{size_token}'"))
        })?;

        if chunk_len == 0 {
            // Consume trailing headers up to blank CRLF within the remaining metadata budget
            loop {
                let Some(tline) = read_bounded_line(
                    reader,
                    remaining_meta_budget,
                    MAX_HEADER_BYTES,
                    "HTTP chunk trailers exceed 64 KiB limit",
                )?
                else {
                    return Err(TeamworkError::Protocol(
                        "unexpected EOF in chunked trailers".into(),
                    ));
                };
                let trimmed = tline.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                let Some((k, v)) = trimmed.split_once(':') else {
                    return Err(TeamworkError::Protocol(
                        "malformed HTTP chunk trailer line".into(),
                    ));
                };
                if k.trim().is_empty() {
                    return Err(TeamworkError::Protocol(
                        "empty HTTP chunk trailer name".into(),
                    ));
                }
                insert_or_combine_header(headers, k, v);
            }
            break;
        }

        if body.len().saturating_add(chunk_len) > MAX_BODY_BYTES {
            return Err(TeamworkError::Protocol(
                "chunked HTTP body exceeds 64 MiB limit".into(),
            ));
        }

        let prev_len = body.len();
        body.resize(prev_len + chunk_len, 0);
        reader.read_exact(&mut body[prev_len..])?;

        // Consume trailing CRLF after chunk payload
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
        if crlf != *b"\r\n" {
            return Err(TeamworkError::Protocol(
                "missing CRLF after chunk data".into(),
            ));
        }
    }

    Ok(body)
}

fn parse_content_length(cl_raw: &str) -> Result<usize, TeamworkError> {
    let mut parsed: Option<usize> = None;
    for part in cl_raw.split(',') {
        let token = part.trim();
        let val = token
            .parse::<usize>()
            .map_err(|_| TeamworkError::Protocol(format!("invalid Content-Length '{cl_raw}'")))?;
        if let Some(prev) = parsed {
            if prev != val {
                return Err(TeamworkError::Protocol(format!(
                    "conflicting Content-Length values '{cl_raw}'"
                )));
            }
        } else {
            parsed = Some(val);
        }
    }
    parsed.ok_or_else(|| TeamworkError::Protocol("empty Content-Length".into()))
}

fn read_message_body<R: BufRead>(
    reader: &mut R,
    remaining_meta_budget: &mut usize,
    headers: &mut BTreeMap<String, String>,
    allow_eof_fallback: bool,
) -> Result<Vec<u8>, TeamworkError> {
    if headers
        .get("transfer-encoding")
        .is_some_and(|te| te.to_ascii_lowercase().contains("chunked"))
    {
        return read_chunked_body(reader, remaining_meta_budget, headers);
    }

    if let Some(cl_raw) = headers.get("content-length") {
        let len = parse_content_length(cl_raw)?;
        if len > MAX_BODY_BYTES {
            return Err(TeamworkError::Protocol(
                "Content-Length exceeds 64 MiB limit".into(),
            ));
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
        return Ok(buf);
    }

    if allow_eof_fallback {
        let mut buf = Vec::new();
        reader
            .take((MAX_BODY_BYTES + 1) as u64)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_BODY_BYTES {
            return Err(TeamworkError::Protocol(
                "HTTP response body exceeds 64 MiB limit".into(),
            ));
        }
        return Ok(buf);
    }

    Ok(Vec::new())
}

pub fn read_http_request_from<R: BufRead>(reader: &mut R) -> Result<HttpRequest, TeamworkError> {
    let mut meta_budget = MAX_HEADER_BYTES;
    let (start_line, mut headers) = read_header_lines(reader, &mut meta_budget)?;
    let mut parts = start_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP method".into()))?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP request target".into()))?;
    let version = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP version".into()))?;
    if !version.starts_with("HTTP/") || parts.next().is_some() {
        return Err(TeamworkError::Protocol(format!(
            "malformed HTTP request start line '{start_line}'"
        )));
    }

    let (raw_path, query) = match target.split_once('?') {
        Some((p, q)) => (p, parse_query(q)),
        None => (target, BTreeMap::new()),
    };

    let body = read_message_body(reader, &mut meta_budget, &mut headers, false)?;
    Ok(HttpRequest {
        method,
        path: raw_path.to_string(),
        query,
        headers,
        body,
    })
}

pub fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, TeamworkError> {
    let mut reader = BufReader::new(stream);
    read_http_request_from(&mut reader)
}

pub(crate) fn read_http_request_with_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<HttpRequest, TeamworkError> {
    let ds = DeadlineStream::new(stream, deadline);
    let mut reader = BufReader::new(ds);
    read_http_request_from(&mut reader)
}

pub fn write_http_response_to<W: Write>(
    writer: &mut W,
    status: u16,
    reason: &str,
    json_body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        json_body.len()
    );
    writer.write_all(header.as_bytes())?;
    writer.write_all(json_body)?;
    writer.flush()
}

pub fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    json_body: &[u8],
) -> std::io::Result<()> {
    write_http_response_to(stream, status, reason, json_body)
}

pub(crate) fn write_http_response_with_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
    status: u16,
    reason: &str,
    json_body: &[u8],
) -> std::io::Result<()> {
    let mut ds = DeadlineStream::new(stream, deadline);
    write_http_response_to(&mut ds, status, reason, json_body)
}

pub fn read_http_response_from<R: BufRead>(reader: &mut R) -> Result<HttpResponse, TeamworkError> {
    let mut meta_budget = MAX_HEADER_BYTES;
    let (status_line, mut headers) = read_header_lines(reader, &mut meta_budget)?;
    let mut parts = status_line.splitn(3, ' ');
    let http_ver = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP version in response".into()))?;
    if !http_ver.starts_with("HTTP/") {
        return Err(TeamworkError::Protocol(format!(
            "invalid HTTP version '{http_ver}'"
        )));
    }
    let status_str = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP status code".into()))?;
    let status = status_str
        .parse::<u16>()
        .map_err(|_| TeamworkError::Protocol(format!("invalid HTTP status code '{status_str}'")))?;
    let reason = parts.next().unwrap_or("").to_string();

    let has_body = !matches!(status, 100..=199 | 204 | 304);
    let body = if has_body {
        read_message_body(reader, &mut meta_budget, &mut headers, true)?
    } else {
        Vec::new()
    };

    Ok(HttpResponse {
        status,
        reason,
        headers,
        body,
    })
}

pub fn read_http_response(stream: &mut TcpStream) -> Result<HttpResponse, TeamworkError> {
    let mut reader = BufReader::new(stream);
    read_http_response_from(&mut reader)
}

pub(crate) fn read_http_response_with_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<HttpResponse, TeamworkError> {
    let ds = DeadlineStream::new(stream, deadline);
    let mut reader = BufReader::new(ds);
    read_http_response_from(&mut reader)
}
