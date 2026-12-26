//! Complete MCP `2025-06-18` (with `2024-11-05` fallback) JSON-RPC 2.0 Server.
//!
//! Exposes 18 core typed JSON-Schema architectural BIM tools, project resources,
//! reusable modeling prompts, and a pluggable [`McpExtensionHost`] seam so `mrarch-cli`
//! can register `graph_evaluate`, `render_npr`, `export_dxf`, and `bim_schedule`.
//!
//! Strict stdio discipline: `serve_stdio` emits **only** line-delimited JSON-RPC 2.0
//! frames on `stdout` with zero diagnostic logging pollution.

use crate::rhino_cmd::{
    build_cascade_safe_delete_op, build_rect_walls_batch, collect_story_bound_dz_warnings,
    compute_elements_pivot_2d, diff_elements_report, rotate_element_2d, translate_element,
    validate_column_grid_dims, validate_element_rotation_2d, RectWallsSpec, RhinoCommandExecutor,
    MAX_COLUMN_GRID_COUNT,
};
use crate::voice::parse_and_execute_voice;
use mrarch_core::{
    BimElement, BodyMesh, DeltaReport, Document, ElementCategory, ElementId, Op, OpeningKind,
    Plane3d, RoofKind, SectionPlane, StoryId, Vec2d, Vec3d, WallJustification,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

pub const MCP_PROTOCOL_VERSION_2025: &str = "2025-06-18";
pub const MCP_PROTOCOL_VERSION_2024: &str = "2024-11-05";

pub const JSONRPC_PARSE_ERROR: i32 = -32700;
pub const JSONRPC_INVALID_REQUEST: i32 = -32600;
pub const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
pub const JSONRPC_INVALID_PARAMS: i32 = -32602;
pub const JSONRPC_INTERNAL_ERROR: i32 = -32603;

/// Typed MCP tool definition advertised by `tools/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

impl McpToolDef {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
        }
    }
}

/// Structured error returned by [`McpExtensionHost::call_tool`], distinguishing
/// JSON-RPC `-32602` parameter validation errors from `result.isError = true` domain failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpToolError {
    /// Missing required parameter or schema/type mismatch (reported as JSON-RPC `-32602`).
    InvalidParams(String),
    /// Domain, geometric, or I/O execution failure (reported as `result.isError = true`).
    DomainFailure(String),
}

impl McpToolError {
    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::InvalidParams(msg.into())
    }

    pub fn domain(msg: impl Into<String>) -> Self {
        Self::DomainFailure(msg.into())
    }
}

impl std::fmt::Display for McpToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidParams(m) | Self::DomainFailure(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for McpToolError {}

impl From<String> for McpToolError {
    fn from(s: String) -> Self {
        Self::DomainFailure(s)
    }
}

impl From<&str> for McpToolError {
    fn from(s: &str) -> Self {
        Self::DomainFailure(s.to_string())
    }
}

/// Pluggable extension host enabling downstream crates (`mrarch-cli`) to mount extra
/// MCP tools (`graph_evaluate`, `render_npr`, `export_dxf`, `bim_schedule`) or override core tools
/// inside [`McpSession`].
pub trait McpExtensionHost {
    fn extra_tools(&self) -> Vec<McpToolDef>;

    /// Attempts to handle `name` (given precedence matching [`McpSession::list_all_tools`]).
    /// - Returns `None` if `name` is not handled by this extension host (falls through to core).
    /// - Returns `Some(Ok(val))` on tool success.
    /// - Returns `Some(Err(McpToolError::InvalidParams(msg)))` for JSON-RPC `-32602` with rollback.
    /// - Returns `Some(Err(McpToolError::DomainFailure(msg)))` for `result.isError = true` with rollback.
    fn call_tool(
        &mut self,
        name: &str,
        args: Value,
        doc: &mut Document,
    ) -> Option<Result<Value, McpToolError>>;
}

/// Stateful MCP JSON-RPC 2.0 session owning the active [`Document`], Rhino command cursor,
/// negotiated MCP protocol version, and optional [`McpExtensionHost`].
pub struct McpSession {
    pub doc: Document,
    pub project_path: Option<PathBuf>,
    pub auto_save: bool,
    pub protocol_version: String,
    pub initialized: bool,
    pub client_ready: bool,
    pub rhino_executor: RhinoCommandExecutor,
    extension_host: Option<Box<dyn McpExtensionHost>>,
}

impl Default for McpSession {
    fn default() -> Self {
        Self::new(Document::default())
    }
}

impl McpSession {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            project_path: None,
            auto_save: false,
            protocol_version: MCP_PROTOCOL_VERSION_2025.to_string(),
            initialized: false,
            client_ready: false,
            rhino_executor: RhinoCommandExecutor::new(),
            extension_host: None,
        }
    }

    pub fn with_extension(doc: Document, host: Box<dyn McpExtensionHost>) -> Self {
        let mut s = Self::new(doc);
        s.extension_host = Some(host);
        s
    }

    pub fn set_extension_host(&mut self, host: Box<dyn McpExtensionHost>) {
        self.extension_host = Some(host);
    }

    pub fn with_project_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.project_path = Some(path.into());
        self
    }

    pub fn with_auto_save(mut self, auto_save: bool) -> Self {
        self.auto_save = auto_save;
        self
    }

    pub fn list_all_tools(&self) -> Vec<McpToolDef> {
        let mut tools = core_tool_catalog();
        if let Some(ext) = &self.extension_host {
            for extra in ext.extra_tools() {
                if let Some(existing) = tools.iter_mut().find(|t| t.name == extra.name) {
                    *existing = extra;
                } else {
                    tools.push(extra);
                }
            }
        }
        tools
    }

    fn maybe_auto_save(&mut self, rev_before: u64) -> Result<(), String> {
        if self.auto_save && self.doc.revision != rev_before {
            if let Some(path) = self.project_path.clone() {
                self.doc
                    .save_atomic(&path)
                    .map_err(|e| format!("Auto-save to '{}' failed: {e}", path.display()))?;
            }
        }
        Ok(())
    }
}

/// Processes a single JSON-RPC 2.0 frame and returns `Some(single_line_json_response)`
/// for requests/errors, or `None` for JSON-RPC notifications (such as `notifications/initialized`).
pub fn handle_jsonrpc_message(session: &mut McpSession, raw_message: &str) -> Option<String> {
    let parsed: Value = match serde_json::from_str(raw_message) {
        Ok(v) => v,
        Err(err) => {
            return Some(encode_error(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("Parse error: {err}"),
            ));
        }
    };

    if parsed.is_array() {
        return Some(encode_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: JSON-RPC batch arrays are not supported in MCP stdio",
        ));
    }

    let Some(obj) = parsed.as_object() else {
        return Some(encode_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: top-level JSON-RPC payload must be an object",
        ));
    };

    let has_id = obj.contains_key("id");
    let req_id = match obj.get("id") {
        None => Value::Null,
        Some(v) if v.is_string() || v.is_i64() || v.is_u64() => v.clone(),
        Some(_) => {
            return Some(encode_error(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Invalid Request: 'id' must be a string or integer",
            ));
        }
    };

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(encode_error(
            req_id,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: 'jsonrpc' must be exactly '2.0'",
        ));
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(encode_error(
            req_id,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: missing string 'method'",
        ));
    };

    let params = obj.get("params");

    // Notifications carry no `id` and MUST NOT produce a response frame.
    if !has_id {
        if method == "notifications/initialized" && session.initialized {
            session.client_ready = true;
        }
        return None;
    }

    let requires_handshake = matches!(
        method,
        "tools/list"
            | "tools/call"
            | "resources/list"
            | "resources/read"
            | "prompts/list"
            | "prompts/get"
    );
    if requires_handshake && (!session.initialized || !session.client_ready) {
        return Some(encode_error(
            req_id,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: MCP initialization handshake ('initialize' + 'notifications/initialized') must complete first",
        ));
    }

    let dispatch_res = match method {
        "initialize" => handle_initialize(session, params),
        "ping" => Ok(json!({})),
        "tools/list" => handle_tools_list(session, params),
        "tools/call" => handle_tools_call(session, params),
        "resources/list" => handle_resources_list(params),
        "resources/read" => handle_resources_read(session, params),
        "prompts/list" => handle_prompts_list(params),
        "prompts/get" => handle_prompts_get(session, params),
        _ => Err((
            JSONRPC_METHOD_NOT_FOUND,
            format!("Method not found: '{method}'"),
        )),
    };

    match dispatch_res {
        Ok(result_val) => Some(encode_result(req_id, result_val)),
        Err((code, msg)) => Some(encode_error(req_id, code, msg)),
    }
}

/// Serves line-delimited JSON-RPC 2.0 over arbitrary `BufRead` / `Write` streams.
///
/// Decodes each frame as UTF-8 individually so a single malformed byte line produces
/// a `-32700` parse error response without dropping subsequent valid requests.
pub fn serve_reader_writer<R: BufRead, W: Write>(
    session: &mut McpSession,
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let line = match std::str::from_utf8(&buf) {
            Ok(s) => s,
            Err(err) => {
                let resp = encode_error(
                    Value::Null,
                    JSONRPC_PARSE_ERROR,
                    format!("Parse error: invalid UTF-8 frame ({err})"),
                );
                writeln!(writer, "{resp}")?;
                writer.flush()?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_message(session, trimmed) {
            writeln!(writer, "{resp}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Serves line-delimited JSON-RPC 2.0 over `stdin` / `stdout` with zero diagnostic logs on `stdout`.
pub fn serve_stdio(session: &mut McpSession) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_reader_writer(session, stdin.lock(), stdout.lock())
}

fn encode_result(id: Value, result: Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
    .unwrap_or_else(|e| {
        format!(
            r#"{{"jsonrpc":"2.0","id":null,"error":{{"code":-32603,"message":"Internal serialization error: {e}"}}}}"#
        )
    })
}

fn encode_error(id: Value, code: i32, message: impl Into<String>) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    }))
    .unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"Internal error"}}"#.into()
    })
}

fn ensure_optional_object(
    params: Option<&Value>,
) -> Result<Option<&Map<String, Value>>, (i32, String)> {
    match params {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => Ok(Some(m)),
        Some(_) => Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: expected JSON object".into(),
        )),
    }
}

fn handle_initialize(
    session: &mut McpSession,
    params: Option<&Value>,
) -> Result<Value, (i32, String)> {
    if session.initialized {
        return Err((
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: MCP session is already initialized".into(),
        ));
    }

    let Some(map) = params.and_then(Value::as_object) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'initialize' requires a params object".into(),
        ));
    };

    let Some(requested) = map
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'initialize' requires non-empty string 'protocolVersion'".into(),
        ));
    };

    if !map.get("capabilities").is_some_and(Value::is_object) {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'initialize' requires object 'capabilities'".into(),
        ));
    }

    let Some(client_info) = map.get("clientInfo").and_then(Value::as_object) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'initialize' requires object 'clientInfo'".into(),
        ));
    };
    let valid_name = client_info
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let valid_ver = client_info
        .get("version")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !valid_name || !valid_ver {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'clientInfo' requires non-empty string 'name' and 'version'".into(),
        ));
    }

    let negotiated = match requested {
        MCP_PROTOCOL_VERSION_2024 => MCP_PROTOCOL_VERSION_2024,
        _ => MCP_PROTOCOL_VERSION_2025,
    };

    session.protocol_version = negotiated.to_string();
    session.initialized = true;

    Ok(json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": { "listChanged": false },
            "resources": { "subscribe": false, "listChanged": false },
            "prompts": { "listChanged": false }
        },
        "serverInfo": {
            "name": "mrarch-mcp",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": "Mr.Arch BIM-Lite architectural modeling server by 岚·建筑设计 (Mist Architect). Right-handed Z-up, double-precision f64 millimeters (mm)."
    }))
}

