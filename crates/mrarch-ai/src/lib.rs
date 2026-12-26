//! AI-native frontends for **Mr.Arch** (`Projects · 2026.10`):
//! - [`rhino_cmd`]: Case-insensitive Rhino command-line & alias parser (`WA`, `REC`, `WIN`, `DR`,
//!   `ARCH`, `SL`, `SLPOLY`, `COL`, `COLGRID`, `RF`, `ST`, `RM`, `BOX`, `M`, `RO`, `DEL`, `SEL`,
//!   `SEC`, `STORY`, `UNDO`, `REDO`) with `@dx,dy` relative & `@len<deg` polar coordinates and autocomplete.
//! - [`voice`]: UTF-8-safe bilingual (ZH/EN) "Point & Speak" voice engine with Mandarin numeral
//!   normalization, deictic/cardinal context binding, zero-guess clarification turns, and shell-safe TTS/STT adapters.
//! - [`mcp`]: Strict MCP `2025-06-18` / `2024-11-05` JSON-RPC 2.0 server with 18 core typed tools
//!   and pluggable [`McpExtensionHost`] dispatch.

pub mod mcp;
pub mod rhino_cmd;
pub mod voice;

pub use mcp::{
    core_tool_catalog, handle_jsonrpc_message, serve_reader_writer, serve_stdio, McpExtensionHost,
    McpSession, McpToolDef, McpToolError, JSONRPC_INTERNAL_ERROR, JSONRPC_INVALID_PARAMS,
    JSONRPC_INVALID_REQUEST, JSONRPC_METHOD_NOT_FOUND, JSONRPC_PARSE_ERROR,
    MCP_PROTOCOL_VERSION_2024, MCP_PROTOCOL_VERSION_2025,
};
pub use rhino_cmd::{
    execute_rhino_command, parse_coord_2d, parse_coord_3d, suggest_commands, CommandHint,
    RhinoCmdError, RhinoCommandExecutor, MAX_COLUMN_GRID_COUNT,
};
pub use voice::{
    execute_voice_transcript, extract_length_mm, mac_say_args, parse_and_execute_voice,
    parse_chinese_number, VoiceExecutionResult, VoiceTranscript, WhisperAdapterConfig,
};
