//! Pure-Rust HTTP/1.1 request/response wire parser & serializer supporting both
//! `Content-Length` and `Transfer-Encoding: chunked` over `std::net::TcpStream`.

use crate::protocol::TeamworkError;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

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

fn read_header_lines<R: BufRead>(
    reader: &mut R,
) -> Result<(String, BTreeMap<String, String>), TeamworkError> {
    let mut first_line = String::new();
    let mut total_bytes = 0usize;

    loop {
        first_line.clear();
        let n = reader.read_line(&mut first_line)?;
        if n == 0 {
            return Err(TeamworkError::Protocol(
                "connection closed before HTTP start line".into(),
            ));
        }
        total_bytes += n;
        if total_bytes > MAX_HEADER_BYTES {
            return Err(TeamworkError::Protocol(
                "HTTP header exceeds 64 KiB limit".into(),
            ));
        }
        if !first_line.trim().is_empty() {
            break;
        }
    }

    let mut headers = BTreeMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        total_bytes += n;
        if total_bytes > MAX_HEADER_BYTES {
            return Err(TeamworkError::Protocol(
                "HTTP headers exceed 64 KiB limit".into(),
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok((
        first_line.trim_end_matches(['\r', '\n']).to_string(),
        headers,
    ))
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, TeamworkError> {
    let mut body = Vec::new();
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(TeamworkError::Protocol(
                "unexpected EOF in chunked body".into(),
            ));
        }
        let size_token = line.trim().split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_token, 16).map_err(|_| {
            TeamworkError::Protocol(format!("invalid chunk size hex '{size_token}'"))
        })?;

        if chunk_len == 0 {
            // Consume trailing headers up to blank CRLF
            loop {
                line.clear();
                let tn = reader.read_line(&mut line)?;
                if tn == 0 || line.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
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

fn read_message_body<R: BufRead>(
    reader: &mut R,
    headers: &BTreeMap<String, String>,
    allow_eof_fallback: bool,
) -> Result<Vec<u8>, TeamworkError> {
    if headers
        .get("transfer-encoding")
        .is_some_and(|te| te.to_ascii_lowercase().contains("chunked"))
    {
        return read_chunked_body(reader);
    }

    if let Some(cl_raw) = headers.get("content-length") {
        let len = cl_raw
            .parse::<usize>()
            .map_err(|_| TeamworkError::Protocol(format!("invalid Content-Length '{cl_raw}'")))?;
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

pub fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, TeamworkError> {
    let mut reader = BufReader::new(stream);
    let (start_line, headers) = read_header_lines(&mut reader)?;
    let mut parts = start_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP method".into()))?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP request target".into()))?;
    let _version = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP version".into()))?;

    let (raw_path, query) = match target.split_once('?') {
        Some((p, q)) => (p, parse_query(q)),
        None => (target, BTreeMap::new()),
    };

    let body = read_message_body(&mut reader, &headers, false)?;
    Ok(HttpRequest {
        method,
        path: raw_path.to_string(),
        query,
        headers,
        body,
    })
}

pub fn write_http_response(
    stream: &mut TcpStream,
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
    stream.write_all(header.as_bytes())?;
    stream.write_all(json_body)?;
    stream.flush()
}

pub fn read_http_response(stream: &mut TcpStream) -> Result<HttpResponse, TeamworkError> {
    let mut reader = BufReader::new(stream);
    let (status_line, headers) = read_header_lines(&mut reader)?;
    let mut parts = status_line.splitn(3, ' ');
    let _http_ver = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP version in response".into()))?;
    let status_str = parts
        .next()
        .ok_or_else(|| TeamworkError::Protocol("missing HTTP status code".into()))?;
    let status = status_str
        .parse::<u16>()
        .map_err(|_| TeamworkError::Protocol(format!("invalid HTTP status code '{status_str}'")))?;
    let reason = parts.next().unwrap_or("").to_string();

    let has_body = !matches!(status, 100..=199 | 204 | 304);
    let body = if has_body {
        read_message_body(&mut reader, &headers, true)?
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