fn handle_tools_list(session: &McpSession, params: Option<&Value>) -> Result<Value, (i32, String)> {
    let _ = ensure_optional_object(params)?;
    Ok(json!({
        "tools": session.list_all_tools(),
    }))
}

fn handle_resources_list(params: Option<&Value>) -> Result<Value, (i32, String)> {
    let _ = ensure_optional_object(params)?;
    Ok(json!({
        "resources": [
            {
                "uri": "mrarch://project/current",
                "name": "Current Mr.Arch Project Document",
                "description": "Full authoritative BIM-Lite Document serialized in canonical f64 millimeters.",
                "mimeType": "application/json"
            },
            {
                "uri": "mrarch://project/summary",
                "name": "Project Architectural Summary & Takeoff",
                "description": "Revision, element counts by category, GFA (m²), glazing area (m²), scene BBox, and sanity warnings.",
                "mimeType": "application/json"
            }
        ]
    }))
}

fn build_project_summary_json(doc: &Document) -> Value {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for el in doc.elements.values() {
        let key = format!("{:?}", el.category());
        *counts.entry(key).or_insert(0) += 1;
    }
    json!({
        "project_name": doc.metadata.project_name,
        "author": doc.metadata.author,
        "schema_version": doc.metadata.schema_version,
        "revision": doc.revision,
        "story_count": doc.stories.len(),
        "total_elements": doc.elements.len(),
        "counts_by_category": counts,
        "active_selection": doc.active_selection,
        "section_plane": doc.section_plane,
        "scene_bbox": doc.estimate_scene_bbox(),
        "gross_floor_area_m2": doc.gross_floor_area_m2(),
        "glazing_area_m2": doc.glazing_area_m2(),
        "warnings": doc.sanity_warnings(),
    })
}

fn handle_resources_read(
    session: &McpSession,
    params: Option<&Value>,
) -> Result<Value, (i32, String)> {
    let Some(map) = ensure_optional_object(params)? else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'resources/read' requires params object with 'uri'".into(),
        ));
    };
    let Some(uri) = map.get("uri").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: missing string 'uri'".into(),
        ));
    };

    let payload_text = match uri {
        "mrarch://project/current" => serde_json::to_string(&session.doc)
            .map_err(|e| (JSONRPC_INTERNAL_ERROR, format!("Serialization failed: {e}")))?,
        "mrarch://project/summary" => {
            serde_json::to_string(&build_project_summary_json(&session.doc))
                .map_err(|e| (JSONRPC_INTERNAL_ERROR, format!("Serialization failed: {e}")))?
        }
        other => {
            return Err((
                JSONRPC_INVALID_PARAMS,
                format!("Unknown resource URI: '{other}'"),
            ));
        }
    };

    Ok(json!({
        "contents": [
            {
                "uri": uri,
                "mimeType": "application/json",
                "text": payload_text,
            }
        ]
    }))
}

fn handle_prompts_list(params: Option<&Value>) -> Result<Value, (i32, String)> {
    let _ = ensure_optional_object(params)?;
    Ok(json!({
        "prompts": [
            {
                "name": "courtyard_pavilion_brief",
                "description": "Guided workflow to model a courtyard pavilion with walls, openings, floor slab, column grid, and gable roof.",
                "arguments": [
                    {
                        "name": "width_m",
                        "description": "Footprint width in meters (default 12).",
                        "required": false
                    },
                    {
                        "name": "depth_m",
                        "description": "Footprint depth in meters (default 8).",
                        "required": false
                    }
                ]
            },
            {
                "name": "facade_glazing_audit",
                "description": "Audit current BIM openings, glazing area (excluding doors & archways), and sanity warnings.",
                "arguments": []
            }
        ]
    }))
}

fn handle_prompts_get(
    session: &McpSession,
    params: Option<&Value>,
) -> Result<Value, (i32, String)> {
    let Some(map) = ensure_optional_object(params)? else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'prompts/get' requires params object with 'name'".into(),
        ));
    };
    let Some(name) = map.get("name").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: missing string 'name'".into(),
        ));
    };

    let args_obj = match map.get("arguments") {
        None => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => {
            return Err((
                JSONRPC_INVALID_PARAMS,
                "Invalid params: 'arguments' must be an object".into(),
            ));
        }
    };

    match name {
        "courtyard_pavilion_brief" => {
            let w_m = args_obj
                .and_then(|a| a.get("width_m"))
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .unwrap_or(12.0);
            let d_m = args_obj
                .and_then(|a| a.get("depth_m"))
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .unwrap_or(8.0);
            let text = format!(
                "Design a {:.1}m x {:.1}m ({:.0}mm x {:.0}mm) courtyard pavilion in Mr.Arch (岚·建筑设计 / Mist Architect):\n\
                 1. Call `bim_create_slab` with width_mm={:.0}, depth_mm={:.0}, thickness_mm=200.\n\
                 2. Call `bim_create_rect_walls` with width_mm={:.0}, depth_mm={:.0}, height_mm=3300.\n\
                 3. Place windows and doors with `bim_place_opening` and check `DeltaReport.warnings`.\n\
                 4. Top with `bim_create_roof` (gable, pitch_deg=22, overhang_mm=600).",
                w_m,
                d_m,
                w_m * 1000.0,
                d_m * 1000.0,
                w_m * 1000.0,
                d_m * 1000.0,
                w_m * 1000.0,
                d_m * 1000.0
            );
            Ok(json!({
                "description": "Courtyard pavilion BIM modeling sequence",
                "messages": [
                    {
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": text
                        }
                    }
                ]
            }))
        }
        "facade_glazing_audit" => {
            let summary = build_project_summary_json(&session.doc);
            let text = format!(
                "Audit glazing, WWR, and architectural sanity warnings for project '{}' (rev {}):\n{}",
                session.doc.metadata.project_name,
                session.doc.revision,
                serde_json::to_string_pretty(&summary).unwrap_or_default()
            );
            Ok(json!({
                "description": "Facade glazing and BIM sanity audit",
                "messages": [
                    {
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": text
                        }
                    }
                ]
            }))
        }
        other => Err((
            JSONRPC_INVALID_PARAMS,
            format!("Unknown prompt name: '{other}'"),
        )),
    }
}

#[derive(Debug)]
enum ToolCallError {
    /// Invalid tool name, missing required field, or JSON schema type mismatch (`-32602`).
    InvalidParams(String),
    /// Validly-typed invocation that failed geometric, BIM domain, or file I/O rules (`isError: true`).
    DomainFailure(String),
}

fn wrap_tool_success(payload: Value) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    let mut res = json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": false
    });
    if payload.is_object() {
        res["structuredContent"] = payload;
    }
    res
}

fn wrap_tool_domain_error(doc: &Document, message: impl Into<String>) -> Value {
    let msg = message.into();
    let structured = json!({
        "error": msg,
        "revision": doc.revision,
        "total_elements": doc.elements.len(),
    });
    json!({
        "content": [
            {
                "type": "text",
                "text": msg
            }
        ],
        "structuredContent": structured,
        "isError": true
    })
}

fn restore_session_snapshot(
    session: &mut McpSession,
    doc_backup: Document,
    path_backup: Option<PathBuf>,
    cursor_backup: Vec2d,
) {
    session.doc = doc_backup;
    session.project_path = path_backup;
    session.rhino_executor.set_last_point(cursor_backup);
}

fn handle_tools_call(
    session: &mut McpSession,
    params: Option<&Value>,
) -> Result<Value, (i32, String)> {
    let Some(map) = params.and_then(Value::as_object) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: 'tools/call' requires a params object".into(),
        ));
    };
    let Some(tool_name) = map.get("name").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "Invalid params: missing string tool 'name'".into(),
        ));
    };

    let args_val = match map.get("arguments") {
        None => Value::Object(Map::new()),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => {
            return Err((
                JSONRPC_INVALID_PARAMS,
                "Invalid params: tool 'arguments' must be a JSON object".into(),
            ));
        }
    };

    let doc_backup = session.doc.clone();
    let path_backup = session.project_path.clone();
    let cursor_backup = session.rhino_executor.last_point();
    let rev_before = session.doc.revision;

    // Give registered extension host precedence matching `list_all_tools()`, falling through on `None`
    let ext_outcome = if let Some(ext) = session.extension_host.as_mut() {
        ext.call_tool(tool_name, args_val.clone(), &mut session.doc)
    } else {
        None
    };

    if let Some(outcome) = ext_outcome {
        return match outcome {
            Ok(val) => {
                if let Err(save_err) = session.maybe_auto_save(rev_before) {
                    restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
                    return Ok(wrap_tool_domain_error(&session.doc, save_err));
                }
                Ok(wrap_tool_success(val))
            }
            Err(McpToolError::InvalidParams(msg)) => {
                restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
                Err((JSONRPC_INVALID_PARAMS, msg))
            }
            Err(McpToolError::DomainFailure(msg)) => {
                restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
                Ok(wrap_tool_domain_error(&session.doc, msg))
            }
        };
    }

    // Ensure any accidental mutations during an unhandled (`None`) extension probe are discarded
    restore_session_snapshot(
        session,
        doc_backup.clone(),
        path_backup.clone(),
        cursor_backup,
    );

    if !is_core_tool_name(tool_name) {
        return Err((
            JSONRPC_INVALID_PARAMS,
            format!("Unknown tool name: '{tool_name}'"),
        ));
    }

    let args = args_val.as_object().expect("checked object");
    let outcome = dispatch_core_tool(session, tool_name, args);
    match outcome {
        Ok(payload) => {
            if !matches!(tool_name, "project_load" | "project_save") {
                if let Err(save_err) = session.maybe_auto_save(rev_before) {
                    restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
                    return Ok(wrap_tool_domain_error(&session.doc, save_err));
                }
            }
            Ok(wrap_tool_success(payload))
        }
        Err(ToolCallError::InvalidParams(msg)) => {
            restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
            Err((JSONRPC_INVALID_PARAMS, msg))
        }
        Err(ToolCallError::DomainFailure(msg)) => {
            restore_session_snapshot(session, doc_backup, path_backup, cursor_backup);
            Ok(wrap_tool_domain_error(&session.doc, msg))
        }
    }
}

fn is_core_tool_name(name: &str) -> bool {
    matches!(
        name,
        "project_inspect"
            | "project_save"
            | "project_load"
            | "bim_create_wall"
            | "bim_create_rect_walls"
            | "bim_place_opening"
            | "bim_create_slab"
            | "bim_column_grid"
            | "bim_create_roof"
            | "bim_create_stair"
            | "bim_define_room"
            | "direct_box"
            | "element_transform"
            | "element_delete"
            | "section_plane_set"
            | "rhino_command"
            | "voice_command"
            | "history_undo_redo"
    )
}

// --- Typed Argument Extractors ---

fn req_str(args: &Map<String, Value>, keys: &[&str]) -> Result<String, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            return v.as_str().map(ToString::to_string).ok_or_else(|| {
                ToolCallError::InvalidParams(format!("parameter '{k}' must be a string"))
            });
        }
    }
    Err(ToolCallError::InvalidParams(format!(
        "missing required string parameter '{}'",
        keys[0]
    )))
}

fn opt_str(args: &Map<String, Value>, keys: &[&str]) -> Result<Option<String>, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            if v.is_null() {
                continue;
            }
            return v.as_str().map(|s| Some(s.to_string())).ok_or_else(|| {
                ToolCallError::InvalidParams(format!("parameter '{k}' must be a string"))
            });
        }
    }
    Ok(None)
}

