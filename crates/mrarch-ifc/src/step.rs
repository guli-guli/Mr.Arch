//! ISO 10303-21 STEP lexer, recursive `#id` entity parser, and `\X2\...\X0\`
//! Unicode string encoder/decoder.

use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum IfcError {
    #[error("Missing ISO-10303-21 header signature")]
    MissingMagic,
    #[error("Unsupported or missing IFC schema: '{0}' (expected IFC4 or IFC2X3)")]
    UnsupportedSchema(String),
    #[error("STEP syntax error near byte {offset}: {message}")]
    Syntax { offset: usize, message: String },
    #[error("Dangling STEP entity reference #{target} referenced by #{from_entity}")]
    DanglingEntityRef { from_entity: u64, target: u64 },
    #[error("Cyclic or excessively deep IfcLocalPlacement chain at #{0}")]
    CyclicPlacement(u64),
    #[error("Invalid STEP string escape: {0}")]
    InvalidStringEscape(String),
    #[error("Core document error: {0}")]
    Core(#[from] mrarch_core::CoreError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfcSchema {
    Ifc4,
    Ifc2x3,
    Ifc4x3,
}

impl IfcSchema {
    pub fn from_name(raw: &str) -> Result<Self, IfcError> {
        let up = raw.trim().to_ascii_uppercase();
        if up == "IFC4" {
            Ok(Self::Ifc4)
        } else if up.starts_with("IFC2X3") || up.starts_with("IFC2X2") {
            Ok(Self::Ifc2x3)
        } else if up.starts_with("IFC4X") {
            Ok(Self::Ifc4x3)
        } else {
            Err(IfcError::UnsupportedSchema(raw.to_string()))
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepValue {
    /// `$`
    Null,
    /// `*`
    Derived,
    /// `#123`
    EntityRef(u64),
    /// Signed integer literal (`42`, `-1`)
    Integer(i64),
    /// Floating-point literal (`3300.`, `1.0E-5`)
    Float(f64),
    /// Decoded UTF-8 string (`'...'`)
    String(String),
    /// Enumeration literal without dots (`MILLI` from `.MILLI.`, `T` from `.T.`)
    Enum(String),
    /// Inline typed select value (`IFCBOOLEAN(.T.)`, `IFCLABEL('Wall')`, `IFCREAL(22.)`)
    Typed(String, Box<StepValue>),
    /// Parenthesized tuple/list (`(...)`)
    List(Vec<StepValue>),
}

impl StepValue {
    pub fn as_ref_id(&self) -> Option<u64> {
        match self {
            StepValue::EntityRef(id) => Some(*id),
            StepValue::Typed(_, inner) => inner.as_ref_id(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            StepValue::Float(v) => Some(*v),
            StepValue::Integer(i) => Some(*i as f64),
            StepValue::Typed(_, inner) => inner.as_f64(),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            StepValue::Integer(i) => Some(*i),
            StepValue::Float(v) => Some(v.round() as i64),
            StepValue::Typed(_, inner) => inner.as_i64(),
            _ => None,
        }
    }

    /// Strict integer extraction (rejects floats, strings, and nulls).
    pub fn as_strict_i64(&self) -> Option<i64> {
        match self {
            StepValue::Integer(i) => Some(*i),
            StepValue::Typed(_, inner) => inner.as_strict_i64(),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            StepValue::String(s) => Some(s.as_str()),
            StepValue::Typed(_, inner) => inner.as_str(),
            _ => None,
        }
    }

    pub fn as_enum(&self) -> Option<&str> {
        match self {
            StepValue::Enum(s) => Some(s.as_str()),
            StepValue::Typed(_, inner) => inner.as_enum(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.as_enum()? {
            "T" | "TRUE" => Some(true),
            "F" | "FALSE" => Some(false),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[StepValue]> {
        match self {
            StepValue::List(items) => Some(items.as_slice()),
            StepValue::Typed(_, inner) => inner.as_list(),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, StepValue::Null)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepEntity {
    pub id: u64,
    /// Uppercase IFC entity name (e.g. `"IFCWALL"`, `"IFCEXTRUDEDAREASOLID"`).
    pub name: String,
    pub attrs: Vec<StepValue>,
}

impl StepEntity {
    pub fn attr(&self, idx: usize) -> Option<&StepValue> {
        self.attrs.get(idx)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepHeader {
    pub schema: IfcSchema,
    pub raw_schema: String,
    pub file_name: Option<String>,
    pub author: Option<String>,
    pub organization: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepFile {
    pub header: StepHeader,
    pub entities: BTreeMap<u64, StepEntity>,
}

impl StepFile {
    pub fn get(&self, id: u64) -> Option<&StepEntity> {
        self.entities.get(&id)
    }

    pub fn resolve<'a>(&'a self, val: &StepValue) -> Option<&'a StepEntity> {
        self.entities.get(&val.as_ref_id()?)
    }

    /// Checks every `#target` inside `DATA;` and returns the first dangling `(from_id, target_id)`.
    pub fn find_dangling_ref(&self) -> Option<(u64, u64)> {
        for (&eid, ent) in &self.entities {
            for attr in &ent.attrs {
                if let Some(missing) = self.find_missing_in_value(attr) {
                    return Some((eid, missing));
                }
            }
        }
        None
    }

    fn find_missing_in_value(&self, val: &StepValue) -> Option<u64> {
        match val {
            StepValue::EntityRef(target) => {
                (!self.entities.contains_key(target)).then_some(*target)
            }
            StepValue::Typed(_, inner) => self.find_missing_in_value(inner),
            StepValue::List(items) => items.iter().find_map(|v| self.find_missing_in_value(v)),
            _ => None,
        }
    }
}

/// Encodes UTF-8 string content into ISO 10303-21 STEP string body (without outer quotes):
/// - `'` -> `''`
/// - `\` -> `\\`
/// - Printable ASCII `0x20..=0x7E` -> literal
/// - Non-ASCII / Unicode (including CJK like `茶室` and `岚·建筑设计`) -> `\X2\XXXX...\X0\` UTF-16BE hex.
pub fn encode_step_string_content(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut in_x2 = false;

    for ch in s.chars() {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            if in_x2 {
                out.push_str("\\X0\\");
                in_x2 = false;
            }
            if ch == '\'' {
                out.push_str("''");
            } else if ch == '\\' {
                out.push_str("\\\\");
            } else {
                out.push(ch);
            }
        } else {
            if !in_x2 {
                out.push_str("\\X2\\");
                in_x2 = true;
            }
            let mut utf16_buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut utf16_buf) {
                use std::fmt::Write;
                let _ = write!(&mut out, "{:04X}", *unit);
            }
        }
    }

    if in_x2 {
        out.push_str("\\X0\\");
    }
    out
}

/// Encodes a UTF-8 string as a quoted ISO 10303-21 STEP string literal (`'...'`).
pub fn encode_step_string(s: &str) -> String {
    let content = encode_step_string_content(s);
    let mut quoted = String::with_capacity(content.len() + 2);
    quoted.push('\'');
    quoted.push_str(&content);
    quoted.push('\'');
    quoted
}

/// Decodes an ISO 10303-21 STEP string (accepting either a `'...'`-quoted literal with `''`
/// escapes or an unquoted content body with `\X2\...\X0\`, `\X4\...\X0\`, `\X\HH`, `\S\c`, `\\`).
pub fn decode_step_string(input: &str) -> Result<String, IfcError> {
    let unquoted = if input.len() >= 2 && input.starts_with('\'') && input.ends_with('\'') {
        let inner = &input[1..input.len() - 1];
        let mut collapsed = String::with_capacity(inner.len());
        let mut chars = inner.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\'' && chars.peek() == Some(&'\'') {
                let _ = chars.next();
                collapsed.push('\'');
            } else {
                collapsed.push(ch);
            }
        }
        collapsed
    } else {
        input.to_string()
    };

    decode_step_escapes(&unquoted)
}

fn decode_step_escapes(raw: &str) -> Result<String, IfcError> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch != '\\' {
            out.push(ch);
            i += 1;
            continue;
        }

        if i + 1 >= chars.len() {
            out.push('\\');
            break;
        }

        match chars[i + 1] {
            '\\' => {
                out.push('\\');
                i += 2;
            }
            'N' if chars.get(i + 2) == Some(&'\\') => {
                out.push('\n');
                i += 3;
            }
            'S' if chars.get(i + 2) == Some(&'\\') => {
                let Some(&c) = chars.get(i + 3) else {
                    return Err(IfcError::InvalidStringEscape(
                        "truncated \\S\\ escape".into(),
                    ));
                };
                let shifted = char::from_u32((c as u32).wrapping_add(128)).unwrap_or(c);
                out.push(shifted);
                i += 4;
            }
            'X' if chars.get(i + 2) == Some(&'\\') => {
                if i + 5 > chars.len() {
                    return Err(IfcError::InvalidStringEscape(
                        "truncated \\X\\HH escape".into(),
                    ));
                }
                let hex: String = chars[i + 3..i + 5].iter().collect();
                let byte = u8::from_str_radix(&hex, 16).map_err(|_| {
                    IfcError::InvalidStringEscape(format!("invalid \\X\\ hex '{hex}'"))
                })?;
                out.push(char::from(byte));
                i += 5;
            }
            'X' if chars.get(i + 2) == Some(&'2') && chars.get(i + 3) == Some(&'\\') => {
                i += 4;
                let mut hex_digits = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\\'
                        && chars.get(i + 1) == Some(&'X')
                        && chars.get(i + 2) == Some(&'0')
                        && chars.get(i + 3) == Some(&'\\')
                    {
                        i += 4;
                        closed = true;
                        break;
                    }
                    if !chars[i].is_whitespace() {
                        hex_digits.push(chars[i]);
                    }
                    i += 1;
                }
                if !closed || !hex_digits.len().is_multiple_of(4) {
                    return Err(IfcError::InvalidStringEscape(format!(
                        "malformed \\X2\\ sequence '{hex_digits}'"
                    )));
                }
                let mut u16_units = Vec::with_capacity(hex_digits.len() / 4);
                let hex_bytes = hex_digits.as_bytes();
                for chunk in hex_bytes.as_chunks::<4>().0 {
                    let s = std::str::from_utf8(chunk).map_err(|_| {
                        IfcError::InvalidStringEscape("non-ASCII hex in \\X2\\".into())
                    })?;
                    let unit = u16::from_str_radix(s, 16).map_err(|_| {
                        IfcError::InvalidStringEscape(format!("invalid \\X2\\ hex '{s}'"))
                    })?;
                    u16_units.push(unit);
                }
                for decoded in char::decode_utf16(u16_units) {
                    let c = decoded.map_err(|_| {
                        IfcError::InvalidStringEscape("unpaired UTF-16 surrogate in \\X2\\".into())
                    })?;
                    out.push(c);
                }
            }
            'X' if chars.get(i + 2) == Some(&'4') && chars.get(i + 3) == Some(&'\\') => {
                i += 4;
                let mut hex_digits = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\\'
                        && chars.get(i + 1) == Some(&'X')
                        && chars.get(i + 2) == Some(&'0')
                        && chars.get(i + 3) == Some(&'\\')
                    {
                        i += 4;
                        closed = true;
                        break;
                    }
                    if !chars[i].is_whitespace() {
                        hex_digits.push(chars[i]);
                    }
                    i += 1;
                }
                if !closed || !hex_digits.len().is_multiple_of(8) {
                    return Err(IfcError::InvalidStringEscape(format!(
                        "malformed \\X4\\ sequence '{hex_digits}'"
                    )));
                }
                for chunk in hex_digits.as_bytes().as_chunks::<8>().0 {
                    let s = std::str::from_utf8(chunk).map_err(|_| {
                        IfcError::InvalidStringEscape("non-ASCII hex in \\X4\\".into())
                    })?;
                    let cp = u32::from_str_radix(s, 16).map_err(|_| {
                        IfcError::InvalidStringEscape(format!("invalid \\X4\\ hex '{s}'"))
                    })?;
                    let c = char::from_u32(cp).ok_or_else(|| {
                        IfcError::InvalidStringEscape(format!("invalid code point U+{cp:X}"))
                    })?;
                    out.push(c);
                }
            }
            _ => {
                out.push('\\');
                i += 1;
            }
        }
    }

    Ok(out)
}

struct StepCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StepCursor<'a> {
    fn new(src: &'a str) -> Self {
        let trimmed = src.strip_prefix('\u{FEFF}').unwrap_or(src);
        Self {
            src: trimmed,
            bytes: trimmed.as_bytes(),
            pos: 0,
        }
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, IfcError> {
        Err(IfcError::Syntax {
            offset: self.pos,
            message: msg.into(),
        })
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), IfcError> {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'*'
            {
                let start = self.pos;
                self.pos += 2;
                let mut closed = false;
                while self.pos + 1 < self.bytes.len() {
                    if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                        self.pos += 2;
                        closed = true;
                        break;
                    }
                    self.pos += 1;
                }
                if !closed {
                    return Err(IfcError::Syntax {
                        offset: start,
                        message: "unterminated /* ... */ comment".into(),
                    });
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn peek_byte(&mut self) -> Result<Option<u8>, IfcError> {
        self.skip_ws_and_comments()?;
        Ok(self.bytes.get(self.pos).copied())
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), IfcError> {
        self.skip_ws_and_comments()?;
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => self.err(format!(
                "expected '{}', found '{}'",
                expected as char, b as char
            )),
            None => self.err(format!(
                "unexpected EOF while expecting '{}'",
                expected as char
            )),
        }
    }

    fn read_ident(&mut self) -> Result<String, IfcError> {
        self.skip_ws_and_comments()?;
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return self.err("expected identifier");
        }
        Ok(self.src[start..self.pos].to_ascii_uppercase())
    }

    fn read_u64(&mut self) -> Result<u64, IfcError> {
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return self.err("expected entity ID digits after '#'");
        }
        self.src[start..self.pos]
            .parse::<u64>()
            .map_err(|e| IfcError::Syntax {
                offset: start,
                message: format!("invalid entity ID: {e}"),
            })
    }

    fn read_string(&mut self) -> Result<String, IfcError> {
        self.skip_ws_and_comments()?;
        let start = self.pos;
        if self.bytes.get(self.pos) != Some(&b'\'') {
            return self.err("expected opening single quote for STEP string");
        }
        self.pos += 1;
        let mut raw_body = String::new();
        let mut iter = self.src[self.pos..].char_indices().peekable();
        let mut end_offset = None;

        while let Some((rel_idx, ch)) = iter.next() {
            if ch == '\'' {
                if let Some(&(_, '\'')) = iter.peek() {
                    let _ = iter.next();
                    raw_body.push('\'');
                } else {
                    end_offset = Some(self.pos + rel_idx + 1);
                    break;
                }
            } else if ch == '\r' || ch == '\n' {
                // ISO 10303-21 ignores raw physical line breaks inside long string tokens
                continue;
            } else {
                raw_body.push(ch);
            }
        }

        let Some(new_pos) = end_offset else {
            return Err(IfcError::Syntax {
                offset: start,
                message: "unterminated STEP string literal".into(),
            });
        };
        self.pos = new_pos;
        decode_step_escapes(&raw_body)
    }

    fn read_enum(&mut self) -> Result<String, IfcError> {
        self.expect_byte(b'.')?;
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'.' {
            let b = self.bytes[self.pos];
            if !(b.is_ascii_alphanumeric() || b == b'_') {
                return self.err("invalid character inside STEP enumeration");
            }
            self.pos += 1;
        }
        let val = self.src[start..self.pos].to_ascii_uppercase();
        self.expect_byte(b'.')?;
        Ok(val)
    }

    fn read_number(&mut self) -> Result<StepValue, IfcError> {
        let start = self.pos;
        if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
            self.pos += 1;
        }
        let mut is_float = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }

        let token = &self.src[start..self.pos];
        if is_float {
            let v = token.parse::<f64>().map_err(|e| IfcError::Syntax {
                offset: start,
                message: format!("invalid STEP float '{token}': {e}"),
            })?;
            Ok(StepValue::Float(v))
        } else {
            let i = token.parse::<i64>().map_err(|e| IfcError::Syntax {
                offset: start,
                message: format!("invalid STEP integer '{token}': {e}"),
            })?;
            Ok(StepValue::Integer(i))
        }
    }

    fn read_list(&mut self) -> Result<Vec<StepValue>, IfcError> {
        self.expect_byte(b'(')?;
        let mut items = Vec::new();
        if self.peek_byte()? == Some(b')') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.read_value()?);
            match self.peek_byte()? {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b')') => {
                    self.pos += 1;
                    break;
                }
                Some(other) => {
                    return self.err(format!(
                        "expected ',' or ')' in STEP list, found '{}'",
                        other as char
                    ));
                }
                None => return self.err("unterminated STEP list"),
            }
        }
        Ok(items)
    }

    fn read_value(&mut self) -> Result<StepValue, IfcError> {
        let Some(b) = self.peek_byte()? else {
            return self.err("unexpected EOF while reading STEP value");
        };
        match b {
            b'$' => {
                self.pos += 1;
                Ok(StepValue::Null)
            }
            b'*' => {
                self.pos += 1;
                Ok(StepValue::Derived)
            }
            b'#' => {
                self.pos += 1;
                let id = self.read_u64()?;
                Ok(StepValue::EntityRef(id))
            }
            b'\'' => Ok(StepValue::String(self.read_string()?)),
            b'(' => Ok(StepValue::List(self.read_list()?)),
            b'.' => {
                // Distinguish `.5` float from `.ENUM.`
                if self
                    .bytes
                    .get(self.pos + 1)
                    .is_some_and(|c| c.is_ascii_digit())
                {
                    self.read_number()
                } else {
                    Ok(StepValue::Enum(self.read_enum()?))
                }
            }
            b'+' | b'-' | b'0'..=b'9' => self.read_number(),
            c if c.is_ascii_alphabetic() => {
                let type_name = self.read_ident()?;
                self.expect_byte(b'(')?;
                let inner = if self.peek_byte()? == Some(b')') {
                    self.pos += 1;
                    StepValue::Null
                } else {
                    let v = self.read_value()?;
                    self.expect_byte(b')')?;
                    v
                };
                Ok(StepValue::Typed(type_name, Box::new(inner)))
            }
            other => self.err(format!("unexpected STEP token byte '{}'", other as char)),
        }
    }
}