fn req_f64(args: &Map<String, Value>, keys: &[&str]) -> Result<f64, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            let num = v.as_f64().ok_or_else(|| {
                ToolCallError::InvalidParams(format!("parameter '{k}' must be a finite number"))
            })?;
            if !num.is_finite() {
                return Err(ToolCallError::InvalidParams(format!(
                    "parameter '{k}' must be finite"
                )));
            }
            return Ok(num);
        }
    }
    Err(ToolCallError::InvalidParams(format!(
        "missing required numeric parameter '{}'",
        keys[0]
    )))
}

fn opt_f64(args: &Map<String, Value>, keys: &[&str], default: f64) -> Result<f64, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            if v.is_null() {
                continue;
            }
            let num = v.as_f64().ok_or_else(|| {
                ToolCallError::InvalidParams(format!("parameter '{k}' must be a finite number"))
            })?;
            if !num.is_finite() {
                return Err(ToolCallError::InvalidParams(format!(
                    "parameter '{k}' must be finite"
                )));
            }
            return Ok(num);
        }
    }
    Ok(default)
}

fn maybe_f64(args: &Map<String, Value>, keys: &[&str]) -> Result<Option<f64>, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            if v.is_null() {
                continue;
            }
            let num = v.as_f64().ok_or_else(|| {
                ToolCallError::InvalidParams(format!("parameter '{k}' must be a finite number"))
            })?;
            if !num.is_finite() {
                return Err(ToolCallError::InvalidParams(format!(
                    "parameter '{k}' must be finite"
                )));
            }
            return Ok(Some(num));
        }
    }
    Ok(None)
}

fn req_u64(args: &Map<String, Value>, keys: &[&str]) -> Result<u64, ToolCallError> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            return v.as_u64().ok_or_else(|| {
                ToolCallError::InvalidParams(format!(
                    "parameter '{k}' must be a non-negative integer"
                ))
            });
        }
    }
    Err(ToolCallError::InvalidParams(format!(
        "missing required integer parameter '{}'",
        keys[0]
    )))
}

fn opt_story_id(args: &Map<String, Value>, default: StoryId) -> Result<StoryId, ToolCallError> {
    if let Some(v) = args.get("story_id") {
        if !v.is_null() {
            let id = v.as_u64().ok_or_else(|| {
                ToolCallError::InvalidParams("parameter 'story_id' must be an integer".into())
            })?;
            return u32::try_from(id).map_err(|_| {
                ToolCallError::InvalidParams("parameter 'story_id' overflows u32".into())
            });
        }
    }
    Ok(default)
}

fn req_bool(args: &Map<String, Value>, key: &str) -> Result<bool, ToolCallError> {
    match args.get(key) {
        Some(v) => v.as_bool().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("parameter '{key}' must be a boolean"))
        }),
        None => Err(ToolCallError::InvalidParams(format!(
            "missing required boolean parameter '{key}'"
        ))),
    }
}

fn opt_bool(args: &Map<String, Value>, key: &str, default: bool) -> Result<bool, ToolCallError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("parameter '{key}' must be a boolean"))
        }),
    }
}

fn parse_vec2_val(v: &Value, field: &str) -> Result<Vec2d, ToolCallError> {
    if let Some(arr) = v.as_array() {
        if arr.len() != 2 {
            return Err(ToolCallError::InvalidParams(format!(
                "'{field}' must be an [x, y] array of 2 numbers"
            )));
        }
        let x = arr[0].as_f64().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("'{field}[0]' must be a number"))
        })?;
        let y = arr[1].as_f64().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("'{field}[1]' must be a number"))
        })?;
        if !x.is_finite() || !y.is_finite() {
            return Err(ToolCallError::InvalidParams(format!(
                "'{field}' coordinates must be finite"
            )));
        }
        return Ok(Vec2d::new(x, y));
    }
    if let Some(obj) = v.as_object() {
        let x = obj
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| ToolCallError::InvalidParams(format!("'{field}.x' must be a number")))?;
        let y = obj
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| ToolCallError::InvalidParams(format!("'{field}.y' must be a number")))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(ToolCallError::InvalidParams(format!(
                "'{field}' coordinates must be finite"
            )));
        }
        return Ok(Vec2d::new(x, y));
    }
    Err(ToolCallError::InvalidParams(format!(
        "'{field}' must be an [x, y] array"
    )))
}

fn parse_vec3_val(v: &Value, field: &str) -> Result<Vec3d, ToolCallError> {
    if let Some(arr) = v.as_array() {
        if arr.len() != 3 {
            return Err(ToolCallError::InvalidParams(format!(
                "'{field}' must be an [x, y, z] array of 3 numbers"
            )));
        }
        let x = arr[0].as_f64().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("'{field}[0]' must be a number"))
        })?;
        let y = arr[1].as_f64().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("'{field}[1]' must be a number"))
        })?;
        let z = arr[2].as_f64().ok_or_else(|| {
            ToolCallError::InvalidParams(format!("'{field}[2]' must be a number"))
        })?;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(ToolCallError::InvalidParams(format!(
                "'{field}' coordinates must be finite"
            )));
        }
        return Ok(Vec3d::new(x, y, z));
    }
    if let Some(obj) = v.as_object() {
        let x = obj
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| ToolCallError::InvalidParams(format!("'{field}.x' must be a number")))?;
        let y = obj
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| ToolCallError::InvalidParams(format!("'{field}.y' must be a number")))?;
        let z = obj
            .get("z")
            .and_then(Value::as_f64)
            .ok_or_else(|| ToolCallError::InvalidParams(format!("'{field}.z' must be a number")))?;
        return Ok(Vec3d::new(x, y, z));
    }
    Err(ToolCallError::InvalidParams(format!(
        "'{field}' must be an [x, y, z] array"
    )))
}

fn req_point2d(args: &Map<String, Value>, key: &str) -> Result<Vec2d, ToolCallError> {
    let v = args.get(key).ok_or_else(|| {
        ToolCallError::InvalidParams(format!("missing required [x, y] parameter '{key}'"))
    })?;
    parse_vec2_val(v, key)
}

fn opt_point2d(
    args: &Map<String, Value>,
    key: &str,
    default: Vec2d,
) -> Result<Vec2d, ToolCallError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => parse_vec2_val(v, key),
    }
}

fn opt_point3d(
    args: &Map<String, Value>,
    key: &str,
    default: Vec3d,
) -> Result<Vec3d, ToolCallError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => parse_vec3_val(v, key),
    }
}

fn parse_loop_or_rect(
    args: &Map<String, Value>,
    loop_key: &str,
) -> Result<Vec<Vec2d>, ToolCallError> {
    if let Some(loop_val) = args.get(loop_key) {
        if !loop_val.is_null() {
            let arr = loop_val.as_array().ok_or_else(|| {
                ToolCallError::InvalidParams(format!(
                    "'{loop_key}' must be an array of [x, y] points"
                ))
            })?;
            let mut pts = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                pts.push(parse_vec2_val(item, &format!("{loop_key}[{i}]"))?);
            }
            return Ok(pts);
        }
    }

    let origin = opt_point2d(args, "origin", Vec2d::ZERO)?;
    let w = req_f64(args, &["width_mm"])?;
    let d = req_f64(args, &["depth_mm"])?;
    if w <= 0.0 || d <= 0.0 {
        return Err(ToolCallError::DomainFailure(
            "width_mm and depth_mm must be > 0".into(),
        ));
    }
    Ok(Document::rect_loop(origin.x, origin.y, w, d))
}

fn extract_id_list(args: &Map<String, Value>) -> Result<Vec<ElementId>, ToolCallError> {
    if let Some(arr_val) = args.get("ids") {
        let arr = arr_val.as_array().ok_or_else(|| {
            ToolCallError::InvalidParams("parameter 'ids' must be an array of integers".into())
        })?;
        let mut ids = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            let id = item.as_u64().ok_or_else(|| {
                ToolCallError::InvalidParams(format!("'ids[{i}]' must be a non-negative integer"))
            })?;
            ids.push(id);
        }
        if ids.is_empty() {
            return Err(ToolCallError::InvalidParams(
                "parameter 'ids' cannot be empty".into(),
            ));
        }
        return Ok(ids);
    }
    if let Some(single) = args.get("id") {
        let id = single.as_u64().ok_or_else(|| {
            ToolCallError::InvalidParams("parameter 'id' must be a non-negative integer".into())
        })?;
        return Ok(vec![id]);
    }
    Err(ToolCallError::InvalidParams(
        "missing required 'ids' array or 'id' integer".into(),
    ))
}

fn to_delta_json(delta: &DeltaReport) -> Result<Value, ToolCallError> {
    serde_json::to_value(delta)
        .map_err(|e| ToolCallError::DomainFailure(format!("Failed to serialize DeltaReport: {e}")))
}

fn dispatch_core_tool(
    session: &mut McpSession,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, ToolCallError> {
    match name {
        "project_inspect" => {
            let include_elements = opt_bool(args, "include_elements", true)?;
            let include_mesh_geometry = opt_bool(args, "include_mesh_geometry", false)?;
            let cat_filter = opt_str(args, &["category"])?.map(|s| s.to_ascii_lowercase());
            let story_filter = match args.get("story_id") {
                None | Some(Value::Null) => None,
                Some(_) => Some(opt_story_id(args, 1)?),
            };

            let mut summary = build_project_summary_json(&session.doc);
            if include_elements {
                let elements: Vec<Value> = session
                    .doc
                    .elements
                    .values()
                    .filter(|el| {
                        if let Some(ref cf) = cat_filter {
                            if format!("{:?}", el.category()).to_ascii_lowercase() != *cf {
                                return false;
                            }
                        }
                        if let Some(sf) = story_filter {
                            let el_story = match el {
                                BimElement::Wall { story_id, .. }
                                | BimElement::Slab { story_id, .. }
                                | BimElement::Column { story_id, .. }
                                | BimElement::Roof { story_id, .. }
                                | BimElement::Stair { story_id, .. }
                                | BimElement::Room { story_id, .. }
                                | BimElement::DirectSolid { story_id, .. }
                                | BimElement::NurbsSurface { story_id, .. } => Some(*story_id),
                                BimElement::Opening { host_wall_id, .. } => {
                                    match session.doc.elements.get(host_wall_id) {
                                        Some(BimElement::Wall { story_id, .. }) => Some(*story_id),
                                        _ => None,
                                    }
                                }
                            };
                            if el_story != Some(sf) {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|el| match el {
                        BimElement::DirectSolid {
                            id,
                            name,
                            story_id,
                            layer,
                            mesh,
                        } if !include_mesh_geometry => json!({
                            "kind": "DirectSolid",
                            "id": id,
                            "name": name,
                            "story_id": story_id,
                            "layer": layer,
                            "mesh_summary": {
                                "vertex_count": mesh.vertices.len(),
                                "triangle_count": mesh.triangles.len(),
                                "face_count": mesh.faces.len(),
                                "edge_count": mesh.edges.len(),
                                "is_closed_solid": mesh.is_closed_solid,
                                "bbox": mesh.bbox(),
                                "volume_mm3": mesh.volume_mm3(),
                            }
                        }),
                        other => serde_json::to_value(other).unwrap_or_default(),
                    })
                    .collect();
                if let Some(obj) = summary.as_object_mut() {
                    obj.insert(
                        "stories".into(),
                        serde_json::to_value(&session.doc.stories).unwrap_or_default(),
                    );
                    obj.insert("elements".into(), Value::Array(elements));
                }
            }
            Ok(summary)
        }

        "project_save" => {
            let path_buf = match opt_str(args, &["path"])? {
                Some(p) => PathBuf::from(p),
                None => session.project_path.clone().ok_or_else(|| {
                    ToolCallError::InvalidParams(
                        "missing 'path' argument and session has no active project_path".into(),
                    )
                })?,
            };
            session
                .doc
                .save_atomic(&path_buf)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            session.project_path = Some(path_buf.clone());

            let report = session.doc.build_report(Vec::new(), Vec::new(), Vec::new());
            let mut val = to_delta_json(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "saved_path".into(),
                    Value::String(path_buf.to_string_lossy().into_owned()),
                );
            }
            Ok(val)
        }

        "project_load" => {
            let path_str = req_str(args, &["path"])?;
            let path = Path::new(&path_str);
            let loaded =
                Document::load(path).map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            session.doc = loaded;
            session.project_path = Some(path.to_path_buf());
            session.rhino_executor.reset_cursor();

            let report = session.doc.build_report(Vec::new(), Vec::new(), Vec::new());
            let mut val = to_delta_json(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("loaded_path".into(), Value::String(path_str));
            }
            Ok(val)
        }

        "bim_create_wall" => {
            let start = req_point2d(args, "start")?;
            let end = req_point2d(args, "end")?;
            let thickness_mm = opt_f64(args, &["thickness_mm"], 240.0)?;
            let height_mm = opt_f64(args, &["height_mm"], 3300.0)?;
            let base_offset_mm = opt_f64(args, &["base_offset_mm"], 0.0)?;
            let story_id = opt_story_id(args, 1)?;
            let exterior_side_left = opt_bool(args, "exterior_side_left", true)?;
            let material = opt_str(args, &["material"])?.unwrap_or_else(|| "Concrete".into());
            let justification = match opt_str(args, &["justification"])?
                .map(|s| s.to_ascii_lowercase())
                .as_deref()
            {
                None | Some("center") => WallJustification::Center,
                Some("left") => WallJustification::Left,
                Some("right") => WallJustification::Right,
                Some(other) => {
                    return Err(ToolCallError::InvalidParams(format!(
                        "invalid justification '{other}' (expected Center|Left|Right)"
                    )));
                }
            };

            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("Wall {id}"));
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Wall {
                        id,
                        name: el_name,
                        story_id,
                        layer: "Walls".into(),
                        start,
                        end,
                        thickness_mm,
                        height_mm,
                        base_offset_mm,
                        justification,
                        exterior_side_left,
                        material,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_create_rect_walls" => {
            let origin = opt_point2d(args, "origin", Vec2d::ZERO)?;
            let width_mm = req_f64(args, &["width_mm"])?;
            let depth_mm = req_f64(args, &["depth_mm"])?;
            let thickness_mm = opt_f64(args, &["thickness_mm"], 240.0)?;
            let height_mm = opt_f64(args, &["height_mm"], 3300.0)?;
            let story_id = opt_story_id(args, 1)?;
            let material = opt_str(args, &["material"])?.unwrap_or_else(|| "Concrete".into());

            let op = build_rect_walls_batch(
                &mut session.doc,
                RectWallsSpec {
                    origin,
                    width_mm,
                    depth_mm,
                    thickness_mm,
                    height_mm,
                    story_id,
                    material: &material,
                },
            )
            .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            let report = session
                .doc
                .apply_op(op)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_place_opening" => {
            let host_wall_id = req_u64(args, &["host_wall_id"])?;
            let kind_raw = opt_str(args, &["kind", "opening_kind"])?
                .unwrap_or_else(|| "window".into())
                .to_ascii_lowercase();
            let opening_kind = match kind_raw.as_str() {
                "window" => OpeningKind::Window,
                "door" => OpeningKind::Door,
                "archway" => OpeningKind::Archway,
                other => {
                    return Err(ToolCallError::InvalidParams(format!(
                        "invalid opening kind '{other}' (expected window|door|archway)"
                    )));
                }
            };

            let (def_w, def_h, def_sill, label) = match opening_kind {
                OpeningKind::Window => (1800.0, 1500.0, 900.0, "Window"),
                OpeningKind::Door => (1000.0, 2200.0, 0.0, "Door"),
                OpeningKind::Archway => (1500.0, 2400.0, 0.0, "Archway"),
            };

            let width_mm = opt_f64(args, &["width_mm"], def_w)?;
            let height_mm = opt_f64(args, &["height_mm"], def_h)?;
            let sill_height_mm = opt_f64(args, &["sill_height_mm"], def_sill)?;
            let swing_positive = opt_bool(args, "swing_positive", true)?;
            let explicit_offset = maybe_f64(args, &["offset_along_mm"])?;

            let wall_len = match session.doc.elements.get(&host_wall_id) {
                Some(BimElement::Wall { start, end, .. }) => (*end - *start).length(),
                _ => {
                    return Err(ToolCallError::DomainFailure(format!(
                        "Host wall #{host_wall_id} not found or is not a Wall"
                    )));
                }
            };
            let offset_along_mm = explicit_offset.unwrap_or(wall_len * 0.5);

            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("{label} {id}"));
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Opening {
                        id,
                        name: el_name,
                        host_wall_id,
                        opening_kind,
                        offset_along_mm,
                        width_mm,
                        height_mm,
                        sill_height_mm,
                        swing_positive,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_create_slab" => {
            let outer_loop = parse_loop_or_rect(args, "outer_loop")?;
            let mut holes = Vec::new();
            if let Some(holes_val) = args.get("holes") {
                if !holes_val.is_null() {
                    let h_arr = holes_val.as_array().ok_or_else(|| {
                        ToolCallError::InvalidParams(
                            "'holes' must be an array of polygon point loops".into(),
                        )
                    })?;
                    for (hi, h_loop) in h_arr.iter().enumerate() {
                        let pts_arr = h_loop.as_array().ok_or_else(|| {
                            ToolCallError::InvalidParams(format!(
                                "'holes[{hi}]' must be an array of [x, y] points"
                            ))
                        })?;
                        let mut loop_pts = Vec::with_capacity(pts_arr.len());
                        for (pi, p_val) in pts_arr.iter().enumerate() {
                            loop_pts.push(parse_vec2_val(p_val, &format!("holes[{hi}][{pi}]"))?);
                        }
                        holes.push(loop_pts);
                    }
                }
            }

            let thickness_mm = opt_f64(args, &["thickness_mm"], 200.0)?;
            let offset_mm = opt_f64(args, &["offset_mm"], 0.0)?;
            let story_id = opt_story_id(args, 1)?;
            let material = opt_str(args, &["material"])?.unwrap_or_else(|| "Concrete".into());

            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("Slab {id}"));
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Slab {
                        id,
                        name: el_name,
                        story_id,
                        layer: "Slabs".into(),
                        outer_loop,
                        holes,
                        thickness_mm,
                        offset_mm,
                        material,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_column_grid" => {
            let nx_u64 = req_u64(args, &["nx"])?;
            let ny_u64 = req_u64(args, &["ny"])?;
            let spacing_x_mm = req_f64(args, &["spacing_x_mm", "sx_mm"])?;
            let spacing_y_mm = req_f64(args, &["spacing_y_mm", "sy_mm"])?;
            let origin = opt_point2d(args, "origin", Vec2d::ZERO)?;
            let dia_default = opt_f64(args, &["diameter_mm"], 300.0)?;
            let width_mm = opt_f64(args, &["width_mm"], dia_default)?;
            let depth_mm = opt_f64(args, &["depth_mm"], width_mm)?;
            let height_mm = opt_f64(args, &["height_mm"], 3300.0)?;
            let circular = opt_bool(args, "circular", false)?;
            let story_id = opt_story_id(args, 1)?;
            let material = opt_str(args, &["material"])?.unwrap_or_else(|| "Concrete".into());

            let nx = usize::try_from(nx_u64).map_err(|_| {
                ToolCallError::DomainFailure(format!(
                    "nx and ny must be >= 1 (max {MAX_COLUMN_GRID_COUNT} columns)"
                ))
            })?;
            let ny = usize::try_from(ny_u64).map_err(|_| {
                ToolCallError::DomainFailure(format!(
                    "nx and ny must be >= 1 (max {MAX_COLUMN_GRID_COUNT} columns)"
                ))
            })?;
            let total = validate_column_grid_dims(nx, ny)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            if (nx > 1 && spacing_x_mm <= 0.0) || (ny > 1 && spacing_y_mm <= 0.0) {
                return Err(ToolCallError::DomainFailure(
                    "column grid spacing must be > 0".into(),
                ));
            }

            let mut ops = Vec::with_capacity(total);
            for iy in 0..ny {
                for ix in 0..nx {
                    let id = session.doc.alloc_element_id();
                    ops.push(Op::AddElement {
                        element: BimElement::Column {
                            id,
                            name: format!("Col ({}, {})", ix + 1, iy + 1),
                            story_id,
                            layer: "Columns".into(),
                            center: Vec2d::new(
                                origin.x + ix as f64 * spacing_x_mm,
                                origin.y + iy as f64 * spacing_y_mm,
                            ),
                            width_mm,
                            depth_mm,
                            height_mm,
                            circular,
                            material: material.clone(),
                        },
                    });
                }
            }

            let report = session
                .doc
                .apply_op(Op::Batch { ops })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_create_roof" => {
            let footprint = parse_loop_or_rect(args, "footprint")?;
            let kind_str = opt_str(args, &["roof_kind", "kind"])?
                .unwrap_or_else(|| "gable".into())
                .to_ascii_lowercase();
            let base_elevation_mm = opt_f64(args, &["base_elevation_mm"], 3300.0)?;
            let thickness_mm = opt_f64(args, &["thickness_mm"], 220.0)?;
            let pitch_deg = opt_f64(args, &["pitch_deg"], 22.0)?;
            let overhang_mm = opt_f64(args, &["overhang_mm"], 600.0)?;
            let ridge_along_x = opt_bool(args, "ridge_along_x", true)?;
            let story_id = opt_story_id(args, 1)?;
            let material = opt_str(args, &["material"])?.unwrap_or_else(|| "Roof Tile".into());

            let roof_kind = match kind_str.as_str() {
                "gable" => RoofKind::Gable {
                    pitch_deg,
                    ridge_along_x,
                    overhang_mm,
                },
                "shed" => RoofKind::Shed {
                    pitch_deg,
                    overhang_mm,
                },
                "flat" => RoofKind::Flat,
                other => {
                    return Err(ToolCallError::InvalidParams(format!(
                        "invalid roof_kind '{other}' (expected gable|shed|flat)"
                    )));
                }
            };

            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("Roof {id}"));
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Roof {
                        id,
                        name: el_name,
                        story_id,
                        layer: "Roofs".into(),
                        footprint,
                        thickness_mm,
                        base_elevation_mm,
                        roof_kind,
                        material,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_create_stair" => {
            let start = req_point2d(args, "start")?;
            let end = req_point2d(args, "end")?;
            let width_mm = opt_f64(args, &["width_mm"], 1200.0)?;
            let total_rise_mm = opt_f64(args, &["total_rise_mm"], 3300.0)?;
            let slab_thickness_mm = opt_f64(args, &["slab_thickness_mm"], 180.0)?;
            let riser_count = match args.get("riser_count") {
                None | Some(Value::Null) => 18_u32,
                Some(v) => {
                    let n = v.as_u64().ok_or_else(|| {
                        ToolCallError::InvalidParams(
                            "parameter 'riser_count' must be a non-negative integer".into(),
                        )
                    })?;
                    u32::try_from(n).map_err(|_| {
                        ToolCallError::InvalidParams("riser_count overflows u32".into())
                    })?
                }
            };
            let story_id = opt_story_id(args, 1)?;

            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("Stair {id}"));
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Stair {
                        id,
                        name: el_name,
                        story_id,
                        layer: "Stairs".into(),
                        start,
                        end,
                        width_mm,
                        total_rise_mm,
                        riser_count,
                        slab_thickness_mm,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "bim_define_room" => {
            let room_name = req_str(args, &["name"])?;
            let boundary = parse_loop_or_rect(args, "boundary")?;
            let category = opt_str(args, &["category"])?.unwrap_or_else(|| "Interior".into());
            let story_id = opt_story_id(args, 1)?;

            let id = session.doc.alloc_element_id();
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::Room {
                        id,
                        name: room_name,
                        story_id,
                        category,
                        boundary,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "direct_box" => {
            let min = opt_point3d(args, "origin", Vec3d::ZERO)?;
            let width_mm = req_f64(args, &["width_mm"])?;
            let depth_mm = req_f64(args, &["depth_mm"])?;
            let height_mm = req_f64(args, &["height_mm"])?;
            if width_mm <= 0.0 || depth_mm <= 0.0 || height_mm <= 0.0 {
                return Err(ToolCallError::DomainFailure(
                    "direct_box width_mm, depth_mm, and height_mm must all be > 0".into(),
                ));
            }
            let color_rgba = match args.get("color_rgba") {
                None | Some(Value::Null) => [220, 215, 205, 255],
                Some(v) => {
                    let arr = v.as_array().filter(|a| a.len() == 4).ok_or_else(|| {
                        ToolCallError::InvalidParams(
                            "'color_rgba' must be a 4-byte [r, g, b, a] array".into(),
                        )
                    })?;
                    let mut c = [0_u8; 4];
                    for i in 0..4 {
                        let b = arr[i].as_u64().filter(|&n| n <= 255).ok_or_else(|| {
                            ToolCallError::InvalidParams(
                                "'color_rgba' values must be integers 0..=255".into(),
                            )
                        })?;
                        c[i] = b as u8;
                    }
                    c
                }
            };
            let story_id = opt_story_id(args, 1)?;
            let id = session.doc.alloc_element_id();
            let el_name = opt_str(args, &["name"])?.unwrap_or_else(|| format!("Box {id}"));
            let max = min + Vec3d::new(width_mm, depth_mm, height_mm);
            let mesh = BodyMesh::from_box(
                id,
                el_name.clone(),
                ElementCategory::DirectSolid,
                color_rgba,
                min,
                max,
            );
            let report = session
                .doc
                .apply_op(Op::AddElement {
                    element: BimElement::DirectSolid {
                        id,
                        name: el_name,
                        story_id,
                        layer: "Walls".into(),
                        mesh,
                    },
                })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "element_transform" => {
            let raw_ids = extract_id_list(args)?;
            let mut ids = Vec::with_capacity(raw_ids.len());
            for id in raw_ids {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            let translate = match args.get("translate_mm") {
                None | Some(Value::Null) => None,
                Some(v) => Some(parse_vec3_val(v, "translate_mm")?),
            };
            let rotate_deg = maybe_f64(args, &["rotate_deg"])?;
            if translate.is_none() && rotate_deg.is_none() {
                return Err(ToolCallError::InvalidParams(
                    "element_transform requires 'translate_mm' and/or 'rotate_deg'".into(),
                ));
            }
            let explicit_pivot = match args.get("pivot") {
                None | Some(Value::Null) => None,
                Some(v) => Some(parse_vec2_val(v, "pivot")?),
            };

            for &id in &ids {
                if !session.doc.elements.contains_key(&id) {
                    return Err(ToolCallError::DomainFailure(format!(
                        "Element #{id} not found"
                    )));
                }
            }

            let wall_set: BTreeSet<ElementId> = ids
                .iter()
                .copied()
                .filter(|id| matches!(session.doc.elements.get(id), Some(BimElement::Wall { .. })))
                .collect();
            let moved_walls: Vec<ElementId> = wall_set.iter().copied().collect();

            if let Some(deg) = rotate_deg {
                for &id in &ids {
                    let el = session.doc.elements.get(&id).unwrap();
                    validate_element_rotation_2d(el, deg, &wall_set)
                        .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
                }
            }

            let dz_warnings = match translate {
                Some(delta) => collect_story_bound_dz_warnings(&session.doc, &ids, delta.z),
                None => Vec::new(),
            };

            let pivot =
                explicit_pivot.unwrap_or_else(|| compute_elements_pivot_2d(&session.doc, &ids));

            let mut ops = Vec::with_capacity(ids.len());
            for id in ids {
                let mut el = session.doc.elements.get(&id).cloned().unwrap();
                if let BimElement::Opening { host_wall_id, .. } = &el {
                    if wall_set.contains(host_wall_id) {
                        continue;
                    }
                }
                if let Some(deg) = rotate_deg {
                    el = rotate_element_2d(&el, pivot, deg);
                }
                if let Some(delta) = translate {
                    el = translate_element(&el, delta, &session.doc, &moved_walls);
                }
                ops.push(Op::UpdateElement { element: el });
            }

            let op = if ops.len() == 1 {
                ops.pop().unwrap()
            } else {
                Op::Batch { ops }
            };
            let mut report = session
                .doc
                .apply_op(op)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            report.warnings.extend(dz_warnings);
            to_delta_json(&report)
        }

        "element_delete" => {
            let ids = extract_id_list(args)?;
            let op = build_cascade_safe_delete_op(&session.doc, &ids)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            let report = session
                .doc
                .apply_op(op)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "section_plane_set" => {
            let enabled = req_bool(args, "enabled")?;
            let mut section: SectionPlane = session.doc.section_plane;
            section.enabled = enabled;

            if let Some(cut_z) = maybe_f64(args, &["cut_z_mm"])? {
                let p = Plane3d::horizontal_at(cut_z);
                section.origin = p.origin;
                section.normal = p.normal;
            } else if let Some(cut_y) = maybe_f64(args, &["cut_y_mm"])? {
                let p = Plane3d::vertical_y_at(cut_y);
                section.origin = p.origin;
                section.normal = p.normal;
            }

            if let Some(orig_val) = args.get("origin") {
                if !orig_val.is_null() {
                    section.origin = parse_vec3_val(orig_val, "origin")?;
                }
            }
            if let Some(norm_val) = args.get("normal") {
                if !norm_val.is_null() {
                    section.normal = parse_vec3_val(norm_val, "normal")?;
                }
            }
            if let Some(rgb_val) = args.get("poche_rgb") {
                if !rgb_val.is_null() {
                    let arr = rgb_val.as_array().filter(|a| a.len() == 3).ok_or_else(|| {
                        ToolCallError::InvalidParams(
                            "'poche_rgb' must be an [r, g, b] array".into(),
                        )
                    })?;
                    let mut rgb = [0_u8; 3];
                    for i in 0..3 {
                        let b = arr[i].as_u64().filter(|&n| n <= 255).ok_or_else(|| {
                            ToolCallError::InvalidParams(
                                "'poche_rgb' values must be integers 0..=255".into(),
                            )
                        })?;
                        rgb[i] = b as u8;
                    }
                    section.poche_rgb = rgb;
                }
            }

            let report = session
                .doc
                .apply_op(Op::SetSectionPlane { section })
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "rhino_command" => {
            let cmd = req_str(args, &["command", "script", "input"])?;
            let report = session
                .rhino_executor
                .execute_command(&mut session.doc, &cmd)
                .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?;
            to_delta_json(&report)
        }

        "voice_command" => {
            let utterance = req_str(args, &["utterance", "transcript", "text"])?;
            let res = parse_and_execute_voice(&mut session.doc, &utterance);
            if !res.executed {
                let diag = res
                    .clarification_question
                    .unwrap_or_else(|| res.warnings.join("; "));
                return Err(ToolCallError::DomainFailure(diag));
            }
            let report = res.delta_report.ok_or_else(|| {
                ToolCallError::DomainFailure("Voice execution produced no DeltaReport".into())
            })?;
            let mut val = to_delta_json(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("utterance".into(), Value::String(res.utterance));
                obj.insert("intent_summary".into(), Value::String(res.intent_summary));
            }
            Ok(val)
        }

        "history_undo_redo" => {
            let action = req_str(args, &["action"])?.to_ascii_lowercase();
            let steps = match args.get("steps") {
                None | Some(Value::Null) => 1_usize,
                Some(v) => {
                    let n = v
                        .as_u64()
                        .filter(|&n| (1..=200).contains(&n))
                        .ok_or_else(|| {
                            ToolCallError::InvalidParams(
                                "parameter 'steps' must be an integer in 1..=200".into(),
                            )
                        })?;
                    n as usize
                }
            };

            let before_elements = session.doc.elements.clone();
            let mut last_summary = String::new();
            for _ in 0..steps {
                let rep = match action.as_str() {
                    "undo" => session
                        .doc
                        .undo()
                        .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?,
                    "redo" => session
                        .doc
                        .redo()
                        .map_err(|e| ToolCallError::DomainFailure(e.to_string()))?,
                    other => {
                        return Err(ToolCallError::InvalidParams(format!(
                            "invalid history action '{other}' (expected undo|redo)"
                        )));
                    }
                };
                last_summary = rep.summary;
            }
            let mut report = diff_elements_report(&before_elements, &session.doc);
            if steps == 1 {
                report.summary = last_summary;
            } else {
                report.summary = format!(
                    "{} x{steps} applied (rev {})",
                    if action == "undo" { "Undo" } else { "Redo" },
                    session.doc.revision
                );
            }
            to_delta_json(&report)
        }

        other => Err(ToolCallError::InvalidParams(format!(
            "Unknown core tool '{other}'"
        ))),
    }
}

/// Returns the 18 typed JSON-Schema core MCP tool definitions.
pub fn core_tool_catalog() -> Vec<McpToolDef> {
    let pt2_schema = json!({
        "type": "array",
        "items": { "type": "number" },
        "minItems": 2,
        "maxItems": 2,
        "description": "[x, y] coordinate in millimeters (mm)"
    });
    let pt3_schema = json!({
        "type": "array",
        "items": { "type": "number" },
        "minItems": 3,
        "maxItems": 3,
        "description": "[x, y, z] coordinate in millimeters (mm)"
    });

    vec![
        McpToolDef::new(
            "project_inspect",
            "Inspect current BIM-Lite Document metadata, stories, elements, GFA, glazing area, and sanity warnings.",
            json!({
                "type": "object",
                "properties": {
                    "category": { "type": "string", "description": "Optional category filter (Wall, Opening, Slab, Column, Roof, Stair, Room, DirectSolid)" },
                    "story_id": { "type": "integer", "minimum": 1 },
                    "include_elements": { "type": "boolean", "default": true },
                    "include_mesh_geometry": { "type": "boolean", "default": false, "description": "When false (default), DirectSolid elements emit a compact mesh_summary instead of raw vertex/triangle arrays" }
                }
            }),
        ),
        McpToolDef::new(
            "project_save",
            "Atomically persist the current Document to disk using temp-write + fsync + POSIX rename.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Destination .mrarch.json file path" }
                }
            }),
        ),
        McpToolDef::new(
            "project_load",
            "Load a .mrarch.json project Document from disk into the active MCP session.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Source .mrarch.json file path" }
                },
                "required": ["path"]
            }),
        ),
        McpToolDef::new(
            "bim_create_wall",
            "Create a parametric BIM Wall segment in f64 millimeters and return a verified DeltaReport.",
            json!({
                "type": "object",
                "properties": {
                    "start": pt2_schema,
                    "end": pt2_schema,
                    "thickness_mm": { "type": "number", "default": 240.0 },
                    "height_mm": { "type": "number", "default": 3300.0 },
                    "base_offset_mm": { "type": "number", "default": 0.0 },
                    "story_id": { "type": "integer", "default": 1 },
                    "justification": { "type": "string", "enum": ["Center", "Left", "Right"], "default": "Center" },
                    "exterior_side_left": { "type": "boolean", "default": true },
                    "material": { "type": "string", "default": "Concrete" },
                    "name": { "type": "string" }
                },
                "required": ["start", "end"]
            }),
        ),
        McpToolDef::new(
            "bim_create_rect_walls",
            "Create 4 enclosed rectangular perimeter walls in one atomic batch with outward exterior orientation.",
            json!({
                "type": "object",
                "properties": {
                    "origin": pt2_schema,
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "thickness_mm": { "type": "number", "default": 240.0 },
                    "height_mm": { "type": "number", "default": 3300.0 },
                    "story_id": { "type": "integer", "default": 1 },
                    "material": { "type": "string", "default": "Concrete" }
                },
                "required": ["width_mm", "depth_mm"]
            }),
        ),
        McpToolDef::new(
            "bim_place_opening",
            "Place a parametric hosted Window, Door, or Archway on a host Wall (Archways excluded from glazing WWR).",
            json!({
                "type": "object",
                "properties": {
                    "host_wall_id": { "type": "integer", "minimum": 1 },
                    "kind": { "type": "string", "enum": ["window", "door", "archway"] },
                    "offset_along_mm": { "type": "number", "description": "Center distance from wall start in mm (defaults to wall midpoint)" },
                    "width_mm": { "type": "number" },
                    "height_mm": { "type": "number" },
                    "sill_height_mm": { "type": "number", "minimum": 0.0 },
                    "swing_positive": { "type": "boolean", "default": true },
                    "name": { "type": "string" }
                },
                "required": ["host_wall_id", "kind"]
            }),
        ),
        McpToolDef::new(
            "bim_create_slab",
            "Create a structural floor or roof Slab (from outer_loop polygon or origin + width_mm + depth_mm) with optional void holes.",
            json!({
                "type": "object",
                "properties": {
                    "outer_loop": { "type": "array", "items": pt2_schema, "minItems": 3 },
                    "origin": pt2_schema,
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "holes": { "type": "array", "items": { "type": "array", "items": pt2_schema } },
                    "thickness_mm": { "type": "number", "default": 200.0 },
                    "offset_mm": { "type": "number", "default": 0.0 },
                    "story_id": { "type": "integer", "default": 1 },
                    "material": { "type": "string", "default": "Concrete" },
                    "name": { "type": "string" }
                }
            }),
        ),
        McpToolDef::new(
            "bim_column_grid",
            "Generate an nx-by-ny rectangular or circular structural Column grid in one atomic batch.",
            json!({
                "type": "object",
                "properties": {
                    "nx": { "type": "integer", "minimum": 1 },
                    "ny": { "type": "integer", "minimum": 1 },
                    "spacing_x_mm": { "type": "number" },
                    "spacing_y_mm": { "type": "number" },
                    "origin": pt2_schema,
                    "diameter_mm": { "type": "number", "default": 300.0 },
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "height_mm": { "type": "number", "default": 3300.0 },
                    "circular": { "type": "boolean", "default": false },
                    "story_id": { "type": "integer", "default": 1 },
                    "material": { "type": "string", "default": "Concrete" }
                },
                "required": ["nx", "ny", "spacing_x_mm", "spacing_y_mm"]
            }),
        ),
        McpToolDef::new(
            "bim_create_roof",
            "Create a parametric Gable, Shed, or Flat Roof over a polygon footprint or rectangular width_mm x depth_mm.",
            json!({
                "type": "object",
                "properties": {
                    "roof_kind": { "type": "string", "enum": ["gable", "shed", "flat"], "default": "gable" },
                    "footprint": { "type": "array", "items": pt2_schema, "minItems": 3 },
                    "origin": pt2_schema,
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "base_elevation_mm": { "type": "number", "default": 3300.0 },
                    "thickness_mm": { "type": "number", "default": 220.0 },
                    "pitch_deg": { "type": "number", "default": 22.0 },
                    "overhang_mm": { "type": "number", "default": 600.0 },
                    "ridge_along_x": { "type": "boolean", "default": true },
                    "story_id": { "type": "integer", "default": 1 },
                    "material": { "type": "string", "default": "Roof Tile" },
                    "name": { "type": "string" }
                }
            }),
        ),
        McpToolDef::new(
            "bim_create_stair",
            "Create a straight flight Stair between start and end 2D points checked against the Blondel comfort rule.",
            json!({
                "type": "object",
                "properties": {
                    "start": pt2_schema,
                    "end": pt2_schema,
                    "width_mm": { "type": "number", "default": 1200.0 },
                    "total_rise_mm": { "type": "number", "default": 3300.0 },
                    "riser_count": { "type": "integer", "default": 18, "minimum": 1 },
                    "slab_thickness_mm": { "type": "number", "default": 180.0 },
                    "story_id": { "type": "integer", "default": 1 },
                    "name": { "type": "string" }
                },
                "required": ["start", "end"]
            }),
        ),
        McpToolDef::new(
            "bim_define_room",
            "Define a semantic Room boundary and program category for spatial schedules and DXF room tags.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "boundary": { "type": "array", "items": pt2_schema, "minItems": 3 },
                    "origin": pt2_schema,
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "category": { "type": "string", "default": "Interior" },
                    "story_id": { "type": "integer", "default": 1 }
                },
                "required": ["name"]
            }),
        ),
        McpToolDef::new(
            "direct_box",
            "Create a watertight DirectSolid box massing element via BodyMesh::from_box.",
            json!({
                "type": "object",
                "properties": {
                    "origin": pt3_schema,
                    "width_mm": { "type": "number" },
                    "depth_mm": { "type": "number" },
                    "height_mm": { "type": "number" },
                    "story_id": { "type": "integer", "default": 1 },
                    "name": { "type": "string" },
                    "color_rgba": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0, "maximum": 255 },
                        "minItems": 4,
                        "maxItems": 4
                    }
                },
                "required": ["width_mm", "depth_mm", "height_mm"]
            }),
        ),
        McpToolDef::new(
            "element_transform",
            "Translate and/or rotate one or more BIM elements in f64 millimeters.",
            json!({
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "minItems": 1 },
                    "id": { "type": "integer", "minimum": 1 },
                    "translate_mm": pt3_schema,
                    "rotate_deg": { "type": "number" },
                    "pivot": pt2_schema
                }
            }),
        ),
        McpToolDef::new(
            "element_delete",
            "Delete one or more BIM elements by ID (cascading hosted wall openings cleanly).",
            json!({
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "minItems": 1 },
                    "id": { "type": "integer", "minimum": 1 }
                }
            }),
        ),
        McpToolDef::new(
            "section_plane_set",
            "Configure or disable the live 3D architectural plan/section cut plane.",
            json!({
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean" },
                    "cut_z_mm": { "type": "number", "description": "Horizontal plan cut height Z in mm" },
                    "cut_y_mm": { "type": "number", "description": "Vertical Y section plane offset in mm" },
                    "origin": pt3_schema,
                    "normal": pt3_schema,
                    "poche_rgb": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0, "maximum": 255 },
                        "minItems": 3,
                        "maxItems": 3
                    }
                },
                "required": ["enabled"]
            }),
        ),
        McpToolDef::new(
            "rhino_command",
            "Execute a Rhino-style CAD command or semicolon-separated alias script (WA, REC, WIN, DR, SL, COLGRID, RF, etc.).",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" }
                },
                "required": ["command"]
            }),
        ),
        McpToolDef::new(
            "voice_command",
            "Parse and execute a bilingual (ZH/EN) natural-language architectural voice utterance.",
            json!({
                "type": "object",
                "properties": {
                    "utterance": { "type": "string" }
                },
                "required": ["utterance"]
            }),
        ),
        McpToolDef::new(
            "history_undo_redo",
            "Undo or redo one or more transactions on the active Document.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["undo", "redo"] },
                    "steps": { "type": "integer", "default": 1, "minimum": 1, "maximum": 200 }
                },
                "required": ["action"]
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send_rpc(session: &mut McpSession, payload: Value) -> Value {
        let raw = serde_json::to_string(&payload).unwrap();
        let resp_str = handle_jsonrpc_message(session, &raw)
            .expect("expected JSON-RPC response for request with id");
        serde_json::from_str(&resp_str).expect("response must be valid JSON")
    }

    fn complete_handshake(session: &mut McpSession) {
        let init_resp = send_rpc(
            session,
            json!({
                "jsonrpc": "2.0",
                "id": "init",
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test-client", "version": "1.0.0" }
                }
            }),
        );
        assert!(
            init_resp.get("result").is_some(),
            "handshake initialize failed: {init_resp}"
        );
        let notif = handle_jsonrpc_message(
            session,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(notif.is_none());
        assert!(session.initialized && session.client_ready);
    }

    #[test]
    fn mcp_full_lifecycle_initialize_tools_resources_and_prompts() {
        let mut session = McpSession::new(Document::new("Courtyard Pavilion"));

        // 1. initialize (default negotiates 2025-06-18)
        let init_resp = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test-client", "version": "1.0" }
                }
            }),
        );
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");
        assert!(session.initialized);

        // 2. notifications/initialized -> must return None (zero stdout emission)
        let notif_resp = handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(notif_resp.is_none());
        assert!(session.client_ready);

        // 3. ping
        let ping_resp = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
        );
        assert_eq!(ping_resp["result"], json!({}));

        // 4. tools/list -> exactly 18 core tools
        let list_resp = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        );
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 18);

        // 5. tools/call -> create slab + rect walls + window
        let call_slab = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_slab",
                    "arguments": { "width_mm": 12000.0, "depth_mm": 8000.0, "thickness_mm": 200.0 }
                }
            }),
        );
        assert_eq!(call_slab["result"]["isError"], false);
        let delta: DeltaReport =
            serde_json::from_value(call_slab["result"]["structuredContent"].clone()).unwrap();
        assert_eq!(delta.revision, 1);
        assert!((delta.gross_floor_area_m2 - 96.0).abs() < 1e-6);

        // 6. resources/list & resources/read
        let res_list = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}),
        );
        assert_eq!(res_list["result"]["resources"].as_array().unwrap().len(), 2);

        let res_cur = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "resources/read",
                "params": { "uri": "mrarch://project/current" }
            }),
        );
        let cur_doc: Document =
            serde_json::from_str(res_cur["result"]["contents"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(cur_doc.elements.len(), 1);

        let res_sum = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "resources/read",
                "params": { "uri": "mrarch://project/summary" }
            }),
        );
        let sum_val: Value =
            serde_json::from_str(res_sum["result"]["contents"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(sum_val["revision"], 1);

        // 7. prompts/list & prompts/get
        let pr_list = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 8, "method": "prompts/list"}),
        );
        assert!(!pr_list["result"]["prompts"].as_array().unwrap().is_empty());

        let pr_get = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "prompts/get",
                "params": {
                    "name": "courtyard_pavilion_brief",
                    "arguments": { "width_m": "15", "depth_m": "10" }
                }
            }),
        );
        let prompt_txt = pr_get["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(prompt_txt.contains("15000mm"));
    }

    #[test]
    fn mcp_negotiates_2024_11_05_when_requested() {
        let mut session = McpSession::default();
        let resp = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": "init-2024",
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "legacy-client", "version": "0.1.0" }
                }
            }),
        );
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(session.protocol_version, "2024-11-05");
    }

    #[test]
    fn jsonrpc_strict_error_codes_and_batch_array_rejection() {
        let mut session = McpSession::default();
        complete_handshake(&mut session);

        // -32700 Parse error with id: null
        let raw_parse_err = handle_jsonrpc_message(&mut session, "{malformed json").unwrap();
        let v_parse: Value = serde_json::from_str(&raw_parse_err).unwrap();
        assert!(v_parse["id"].is_null());
        assert_eq!(v_parse["error"]["code"], -32700);

        // -32600 Rejected batch array
        let raw_batch = handle_jsonrpc_message(
            &mut session,
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
        )
        .unwrap();
        let v_batch: Value = serde_json::from_str(&raw_batch).unwrap();
        assert!(v_batch["id"].is_null());
        assert_eq!(v_batch["error"]["code"], -32600);

        // -32600 Invalid jsonrpc version
        let v_ver = send_rpc(
            &mut session,
            json!({"jsonrpc": "1.0", "id": 10, "method": "ping"}),
        );
        assert_eq!(v_ver["error"]["code"], -32600);

        // -32601 Unknown method
        let v_method = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 11, "method": "nonexistent/method"}),
        );
        assert_eq!(v_method["id"], 11);
        assert_eq!(v_method["error"]["code"], -32601);

        // -32602 Unknown tool name
        let v_tool = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": { "name": "no_such_tool", "arguments": {} }
            }),
        );
        assert_eq!(v_tool["error"]["code"], -32602);

        // -32602 Invalid typed params (missing required `end`)
        let v_params = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0] }
                }
            }),
        );
        assert_eq!(v_params["error"]["code"], -32602);
    }

    #[test]
    fn bad_geometry_and_domain_errors_return_is_error_true_with_zero_mutation() {
        let mut session = McpSession::new(Document::new("ZeroMutation"));
        complete_handshake(&mut session);
        let rev0 = session.doc.revision;
        let next_id0 = session.doc.next_element_id;

        // Zero-length wall (< 1 mm)
        let bad_wall = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0], "end": [0.0, 0.0] }
                }
            }),
        );
        assert!(bad_wall.get("error").is_none());
        assert_eq!(bad_wall["result"]["isError"], true);
        assert_eq!(session.doc.revision, rev0);
        assert_eq!(session.doc.next_element_id, next_id0);
        assert!(session.doc.elements.is_empty());

        // Invalid host wall #999
        let bad_open = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "bim_place_opening",
                    "arguments": { "host_wall_id": 999, "kind": "window" }
                }
            }),
        );
        assert_eq!(bad_open["result"]["isError"], true);
        assert_eq!(session.doc.revision, rev0);

        // Undo on empty history
        let bad_undo = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "history_undo_redo",
                    "arguments": { "action": "undo" }
                }
            }),
        );
        assert_eq!(bad_undo["result"]["isError"], true);
        assert_eq!(session.doc.revision, rev0);
    }

    #[test]
    fn all_eighteen_core_tools_execute_and_persist_roundtrip() {
        let mut session = McpSession::new(Document::new("All18Tools"));
        complete_handshake(&mut session);

        let mut call = |id: u64, name: &str, args: Value| -> Value {
            let resp = send_rpc(
                &mut session,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": args }
                }),
            );
            assert_eq!(
                resp["result"]["isError"], false,
                "tool {name} failed: {resp}"
            );
            resp["result"]["structuredContent"].clone()
        };

        call(
            1,
            "bim_create_wall",
            json!({"start": [0.0, -2000.0], "end": [6000.0, -2000.0]}),
        );
        call(
            2,
            "bim_create_rect_walls",
            json!({"width_mm": 12000.0, "depth_mm": 8000.0}),
        );
        call(
            3,
            "bim_place_opening",
            json!({"host_wall_id": 2, "kind": "window", "width_mm": 2400.0, "height_mm": 1500.0}),
        );
        call(
            4,
            "bim_create_slab",
            json!({"width_mm": 12000.0, "depth_mm": 8000.0}),
        );
        call(
            5,
            "bim_column_grid",
            json!({"nx": 2, "ny": 2, "spacing_x_mm": 4000.0, "spacing_y_mm": 4000.0, "circular": true}),
        );
        call(
            6,
            "bim_create_roof",
            json!({"roof_kind": "gable", "width_mm": 12000.0, "depth_mm": 8000.0}),
        );
        call(
            7,
            "bim_create_stair",
            json!({"start": [1000.0, 1000.0], "end": [6220.0, 1000.0], "riser_count": 20}),
        );
        call(
            8,
            "bim_define_room",
            json!({"name": "Gallery", "width_mm": 6000.0, "depth_mm": 4000.0}),
        );
        call(
            9,
            "direct_box",
            json!({"origin": [0.0, 0.0, 0.0], "width_mm": 1000.0, "depth_mm": 1000.0, "height_mm": 500.0}),
        );
        call(
            10,
            "element_transform",
            json!({"id": 1, "translate_mm": [500.0, 0.0, 0.0], "rotate_deg": 90.0}),
        );
        call(11, "element_delete", json!({"id": 1}));
        call(
            12,
            "section_plane_set",
            json!({"enabled": true, "cut_z_mm": 1400.0}),
        );
        call(
            13,
            "rhino_command",
            json!({"command": "COL 9000,2000 d=350mm round"}),
        );
        call(14, "voice_command", json!({"utterance": "关闭剖切"}));
        call(15, "history_undo_redo", json!({"action": "undo"}));
        call(16, "history_undo_redo", json!({"action": "redo"}));

        let inspected = call(17, "project_inspect", json!({"category": "Column"}));
        assert_eq!(inspected["elements"].as_array().unwrap().len(), 5);

        let tmp_dir = std::env::temp_dir().join(format!("mrarch-ai-mcp-{}", std::process::id()));
        let save_path = tmp_dir.join("pavilion.mrarch.json");
        let path_str = save_path.to_string_lossy().into_owned();
        call(18, "project_save", json!({"path": path_str}));

        let mut fresh = McpSession::default();
        complete_handshake(&mut fresh);
        let load_resp = send_rpc(
            &mut fresh,
            json!({
                "jsonrpc": "2.0",
                "id": 19,
                "method": "tools/call",
                "params": { "name": "project_load", "arguments": { "path": path_str } }
            }),
        );
        assert_eq!(load_resp["result"]["isError"], false);
        assert_eq!(fresh.doc.elements.len(), session.doc.elements.len());
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    struct MockCliExtensions {
        calls: usize,
    }

    impl McpExtensionHost for MockCliExtensions {
        fn extra_tools(&self) -> Vec<McpToolDef> {
            vec![
                McpToolDef::new(
                    "graph_evaluate",
                    "Evaluate .archgraph.json",
                    json!({"type": "object"}),
                ),
                McpToolDef::new(
                    "render_npr",
                    "Render 64px NPR PNG/SVG",
                    json!({"type": "object"}),
                ),
                McpToolDef::new("export_dxf", "Export AC1015 DXF", json!({"type": "object"})),
                McpToolDef::new(
                    "bim_schedule",
                    "Generate BIM CSV/IFC takeoff",
                    json!({"type": "object"}),
                ),
            ]
        }

        fn call_tool(
            &mut self,
            name: &str,
            args: Value,
            doc: &mut Document,
        ) -> Option<Result<Value, McpToolError>> {
            match name {
                "bim_schedule" => {
                    self.calls += 1;
                    Some(Ok(json!({
                        "tool": "bim_schedule",
                        "elements": doc.elements.len(),
                        "calls": self.calls,
                    })))
                }
                "render_npr" => {
                    let w = args.get("width").and_then(Value::as_u64).unwrap_or(1024);
                    if w % 64 != 0 {
                        // Mutate doc before failing to verify automatic rollback!
                        let _ = doc.alloc_element_id();
                        Some(Err(McpToolError::domain("width must be a multiple of 64")))
                    } else {
                        Some(Ok(json!({"rendered_width": w})))
                    }
                }
                "graph_evaluate" | "export_dxf" => Some(Ok(json!({"ok": true}))),
                _ => None,
            }
        }
    }

    #[test]
    fn mcp_extension_host_merges_tools_dispatches_and_rolls_back_errors() {
        let host = Box::new(MockCliExtensions { calls: 0 });
        let mut session = McpSession::with_extension(Document::new("ExtTest"), host);
        complete_handshake(&mut session);

        let list = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        );
        // 18 core + 4 CLI extension tools = 22 tools
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 22);

        let ok_call = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "bim_schedule", "arguments": {} }
            }),
        );
        assert_eq!(ok_call["result"]["isError"], false);
        assert_eq!(ok_call["result"]["structuredContent"]["calls"], 1);

        let next_id_before = session.doc.next_element_id;
        let err_call = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "render_npr", "arguments": { "width": 1000 } }
            }),
        );
        assert_eq!(err_call["result"]["isError"], true);
        assert_eq!(session.doc.next_element_id, next_id_before);
    }

    #[test]
    fn serve_reader_writer_emits_pure_line_delimited_jsonrpc_without_log_noise() {
        let mut session = McpSession::new(Document::new("StdioFraming"));
        let input_stream = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"stdio-test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
        );
        let mut out_buf: Vec<u8> = Vec::new();
        serve_reader_writer(
            &mut session,
            io::Cursor::new(input_stream.as_bytes()),
            &mut out_buf,
        )
        .unwrap();

        let stdout_text = String::from_utf8(out_buf).unwrap();
        let lines: Vec<&str> = stdout_text.lines().collect();
        // Exactly 2 response lines (notification & blank line emit nothing)
        assert_eq!(lines.len(), 2);
        let r1: Value = serde_json::from_str(lines[0]).unwrap();
        let r2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(r1["id"], 1);
        assert_eq!(r2["id"], 2);
    }

    #[test]
    fn mcp_slab_with_void_hole_computes_exact_net_gfa() {
        let mut session = McpSession::new(Document::new("AtriumSlab"));
        complete_handshake(&mut session);
        let resp = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_slab",
                    "arguments": {
                        "outer_loop": [[0.0, 0.0], [10000.0, 0.0], [10000.0, 8000.0], [0.0, 8000.0]],
                        "holes": [[[2000.0, 2000.0], [4000.0, 2000.0], [4000.0, 5000.0], [2000.0, 5000.0]]],
                        "thickness_mm": 220.0
                    }
                }
            }),
        );
        assert_eq!(resp["result"]["isError"], false);
        let gfa = resp["result"]["structuredContent"]["gross_floor_area_m2"]
            .as_f64()
            .unwrap();
        // 80.0 m^2 - 6.0 m^2 = 74.0 m^2
        assert!((gfa - 74.0).abs() < 1e-6);
    }

    #[test]
    fn mcp_voice_command_ambiguity_returns_is_error_true_without_mutating_doc() {
        let mut session = McpSession::new(Document::new("VoiceMcpGuard"));
        complete_handshake(&mut session);
        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_rect_walls",
                    "arguments": { "width_mm": 10000.0, "depth_mm": 8000.0 }
                }
            }),
        );
        let rev_before = session.doc.revision;
        let count_before = session.doc.elements.len();

        let amb = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "voice_command",
                    "arguments": { "utterance": "开一扇窗" }
                }
            }),
        );
        assert_eq!(amb["result"]["isError"], true);
        assert_eq!(session.doc.revision, rev_before);
        assert_eq!(session.doc.elements.len(), count_before);
    }

    #[test]
    fn mcp_resources_and_prompts_reject_unknown_uris_and_names_with_32602() {
        let mut session = McpSession::default();
        complete_handshake(&mut session);
        let bad_res = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "resources/read",
                "params": { "uri": "mrarch://project/does_not_exist" }
            }),
        );
        assert_eq!(bad_res["error"]["code"], -32602);

        let bad_prompt = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "prompts/get",
                "params": { "name": "nonexistent_prompt" }
            }),
        );
        assert_eq!(bad_prompt["error"]["code"], -32602);
    }

    #[test]
    fn mcp_auto_save_writes_atomic_file_on_mutating_tool_call() {
        let tmp_dir =
            std::env::temp_dir().join(format!("mrarch-ai-autosave-{}", std::process::id()));
        let proj_path = tmp_dir.join("autosave.mrarch.json");
        let mut session = McpSession::new(Document::new("AutoSaveTest"))
            .with_project_path(&proj_path)
            .with_auto_save(true);
        complete_handshake(&mut session);

        let resp = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0], "end": [5000.0, 0.0] }
                }
            }),
        );
        assert_eq!(resp["result"]["isError"], false);

        let on_disk = Document::load(&proj_path).unwrap();
        assert_eq!(on_disk.elements.len(), 1);
        assert!(on_disk.writer_nonce >= 1);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn regression_p0_6_1_and_6_2_mcp_cascade_delete_and_colgrid_2500_cap() {
        let mut session = McpSession::new(Document::new("McpDeleteAndGridCap"));
        complete_handshake(&mut session);

        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0], "end": [6000.0, 0.0] }
                }
            }),
        );
        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "bim_place_opening",
                    "arguments": { "host_wall_id": 1, "kind": "window" }
                }
            }),
        );

        let del = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "element_delete",
                    "arguments": { "ids": [1, 2] }
                }
            }),
        );
        assert_eq!(del["result"]["isError"], false, "{del}");
        assert_eq!(
            del["result"]["structuredContent"]["removed_ids"],
            json!([1, 2])
        );
        assert!(session.doc.elements.is_empty());

        let rev_before = session.doc.revision;
        let next_id_before = session.doc.next_element_id;
        let over_cap = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "bim_column_grid",
                    "arguments": {
                        "nx": 51,
                        "ny": 50,
                        "spacing_x_mm": 3000.0,
                        "spacing_y_mm": 3000.0
                    }
                }
            }),
        );
        assert_eq!(over_cap["result"]["isError"], true);
        assert_eq!(session.doc.revision, rev_before);
        assert_eq!(session.doc.next_element_id, next_id_before);
    }

    struct OverrideAndSchemaExtHost;

    impl McpExtensionHost for OverrideAndSchemaExtHost {
        fn extra_tools(&self) -> Vec<McpToolDef> {
            vec![
                McpToolDef::new(
                    "element_delete",
                    "Custom policy delete override",
                    json!({"type": "object"}),
                ),
                McpToolDef::new(
                    "ext_typed_tool",
                    "Tests -32602 and array payload",
                    json!({"type": "object"}),
                ),
            ]
        }

        fn call_tool(
            &mut self,
            name: &str,
            args: Value,
            doc: &mut Document,
        ) -> Option<Result<Value, McpToolError>> {
            match name {
                "element_delete" => {
                    if args.get("delegate_core").and_then(Value::as_bool) == Some(true) {
                        // Mutate before returning None to prove unhandled probes roll back cleanly
                        let _ = doc.alloc_element_id();
                        return None;
                    }
                    Some(Ok(json!({"intercepted_by_extension": true})))
                }
                "ext_typed_tool" => {
                    let Some(mode) = args.get("mode").and_then(Value::as_str) else {
                        let _ = doc.alloc_element_id();
                        return Some(Err(McpToolError::invalid_params(
                            "missing required string 'mode'",
                        )));
                    };
                    if mode == "array" {
                        Some(Ok(json!([1, 2])))
                    } else {
                        Some(Ok(json!({"mode": mode})))
                    }
                }
                _ => None,
            }
        }
    }

    #[test]
    fn regression_p1_6_4_and_c5_extension_override_precedence_32602_and_non_object_result() {
        let mut session = McpSession::with_extension(
            Document::new("ExtPrecedence"),
            Box::new(OverrideAndSchemaExtHost),
        );
        complete_handshake(&mut session);

        // 1. Overridden core tool dispatches to extension (matching list_all_tools)
        let intercept = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "element_delete", "arguments": { "id": 999 } }
            }),
        );
        assert_eq!(intercept["result"]["isError"], false);
        assert_eq!(
            intercept["result"]["structuredContent"]["intercepted_by_extension"],
            true
        );

        // 2. Returning None falls back to core tool AND discards probe mutations
        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0], "end": [4000.0, 0.0] }
                }
            }),
        );
        let next_id_after_wall = session.doc.next_element_id;
        let fallback_del = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "element_delete",
                    "arguments": { "id": 1, "delegate_core": true }
                }
            }),
        );
        assert_eq!(fallback_del["result"]["isError"], false);
        assert!(session.doc.elements.is_empty());
        assert_eq!(session.doc.next_element_id, next_id_after_wall);

        // 3. McpToolError::InvalidParams returns JSON-RPC -32602 with rollback
        let bad_ext = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "ext_typed_tool", "arguments": {} }
            }),
        );
        assert_eq!(bad_ext["error"]["code"], -32602);
        assert_eq!(session.doc.next_element_id, next_id_after_wall);

        // 4. Non-object extension payload omits structuredContent while returning text
        let arr_ext = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "ext_typed_tool", "arguments": { "mode": "array" } }
            }),
        );
        assert_eq!(arr_ext["result"]["isError"], false);
        assert!(arr_ext["result"].get("structuredContent").is_none());
        assert_eq!(arr_ext["result"]["content"][0]["text"], "[1,2]");
    }

    #[test]
    fn regression_p1_6_4_and_c3_auto_save_failure_rolls_back_doc_cursor_and_load_skips_resave() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "mrarch-ai-autosave-rollback-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // Blocker regular file so child path `blocker/impossible.mrarch.json` guaranteed fails auto-save
        let blocker = tmp_dir.join("regular_file");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let impossible_path = blocker.join("impossible.mrarch.json");

        let mut session = McpSession::new(Document::new("AutoSaveRollback"))
            .with_project_path(&impossible_path)
            .with_auto_save(true);
        complete_handshake(&mut session);
        let baseline_json = serde_json::to_string(&session.doc).unwrap();

        let failed = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "rhino_command",
                    "arguments": { "command": "WA 0,0 6000,0" }
                }
            }),
        );
        assert_eq!(failed["result"]["isError"], true);
        assert_eq!(failed["result"]["structuredContent"]["revision"], 0);
        assert_eq!(failed["result"]["structuredContent"]["total_elements"], 0);

        // Document, undo stack, writer_nonce, next_element_id, and Rhino cursor must ALL be untouched
        assert!(session.doc.elements.is_empty());
        assert_eq!(session.doc.revision, 0);
        assert_eq!(session.doc.next_element_id, 1);
        assert_eq!(session.doc.writer_nonce, 0);
        assert_eq!(session.rhino_executor.last_point(), Vec2d::ZERO);
        assert!(session.doc.undo().is_err());
        assert_eq!(serde_json::to_string(&session.doc).unwrap(), baseline_json);

        // Point project_path to a valid file: retry now starts cleanly from (0, 0) with ID #1
        let good_path = tmp_dir.join("good.mrarch.json");
        session.project_path = Some(good_path.clone());
        let retry = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "rhino_command",
                    "arguments": { "command": "WA @0,0 @6000,0" }
                }
            }),
        );
        assert_eq!(retry["result"]["isError"], false);
        assert_eq!(
            retry["result"]["structuredContent"]["added_ids"],
            json!([1])
        );

        // `project_load` into a fresh auto_save session must NOT rewrite the loaded file
        let saved_doc = Document::load(&good_path).unwrap();
        let saved_nonce = saved_doc.writer_nonce;
        let mut loader_session = McpSession::default().with_auto_save(true);
        complete_handshake(&mut loader_session);
        let load_res = send_rpc(
            &mut loader_session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "project_load",
                    "arguments": { "path": good_path.to_string_lossy() }
                }
            }),
        );
        assert_eq!(load_res["result"]["isError"], false);
        let after_load_disk = Document::load(&good_path).unwrap();
        assert_eq!(after_load_disk.writer_nonce, saved_nonce);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn regression_p1_c4_and_c10_strict_mcp_id_handshake_null_args_and_invalid_utf8_recovery() {
        let mut session = McpSession::default();

        // 1. Null and fractional request IDs must return -32600
        let null_id = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
        );
        assert_eq!(null_id["error"]["code"], -32600);

        let float_id = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 1.5, "method": "ping"}),
        );
        assert_eq!(float_id["error"]["code"], -32600);

        // 2. ping works before initialize, but premature notifications/initialized is ignored
        let pre_ping = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        );
        assert_eq!(pre_ping["result"], json!({}));

        assert!(handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        assert!(!session.client_ready);

        // Operational tool call before handshake must return -32600 without mutating doc
        let pre_call = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "bim_create_wall",
                    "arguments": { "start": [0.0, 0.0], "end": [5000.0, 0.0] }
                }
            }),
        );
        assert_eq!(pre_call["error"]["code"], -32600);
        assert!(session.doc.elements.is_empty());

        // 3. Empty/incomplete initialize params return -32602; unknown version negotiates fallback
        let bad_init = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {}}),
        );
        assert_eq!(bad_init["error"]["code"], -32602);
        assert!(!session.initialized);

        let fallback_init = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2099-01-01",
                    "capabilities": {},
                    "clientInfo": { "name": "future-client", "version": "9.0" }
                }
            }),
        );
        assert_eq!(fallback_init["result"]["protocolVersion"], "2025-06-18");

        // Still blocked until notifications/initialized arrives
        let mid_call = send_rpc(
            &mut session,
            json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list"}),
        );
        assert_eq!(mid_call["error"]["code"], -32600);

        handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(session.client_ready);

        // 4. Explicit `arguments: null` in tools/call returns -32602
        let null_args = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "project_inspect", "arguments": null }
            }),
        );
        assert_eq!(null_args["error"]["code"], -32602);

        // 5. Invalid UTF-8 line in serve_reader_writer emits -32700 and continues to next frame
        let mut raw_stream: Vec<u8> = vec![0xFF, 0xFE, b'\n'];
        raw_stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);
        raw_stream.push(b'\n');

        let mut out_buf = Vec::new();
        serve_reader_writer(&mut session, io::Cursor::new(raw_stream), &mut out_buf).unwrap();
        let out_str = String::from_utf8(out_buf).unwrap();
        let lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(lines.len(), 2);
        let err_frame: Value = serde_json::from_str(lines[0]).unwrap();
        let ping_frame: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(err_frame["error"]["code"], -32700);
        assert_eq!(ping_frame["id"], 7);
        assert_eq!(ping_frame["result"], json!({}));
    }

    #[test]
    fn regression_p1_c8_c9_and_p2_6_8_multi_step_undo_direct_solid_summary_and_transform_checks() {
        let mut session = McpSession::new(Document::new("McpInspectUndoTransform"));
        complete_handshake(&mut session);

        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "direct_box",
                    "arguments": { "width_mm": 1000.0, "depth_mm": 2000.0, "height_mm": 3000.0 }
                }
            }),
        );
        send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "rhino_command",
                    "arguments": { "command": "COL 0,0 w=600mm d=300mm" }
                }
            }),
        );

        // project_inspect summarizes DirectSolid mesh by default instead of duplicating vertex arrays
        let inspect = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "project_inspect", "arguments": { "category": "DirectSolid" } }
            }),
        );
        let ds_el = &inspect["result"]["structuredContent"]["elements"][0];
        assert!(ds_el.get("mesh").is_none());
        assert_eq!(ds_el["mesh_summary"]["triangle_count"], 12);

        // Non-90° rotation on rectangular column #2 returns isError: true
        let bad_rot = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "element_transform",
                    "arguments": { "id": 2, "rotate_deg": 45.0 }
                }
            }),
        );
        assert_eq!(bad_rot["result"]["isError"], true);

        // Multi-step undo (steps: 2) reports net removed_ids [1, 2]
        let undo2 = send_rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "history_undo_redo",
                    "arguments": { "action": "undo", "steps": 2 }
                }
            }),
        );
        assert_eq!(undo2["result"]["isError"], false);
        assert_eq!(
            undo2["result"]["structuredContent"]["removed_ids"],
            json!([1, 2])
        );
    }
}