/// Parses a complete ISO 10303-21 STEP `.ifc` document (`IFC4` or `IFC2X3`) and validates
/// all internal `#id` entity references.
pub fn parse_step_file(step_text: &str) -> Result<StepFile, IfcError> {
    let mut cur = StepCursor::new(step_text);
    cur.skip_ws_and_comments()?;
    let magic = cur.read_ident().map_err(|_| IfcError::MissingMagic)?;
    if magic != "ISO-10303-21" {
        return Err(IfcError::MissingMagic);
    }
    cur.expect_byte(b';')?;

    let mut raw_schema = String::new();
    let mut file_name = None;
    let mut author = None;
    let mut organization = None;
    let mut entities = BTreeMap::new();
    let mut saw_end_terminator = false;

    while let Some(b) = cur.peek_byte()? {
        if !b.is_ascii_alphabetic() {
            return cur.err("expected STEP section keyword");
        }
        let section = cur.read_ident()?;
        if section == "END-ISO-10303-21" {
            cur.expect_byte(b';')?;
            saw_end_terminator = true;
            break;
        }
        cur.expect_byte(b';')?;

        match section.as_str() {
            "HEADER" => loop {
                let kw = cur.read_ident()?;
                if kw == "ENDSEC" {
                    cur.expect_byte(b';')?;
                    break;
                }
                let args = cur.read_list()?;
                cur.expect_byte(b';')?;
                match kw.as_str() {
                    "FILE_SCHEMA" => {
                        if let Some(list) = args.first().and_then(StepValue::as_list) {
                            if let Some(s) = list.first().and_then(StepValue::as_str) {
                                raw_schema = s.to_string();
                            }
                        }
                    }
                    "FILE_NAME" => {
                        file_name = args
                            .first()
                            .and_then(StepValue::as_str)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string);
                        author = args
                            .get(2)
                            .and_then(StepValue::as_list)
                            .and_then(|l| l.first())
                            .and_then(StepValue::as_str)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string);
                        organization = args
                            .get(3)
                            .and_then(StepValue::as_list)
                            .and_then(|l| l.first())
                            .and_then(StepValue::as_str)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string);
                    }
                    _ => {}
                }
            },
            "DATA" => loop {
                match cur.peek_byte()? {
                    Some(b'#') => {
                        let id_offset = cur.pos;
                        cur.pos += 1;
                        let id = cur.read_u64()?;
                        if entities.contains_key(&id) {
                            return Err(IfcError::Syntax {
                                offset: id_offset,
                                message: format!("duplicate STEP entity definition #{id}"),
                            });
                        }
                        cur.expect_byte(b'=')?;
                        if cur.peek_byte()? == Some(b'(') {
                            // Complex STEP entity instance `#id = (TYPE_A(...) TYPE_B(...));`
                            cur.pos += 1;
                            let first_name = cur.read_ident()?;
                            let mut combined_attrs = cur.read_list()?;
                            while cur.peek_byte()? != Some(b')') {
                                let _sub_name = cur.read_ident()?;
                                let sub_attrs = cur.read_list()?;
                                combined_attrs.extend(sub_attrs);
                            }
                            cur.expect_byte(b')')?;
                            cur.expect_byte(b';')?;
                            entities.insert(
                                id,
                                StepEntity {
                                    id,
                                    name: first_name,
                                    attrs: combined_attrs,
                                },
                            );
                        } else {
                            let name = cur.read_ident()?;
                            let attrs = cur.read_list()?;
                            cur.expect_byte(b';')?;
                            entities.insert(id, StepEntity { id, name, attrs });
                        }
                    }
                    Some(_) => {
                        let kw = cur.read_ident()?;
                        if kw == "ENDSEC" {
                            cur.expect_byte(b';')?;
                            break;
                        }
                        return cur
                            .err(format!("unexpected identifier '{kw}' inside DATA section"));
                    }
                    None => return cur.err("unexpected EOF inside DATA section"),
                }
            },
            _ => {
                // Skip unknown auxiliary STEP sections until `ENDSEC;`
                loop {
                    let Some(ch) = cur.peek_byte()? else {
                        return cur.err("unterminated STEP section");
                    };
                    if ch.is_ascii_alphabetic() {
                        let kw = cur.read_ident()?;
                        if kw == "ENDSEC" {
                            cur.expect_byte(b';')?;
                            break;
                        }
                    } else {
                        cur.pos += 1;
                    }
                }
            }
        }
    }

    if !saw_end_terminator {
        return cur.err("missing END-ISO-10303-21; terminator");
    }
    if cur.peek_byte()?.is_some() {
        return cur.err("unexpected trailing non-comment content after END-ISO-10303-21;");
    }

    let schema = IfcSchema::from_name(&raw_schema)?;
    let step_file = StepFile {
        header: StepHeader {
            schema,
            raw_schema,
            file_name,
            author,
            organization,
        },
        entities,
    };

    if let Some((from_entity, target)) = step_file.find_dangling_ref() {
        return Err(IfcError::DanglingEntityRef {
            from_entity,
            target,
        });
    }

    Ok(step_file)
}
