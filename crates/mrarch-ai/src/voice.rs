//! Bilingual (ZH/EN) "Point & Speak" Voice Interaction Engine.
//!
//! Strict UTF-8 safety guarantee: every scanner, tokenizer, and substring check in this
//! module operates exclusively on `.char_indices()`, `.chars()`, and `&[char]` buffers —
//! with **zero** raw `&str[a..b]` byte slicing anywhere.

use crate::nurbs_geom::build_nurbs_vault_surface;
use crate::rhino_cmd::{
    build_cascade_safe_delete_op, build_rect_walls_batch, diff_elements_report,
    validate_column_grid_dims, RectWallsSpec, MAX_COLUMN_GRID_COUNT,
};
use mrarch_core::{
    BimElement, DeltaReport, Document, ElementCategory, ElementId, Op, OpeningKind, Plane3d,
    RoofKind, SectionPlane, Vec2d, Vec3d, WallJustification,
};
use serde::{Deserialize, Serialize};

/// Result of parsing and executing a bilingual voice utterance against a [`Document`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceExecutionResult {
    pub utterance: String,
    pub intent_summary: String,
    pub executed: bool,
    pub delta_report: Option<DeltaReport>,
    pub clarification_question: Option<String>,
    pub warnings: Vec<String>,
}

impl VoiceExecutionResult {
    fn executed(utterance: &str, intent_summary: impl Into<String>, report: DeltaReport) -> Self {
        let warnings = report.warnings.clone();
        Self {
            utterance: utterance.to_string(),
            intent_summary: intent_summary.into(),
            executed: true,
            delta_report: Some(report),
            clarification_question: None,
            warnings,
        }
    }

    fn clarify(
        utterance: &str,
        intent_summary: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            utterance: utterance.to_string(),
            intent_summary: intent_summary.into(),
            executed: false,
            delta_report: None,
            clarification_question: Some(question.into()),
            warnings: Vec::new(),
        }
    }

    fn rejected(
        utterance: &str,
        intent_summary: impl Into<String>,
        warning: impl Into<String>,
    ) -> Self {
        Self {
            utterance: utterance.to_string(),
            intent_summary: intent_summary.into(),
            executed: false,
            delta_report: None,
            clarification_question: None,
            warnings: vec![warning.into()],
        }
    }

    fn domain_error_with_clarify(
        utterance: &str,
        intent_summary: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        let msg = message.into();
        Self {
            utterance: utterance.to_string(),
            intent_summary: intent_summary.into(),
            executed: false,
            delta_report: None,
            clarification_question: Some(msg.clone()),
            warnings: vec![msg],
        }
    }
}

fn default_confidence() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

/// JSON payload bridging local macOS `whisper.cpp` / `SFSpeechRecognizer` transcripts into Mr.Arch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceTranscript {
    pub text: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default = "default_true")]
    pub is_final: bool,
    #[serde(default)]
    pub timestamp_ms: Option<u64>,
}

impl VoiceTranscript {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            language: None,
            confidence: 1.0,
            is_final: true,
            timestamp_ms: None,
        }
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Parses either a flat [`VoiceTranscript`] JSON object or `whisper.cpp` CLI `-oj` JSON output
    /// (`{"result":{"language":"zh"},"transcription":[{"text":"..."}]}`).
    pub fn from_whisper_json(raw: &str) -> Result<Self, serde_json::Error> {
        let val: serde_json::Value = serde_json::from_str(raw)?;
        if val.get("text").is_some() {
            return serde_json::from_value(val);
        }
        let segments = val
            .get("transcription")
            .or_else(|| val.get("segments"))
            .and_then(serde_json::Value::as_array);
        if let Some(arr) = segments {
            let mut combined = String::new();
            for seg in arr {
                if let Some(t) = seg.get("text").and_then(serde_json::Value::as_str) {
                    let piece = t.trim();
                    if !piece.is_empty() {
                        if !combined.is_empty() {
                            combined.push(' ');
                        }
                        combined.push_str(piece);
                    }
                }
            }
            let language = val
                .get("result")
                .and_then(|r| r.get("language"))
                .or_else(|| val.get("language"))
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string);
            return Ok(Self {
                text: combined,
                language,
                confidence: 1.0,
                is_final: true,
                timestamp_ms: None,
            });
        }
        serde_json::from_value(val)
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Executes a [`VoiceTranscript`] against `doc`, ignoring non-final streaming ASR hypotheses
/// (`!transcript.is_final`) without mutating `doc`.
pub fn execute_voice_transcript(
    doc: &mut Document,
    transcript: &VoiceTranscript,
) -> VoiceExecutionResult {
    if !transcript.is_final {
        return VoiceExecutionResult {
            utterance: transcript.text.clone(),
            intent_summary: "interim_transcript_ignored".into(),
            executed: false,
            delta_report: None,
            clarification_question: None,
            warnings: Vec::new(),
        };
    }
    parse_and_execute_voice(doc, &transcript.text)
}

/// Configuration for invoking an external local `whisper.cpp` CLI adapter on macOS/POSIX.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhisperAdapterConfig {
    pub binary_path: String,
    pub model_path: String,
    pub language: String,
    pub sample_rate_hz: u32,
    pub use_metal: bool,
    pub initial_prompt: String,
}

impl Default for WhisperAdapterConfig {
    fn default() -> Self {
        Self {
            binary_path: "whisper-cli".into(),
            model_path: "models/ggml-large-v3-turbo.bin".into(),
            language: "auto".into(),
            sample_rate_hz: 16_000,
            use_metal: true,
            initial_prompt: "墙,外墙,南墙,北墙,东墙,西墙,窗,落地窗,门,拱门,楼板,柱网,双坡屋顶,楼梯,剖切,毫米,米,Wall,Window,Door,Slab,Roof".into(),
        }
    }
}

impl WhisperAdapterConfig {
    /// Builds a shell-injection-safe discrete `argv` vector for `std::process::Command`.
    pub fn build_cli_args(&self, wav_path: &str) -> Vec<String> {
        let mut args = vec![
            "-m".to_string(),
            self.model_path.clone(),
            "-l".to_string(),
            self.language.clone(),
            "--prompt".to_string(),
            self.initial_prompt.clone(),
            "-oj".to_string(),
        ];
        if !self.use_metal {
            args.push("-ng".to_string());
        }
        args.push("-f".to_string());
        args.push(wav_path.to_string());
        args
    }
}

fn sanitize_tts_text(text: &str) -> (String, bool) {
    let mut sanitized = String::new();
    let mut has_cjk = false;

    for (_, ch) in text.char_indices() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            has_cjk = true;
        }
        if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            if matches!(ch, '\n' | '\r' | '\t') {
                sanitized.push(' ');
            }
        } else {
            sanitized.push(ch);
        }
    }

    let trimmed: String = sanitized.trim().chars().collect();
    (trimmed, has_cjk)
}

/// Builds a shell-injection-safe discrete argument vector for `/usr/bin/say`.
///
/// Never passes text through `sh -c`; strips control characters and inserts `"--"`
/// before the message operand so leading `-o` or `-f` flags in user text cannot trigger
/// file-write or file-read options in `say`.
pub fn mac_say_args(text: &str) -> Vec<String> {
    let (trimmed, has_cjk) = sanitize_tts_text(text);
    let voice = if has_cjk { "Tingting" } else { "Samantha" };

    vec![
        "-v".to_string(),
        voice.to_string(),
        "--".to_string(),
        trimmed,
    ]
}

/// Builds a cross-platform, injection-safe `(program, argv)` pair for the given target OS
/// (`"macos"`, `"windows"`, or `"linux"`):
/// - macOS: `("say", ["-v", "Tingting"|"Samantha", "--", text])`
/// - Windows: `("powershell", ["-NoProfile", "-NonInteractive", "-Command", "...System.Speech...Speak('...')"])`
///   with single-quoted literal escaping (`'` and Unicode typographic single quotes doubled, all control chars stripped).
/// - Linux / POSIX fallback: `("spd-say", ["-l", "zh"|"en", "--", text])` with `"--"` option guard.
pub fn tts_say_args_for_os(target_os: &str, text: &str) -> (&'static str, Vec<String>) {
    match target_os {
        "macos" => ("say", mac_say_args(text)),
        "windows" => {
            let (trimmed, _) = sanitize_tts_text(text);
            let mut ps_single_quoted = String::with_capacity(trimmed.len() + 8);
            for (_, ch) in trimmed.char_indices() {
                // PowerShell treats ASCII `'` and typographic single quotes `‘’‚‛` as quote delimiters!
                if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                    ps_single_quoted.push(ch);
                    ps_single_quoted.push(ch);
                } else {
                    ps_single_quoted.push(ch);
                }
            }
            let script = format!(
                "Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak('{ps_single_quoted}')"
            );
            (
                "powershell",
                vec![
                    "-NoProfile".to_string(),
                    "-NonInteractive".to_string(),
                    "-Command".to_string(),
                    script,
                ],
            )
        }
        _ => {
            let (trimmed, has_cjk) = sanitize_tts_text(text);
            let lang = if has_cjk { "zh" } else { "en" };
            (
                "spd-say",
                vec![
                    "-l".to_string(),
                    lang.to_string(),
                    "--".to_string(),
                    trimmed,
                ],
            )
        }
    }
}

/// Cross-platform TTS `(program, argv)` builder for the current host OS (`std::env::consts::OS`).
pub fn tts_say_args(text: &str) -> (&'static str, Vec<String>) {
    tts_say_args_for_os(std::env::consts::OS, text)
}

/// Normalizes full-width Unicode ASCII characters (`０`–`９`, `Ａ`–`Ｚ`, `．`, `，`) and
/// multiplication glyphs into standard characters using pure `char` iteration.
fn normalize_chars(text: &str) -> Vec<char> {
    let raw: Vec<char> = text
        .char_indices()
        .map(|(_, ch)| match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            '×' | '✕' | '✖' => 'x',
            _ => ch,
        })
        .collect();

    // Fold '。' or '．' into '.' only when flanked by digits (e.g. ASR "2。4米")
    let mut out = Vec::with_capacity(raw.len());
    for i in 0..raw.len() {
        let ch = raw[i];
        if ch == '。'
            && i > 0
            && i + 1 < raw.len()
            && (raw[i - 1].is_ascii_digit() || mandarin_digit(raw[i - 1]).is_some())
            && (raw[i + 1].is_ascii_digit() || mandarin_digit(raw[i + 1]).is_some())
        {
            out.push('.');
        } else {
            out.push(ch);
        }
    }
    out
}

fn mandarin_digit(ch: char) -> Option<f64> {
    match ch {
        '零' | '〇' => Some(0.0),
        '一' | '壹' => Some(1.0),
        '二' | '两' | '俩' | '贰' => Some(2.0),
        '三' | '叁' => Some(3.0),
        '四' | '肆' => Some(4.0),
        '五' | '伍' => Some(5.0),
        '六' | '陆' => Some(6.0),
        '七' | '柒' => Some(7.0),
        '八' | '捌' => Some(8.0),
        '九' | '玖' => Some(9.0),
        _ => None,
    }
}

fn any_single_digit(ch: char) -> Option<f64> {
    if ch.is_ascii_digit() {
        Some(f64::from(ch as u8 - b'0'))
    } else {
        mandarin_digit(ch)
    }
}

fn mandarin_multiplier(ch: char) -> Option<f64> {
    match ch {
        '十' | '拾' => Some(10.0),
        '百' | '佰' => Some(100.0),
        '千' | '仟' => Some(1000.0),
        '万' => Some(10_000.0),
        _ => None,
    }
}

fn is_number_char(ch: char) -> bool {
    ch.is_ascii_digit()
        || ch == '.'
        || ch == '点'
        || ch == '半'
        || mandarin_digit(ch).is_some()
        || mandarin_multiplier(ch).is_some()
}

fn parse_mandarin_integer_chars(chars: &[char]) -> Option<f64> {
    if chars.is_empty() {
        return None;
    }

    let has_mult = chars.iter().any(|&c| mandarin_multiplier(c).is_some());
    if !has_mult {
        let mut acc = 0.0;
        for &c in chars {
            let d = any_single_digit(c)?;
            acc = acc * 10.0 + d;
        }
        return Some(acc);
    }

    let mut wan_total = 0.0;
    let mut section = 0.0;
    let mut current_digit: Option<f64> = None;
    let mut last_mult = 1.0_f64;
    let mut saw_zero_since_mult = false;

    for &c in chars {
        if let Some(d) = any_single_digit(c) {
            if d == 0.0 {
                if current_digit.is_some() {
                    return None;
                }
                saw_zero_since_mult = true;
            } else {
                if current_digit.is_some() {
                    return None;
                }
                current_digit = Some(d);
            }
        } else {
            let m = mandarin_multiplier(c)?;
            if m == 10_000.0 {
                let base = section + current_digit.take().unwrap_or(0.0);
                if base == 0.0 && wan_total == 0.0 {
                    return None;
                }
                wan_total += base * 10_000.0;
                section = 0.0;
                last_mult = 10_000.0;
                saw_zero_since_mult = false;
            } else {
                let d = match current_digit.take() {
                    Some(v) => v,
                    None if m == 10.0 => 1.0,
                    None => return None,
                };
                section += d * m;
                last_mult = m;
                saw_zero_since_mult = false;
            }
        }
    }

    if let Some(d) = current_digit {
        if !saw_zero_since_mult && last_mult >= 100.0 {
            section += d * (last_mult / 10.0);
        } else {
            section += d;
        }
    }

    Some(wan_total + section)
}

fn parse_number_chars(raw: &[char]) -> Option<f64> {
    let mut start = 0;
    let mut end = raw.len();
    while start < end && raw[start].is_whitespace() {
        start += 1;
    }
    while end > start && raw[end - 1].is_whitespace() {
        end -= 1;
    }
    let slice = &raw[start..end];
    if slice.is_empty() {
        return None;
    }

    let (neg, body) = match slice[0] {
        '-' | '负' => (true, &slice[1..]),
        '+' => (false, &slice[1..]),
        _ => (false, slice),
    };
    if body.is_empty() {
        return None;
    }

    if body == ['半'] {
        return Some(if neg { -0.5 } else { 0.5 });
    }

    // Pure ASCII float check
    if body.iter().all(|&c| c.is_ascii_digit() || c == '.') {
        let s: String = body.iter().collect();
        let v = s.parse::<f64>().ok()?;
        if !v.is_finite() {
            return None;
        }
        return Some(if neg { -v } else { v });
    }

    // Mandarin decimal ('点' or '.') or trailing '半'
    let mut dot_pos = None;
    for (i, &c) in body.iter().enumerate() {
        if c == '点' || c == '.' {
            if dot_pos.is_some() {
                return None;
            }
            dot_pos = Some(i);
        }
    }

    let abs_val = if let Some(dp) = dot_pos {
        let int_part = parse_mandarin_integer_chars(&body[..dp])?;
        let frac_chars = &body[dp + 1..];
        if frac_chars.is_empty() {
            return None;
        }
        if frac_chars == ['半'] {
            int_part + 0.5
        } else {
            let mut frac = 0.0;
            let mut scale = 0.1;
            for &fc in frac_chars {
                let d = any_single_digit(fc)?;
                frac += d * scale;
                scale *= 0.1;
            }
            int_part + frac
        }
    } else if body.last() == Some(&'半') {
        let int_part = parse_mandarin_integer_chars(&body[..body.len() - 1])?;
        int_part + 0.5
    } else {
        parse_mandarin_integer_chars(body)?
    };

    Some(if neg { -abs_val } else { abs_val })
}

/// Parses a Mandarin or Arabic numeral string (including full-width digits) into `f64`.
///
/// Examples:
/// - `"三点三"` -> `Some(3.3)`
/// - `"十二"` -> `Some(12.0)`
/// - `"两百四十"` -> `Some(240.0)`
/// - `"零点三"` -> `Some(0.3)`
/// - `"２.４"` -> `Some(2.4)`
pub fn parse_chinese_number(text: &str) -> Option<f64> {
    let chars = normalize_chars(text);
    parse_number_chars(&chars)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum UnitMatch {
    LengthMm(f64),
    AngleDeg,
    Steps,
}

fn is_english_preposition_in_context(after_in: &[char]) -> bool {
    let trimmed = trim_leading_ws(after_in);
    const PREP_FOLLOWERS: &[&str] = &[
        "this", "the", "that", "a ", "an ", "my ", "our ", "south", "north", "east", "west",
        "selected", "current", "wall", "walls", "room", "slab", "roof", "front", "back",
    ];
    PREP_FOLLOWERS
        .iter()
        .any(|kw| chars_starts_with_ci(trimmed, kw))
}

fn match_unit_at(chars: &[char], pos: usize, had_space_before: bool) -> Option<(UnitMatch, usize)> {
    let rem = &chars[pos..];

    let cjk_patterns: &[(&[char], UnitMatch)] = &[
        (&['毫', '米'], UnitMatch::LengthMm(1.0)),
        (&['公', '厘'], UnitMatch::LengthMm(1.0)),
        (&['厘', '米'], UnitMatch::LengthMm(10.0)),
        (&['公', '分'], UnitMatch::LengthMm(10.0)),
        (&['分', '米'], UnitMatch::LengthMm(100.0)),
        (&['公', '尺'], UnitMatch::LengthMm(1000.0)),
        (&['英', '尺'], UnitMatch::LengthMm(304.8)),
        (&['英', '寸'], UnitMatch::LengthMm(25.4)),
        (&['踏', '步'], UnitMatch::Steps),
        (&['米'], UnitMatch::LengthMm(1000.0)),
        (&['度'], UnitMatch::AngleDeg),
        (&['°'], UnitMatch::AngleDeg),
        (&['踏'], UnitMatch::Steps),
        (&['步'], UnitMatch::Steps),
        (&['级'], UnitMatch::Steps),
    ];

    for &(pat, kind) in cjk_patterns {
        if rem.len() >= pat.len() && &rem[..pat.len()] == pat {
            return Some((kind, pat.len()));
        }
    }

    // Case-insensitive ASCII unit tokens with word-boundary guard
    let lower_at = |idx: usize| rem.get(idx).map(|c| c.to_ascii_lowercase());
    let next_is_alpha = |len: usize| rem.get(len).is_some_and(|c| c.is_ascii_alphabetic());

    let ascii_patterns: &[(&str, UnitMatch)] = &[
        ("millimeters", UnitMatch::LengthMm(1.0)),
        ("millimeter", UnitMatch::LengthMm(1.0)),
        ("centimeters", UnitMatch::LengthMm(10.0)),
        ("centimeter", UnitMatch::LengthMm(10.0)),
        ("degrees", UnitMatch::AngleDeg),
        ("degree", UnitMatch::AngleDeg),
        ("meters", UnitMatch::LengthMm(1000.0)),
        ("meter", UnitMatch::LengthMm(1000.0)),
        ("inches", UnitMatch::LengthMm(25.4)),
        ("inch", UnitMatch::LengthMm(25.4)),
        ("feet", UnitMatch::LengthMm(304.8)),
        ("foot", UnitMatch::LengthMm(304.8)),
        ("risers", UnitMatch::Steps),
        ("riser", UnitMatch::Steps),
        ("steps", UnitMatch::Steps),
        ("step", UnitMatch::Steps),
        ("deg", UnitMatch::AngleDeg),
        ("mm", UnitMatch::LengthMm(1.0)),
        ("cm", UnitMatch::LengthMm(10.0)),
        ("dm", UnitMatch::LengthMm(100.0)),
        ("ft", UnitMatch::LengthMm(304.8)),
        ("in", UnitMatch::LengthMm(25.4)),
        ("m", UnitMatch::LengthMm(1000.0)),
    ];

    for &(pat, kind) in ascii_patterns {
        let plen = pat.chars().count();
        if rem.len() >= plen && !next_is_alpha(plen) {
            let matches_all = pat
                .chars()
                .enumerate()
                .all(|(k, pc)| lower_at(k) == Some(pc));
            if matches_all {
                if pat == "in"
                    && had_space_before
                    && is_english_preposition_in_context(&rem[plen..])
                {
                    continue;
                }
                return Some((kind, plen));
            }
        }
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SpanValue {
    LengthMm(f64),
    AngleDeg(f64),
    StepCount(u32),
    BareNumber(f64),
}

#[derive(Debug, Clone, Copy)]
struct ScannedSpan {
    start: usize,
    end: usize,
    value: SpanValue,
}

fn starts_unsigned_number_at(chars: &[char], idx: usize) -> bool {
    match chars.get(idx) {
        Some(&'.') => chars.get(idx + 1).is_some_and(|c| c.is_ascii_digit()),
        Some(&c) => is_number_char(c),
        None => false,
    }
}

/// Scans `chars` into ordered numeric/dimensional spans using zero byte slicing.
fn scan_spans(chars: &[char]) -> Vec<ScannedSpan> {
    let mut spans = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        let (sign, num_start, mag_start) = if ch == '负' && starts_unsigned_number_at(chars, i + 1)
        {
            (-1.0, i, i + 1)
        } else if (ch == '-' || ch == '+') && starts_unsigned_number_at(chars, i + 1) {
            let valid_unary_prefix = if i == 0 {
                true
            } else {
                let prev = chars[i - 1];
                !prev.is_ascii_alphanumeric()
                    && mandarin_digit(prev).is_none()
                    && mandarin_multiplier(prev).is_none()
            };
            if valid_unary_prefix {
                (if ch == '-' { -1.0 } else { 1.0 }, i, i + 1)
            } else {
                i += 1;
                continue;
            }
        } else if starts_unsigned_number_at(chars, i) {
            (1.0, i, i)
        } else {
            i += 1;
            continue;
        };

        let mut num_end = mag_start;
        while num_end < chars.len() && is_number_char(chars[num_end]) {
            num_end += 1;
        }

        let mag_slice = &chars[mag_start..num_end];
        let Some(abs_base) = parse_number_chars(mag_slice) else {
            i += 1;
            continue;
        };
        let signed_base = sign * abs_base;
        let has_decimal_or_half = mag_slice.iter().any(|&c| matches!(c, '.' | '点' | '半'));

        let mut cur = num_end;
        while cur < chars.len() && chars[cur] == ' ' {
            cur += 1;
        }
        let had_space_before_unit = cur > num_end;

        if let Some((unit, ulen)) = match_unit_at(chars, cur, had_space_before_unit) {
            let after_unit = cur + ulen;
            match unit {
                UnitMatch::LengthMm(factor) => {
                    let mut abs_total_mm = abs_base * factor;
                    let mut final_end = after_unit;
                    let is_cjk_unit = chars
                        .get(cur)
                        .is_some_and(|&c| matches!(c, '米' | '分' | '公'));

                    // Colloquial Mandarin post-unit suffix (only on integer base + CJK 米/分米/公尺):
                    // "一米半" (1500), "负一米半" (-1500), "两米四" (2400),
                    // "两米零五" (2050), or compound "两米四十厘米" (2400).
                    // Never merges "6米240毫米厚", "6米240厚", or "2.4米30厘米厚"!
                    if is_cjk_unit
                        && factor >= 100.0
                        && !has_decimal_or_half
                        && abs_base.fract() == 0.0
                        && after_unit < chars.len()
                    {
                        if chars[after_unit] == '半' {
                            abs_total_mm += 0.5 * factor;
                            final_end = after_unit + 1;
                        } else if any_single_digit(chars[after_unit]).is_some()
                            || chars[after_unit] == '十'
                        {
                            let mut sub_end = after_unit;
                            while sub_end < chars.len()
                                && (any_single_digit(chars[sub_end]).is_some()
                                    || chars[sub_end] == '十')
                            {
                                sub_end += 1;
                            }
                            let sub_slice = &chars[after_unit..sub_end];
                            if let Some((UnitMatch::LengthMm(sub_factor), sub_ulen)) =
                                match_unit_at(chars, sub_end, false)
                            {
                                let post_sub_char = chars.get(sub_end + sub_ulen).copied();
                                let followed_by_role =
                                    matches!(post_sub_char, Some('厚' | '宽' | '高' | '深' | '长'));
                                // Only absorb cm/dm after m (never mm/毫米 after 米!), and abort if followed by a dimension role
                                if sub_factor >= 10.0 && sub_factor < factor && !followed_by_role {
                                    if let Some(sub_val) = parse_number_chars(sub_slice) {
                                        if sub_val > 0.0 && sub_val * sub_factor < factor {
                                            abs_total_mm += sub_val * sub_factor;
                                            final_end = sub_end + sub_ulen;
                                        }
                                    }
                                }
                            } else if match_unit_at(chars, sub_end, false).is_none() {
                                // Never absorb architectural thickness shorthands like "240厚"
                                let followed_by_thick = chars.get(sub_end) == Some(&'厚');
                                if !followed_by_thick {
                                    if sub_slice.contains(&'十') {
                                        if let Some(cm_val) =
                                            parse_mandarin_integer_chars(sub_slice)
                                        {
                                            if cm_val > 0.0 && cm_val < 100.0 {
                                                abs_total_mm += (cm_val / 100.0) * factor;
                                                final_end = sub_end;
                                            }
                                        }
                                    } else if sub_slice.len() == 1 {
                                        if let Some(d) = any_single_digit(sub_slice[0]) {
                                            if d > 0.0 {
                                                abs_total_mm += (d * 0.1) * factor;
                                                final_end = sub_end;
                                            }
                                        }
                                    } else if sub_slice.len() == 2
                                        && matches!(sub_slice[0], '零' | '〇')
                                    {
                                        if let Some(d) = any_single_digit(sub_slice[1]) {
                                            if d > 0.0 {
                                                abs_total_mm += (d * 0.01) * factor;
                                                final_end = sub_end;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    spans.push(ScannedSpan {
                        start: num_start,
                        end: final_end,
                        value: SpanValue::LengthMm(sign * abs_total_mm),
                    });
                    i = final_end;
                    continue;
                }
                UnitMatch::AngleDeg => {
                    spans.push(ScannedSpan {
                        start: num_start,
                        end: after_unit,
                        value: SpanValue::AngleDeg(signed_base),
                    });
                    i = after_unit;
                    continue;
                }
                UnitMatch::Steps => {
                    if signed_base >= 1.0 {
                        spans.push(ScannedSpan {
                            start: num_start,
                            end: after_unit,
                            value: SpanValue::StepCount(signed_base.round() as u32),
                        });
                        i = after_unit;
                        continue;
                    }
                }
            }
        }

        // Architectural millimeter shorthand like "240厚"
        if signed_base >= 50.0 && chars.get(cur) == Some(&'厚') {
            spans.push(ScannedSpan {
                start: num_start,
                end: cur,
                value: SpanValue::LengthMm(signed_base),
            });
            i = cur;
            continue;
        }

        spans.push(ScannedSpan {
            start: num_start,
            end: num_end,
            value: SpanValue::BareNumber(signed_base),
        });
        i = num_end;
    }

    spans
}

/// Extracts the first architectural length from `text` normalized to millimeters (`mm`).
///
/// Handles Arabic + metric/imperial/Chinese units, full-width digits (`２.４米`),
/// and colloquial Mandarin lengths (`三点三米`, `十二米`, `两米四`, `两米零五`, `一米半`, `零点三米`).
pub fn extract_length_mm(text: &str) -> Option<f64> {
    let chars = normalize_chars(text);
    for sp in scan_spans(&chars) {
        if let SpanValue::LengthMm(mm) = sp.value {
            return Some(mm);
        }
    }
    None
}

fn chars_contains_ci(haystack: &[char], needle: &str) -> bool {
    let pat: Vec<char> = needle.chars().map(|c| c.to_ascii_lowercase()).collect();
    if pat.is_empty() {
        return true;
    }
    if haystack.len() < pat.len() {
        return false;
    }
    for i in 0..=(haystack.len() - pat.len()) {
        if haystack[i..i + pat.len()]
            .iter()
            .zip(pat.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return true;
        }
    }
    false
}

fn chars_contains_any(haystack: &[char], needles: &[&str]) -> bool {
    needles.iter().any(|n| chars_contains_ci(haystack, n))
}

fn is_clause_break(ch: char) -> bool {
    matches!(ch, ',' | '、' | ';' | '。' | '!' | '！' | '?' | '？' | '\n')
}

fn is_multiply_bridge(chars: &[char]) -> bool {
    let trimmed: Vec<char> = chars
        .iter()
        .copied()
        .filter(|c| !c.is_whitespace())
        .collect();
    let s: String = trimmed.iter().collect();
    matches!(
        s.to_ascii_lowercase().as_str(),
        "乘" | "乘以" | "x" | "*" | "by"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DimRole {
    Sill,
    Overhang,
    Spacing,
    Diameter,
    Thickness,
    Rise,
    Elevation,
    OffsetLeft,
    OffsetRight,
    OffsetFromStart,
    Width,
    Depth,
    Height,
    Length,
    Unclassified,
}

fn bounded_prefix<'a>(
    chars: &'a [char],
    spans: &[ScannedSpan],
    idx: usize,
    max_len: usize,
) -> &'a [char] {
    let sp = &spans[idx];
    let prev_end = if idx > 0 { spans[idx - 1].end } else { 0 };
    let floor = sp.start.saturating_sub(max_len).max(prev_end);
    let mut s = sp.start;
    while s > floor && !is_clause_break(chars[s - 1]) {
        s -= 1;
    }
    &chars[s..sp.start]
}

fn bounded_suffix<'a>(
    chars: &'a [char],
    spans: &[ScannedSpan],
    idx: usize,
    max_len: usize,
) -> &'a [char] {
    let sp = &spans[idx];
    let next_start = spans.get(idx + 1).map_or(chars.len(), |n| n.start);
    let ceil = (sp.end + max_len).min(next_start).min(chars.len());
    let mut e = sp.end;
    while e < ceil && !is_clause_break(chars[e]) {
        e += 1;
    }
    &chars[sp.end..e]
}

fn trim_leading_ws(chars: &[char]) -> &[char] {
    let mut i = 0;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    &chars[i..]
}

fn match_leading_suffix_role(raw: &[char]) -> Option<(DimRole, usize, bool)> {
    let mut ws = 0;
    while ws < raw.len() && raw[ws].is_whitespace() {
        ws += 1;
    }
    let s = &raw[ws..];
    if s.is_empty() {
        return None;
    }

    // Returns `(role, consumed_chars_in_raw, forced_left_post_modifier)`
    let table: &[(&str, DimRole, bool)] = &[
        ("window sill", DimRole::Sill, false),
        ("sill", DimRole::Sill, false),
        ("窗台", DimRole::Sill, false),
        ("overhang", DimRole::Overhang, false),
        ("挑檐", DimRole::Overhang, false),
        ("出挑", DimRole::Overhang, false),
        ("thickness", DimRole::Thickness, false),
        ("thick", DimRole::Thickness, true),
        ("厚", DimRole::Thickness, false),
        ("wide", DimRole::Width, true),
        ("width", DimRole::Width, false),
        ("宽", DimRole::Width, false),
        ("deep", DimRole::Depth, true),
        ("depth", DimRole::Depth, false),
        ("进深", DimRole::Depth, false),
        ("深", DimRole::Depth, false),
        ("rise", DimRole::Rise, false),
        ("矢高", DimRole::Rise, false),
        ("拱高", DimRole::Rise, false),
        ("elevation", DimRole::Elevation, false),
        ("标高", DimRole::Elevation, false),
        ("high", DimRole::Height, true),
        ("tall", DimRole::Height, true),
        ("height", DimRole::Height, false),
        ("高", DimRole::Height, false),
        ("long", DimRole::Length, true),
        ("length", DimRole::Length, false),
        ("span", DimRole::Length, false),
        ("跨度", DimRole::Length, false),
        ("长", DimRole::Length, false),
        ("left", DimRole::OffsetLeft, true),
        ("right", DimRole::OffsetRight, true),
    ];

    for &(kw, role, forced_post) in table {
        if chars_starts_with_ci(s, kw) {
            let kw_len = kw.chars().count();
            if kw.is_ascii() && s.get(kw_len).is_some_and(|c| c.is_ascii_alphabetic()) {
                continue;
            }
            return Some((role, ws + kw_len, forced_post));
        }
    }
    None
}

fn match_trailing_prefix_role(pre: &[char]) -> Option<DimRole> {
    if pre.is_empty() {
        return None;
    }
    // Check explicit trailing keyword closest to the upcoming number first
    let mut end = pre.len();
    while end > 0 && matches!(pre[end - 1], ' ' | '\t' | ':' | '=' | '：' | '为' | '是') {
        end -= 1;
    }
    let trimmed = &pre[..end];

    let exact_suffixes: &[(&[&str], DimRole)] = &[
        (&["窗台高", "窗台", "底标高", "离地", "sill"], DimRole::Sill),
        (
            &["挑檐", "出挑", "悬挑", "檐", "overhang"],
            DimRole::Overhang,
        ),
        (
            &["柱距", "间距", "开间", "spacing", "bay"],
            DimRole::Spacing,
        ),
        (
            &["柱径", "直径", "截面", "diameter", "dia"],
            DimRole::Diameter,
        ),
        (
            &["板厚", "墙厚", "厚度", "厚", "thickness", "thick"],
            DimRole::Thickness,
        ),
        (&["偏左", "往左", "向左"], DimRole::OffsetLeft),
        (&["偏右", "往右", "向右"], DimRole::OffsetRight),
        (
            &["距左", "距起点", "离左", "from start"],
            DimRole::OffsetFromStart,
        ),
        (&["宽度", "宽", "width"], DimRole::Width),
        (&["进深", "深度", "深", "depth"], DimRole::Depth),
        (&["矢高", "拱高", "起拱", "拱矢", "rise"], DimRole::Rise),
        (&["标高", "檐高", "elevation"], DimRole::Elevation),
        (
            &["层高", "高度", "高", "上升", "height", "rising"],
            DimRole::Height,
        ),
        (
            &["跨度", "长度", "长", "length", "run", "span"],
            DimRole::Length,
        ),
    ];

    for &(kws, role) in exact_suffixes {
        for &kw in kws {
            if chars_ends_with_ci(trimmed, kw) {
                let kw_len = kw.chars().count();
                if kw.is_ascii()
                    && trimmed.len() > kw_len
                    && trimmed[trimmed.len() - kw_len - 1].is_ascii_alphabetic()
                {
                    continue;
                }
                return Some(role);
            }
        }
    }

    // Fallback substring check within bounded pre-clause (for phrases like "窗台高度为 900mm")
    if chars_contains_any(pre, &["窗台", "底标高", "离地", "sill"]) {
        return Some(DimRole::Sill);
    }
    if chars_contains_any(pre, &["挑檐", "出挑", "悬挑", "檐", "overhang"]) {
        return Some(DimRole::Overhang);
    }
    if chars_contains_any(pre, &["柱距", "间距", "开间", "spacing", "bay"]) {
        return Some(DimRole::Spacing);
    }
    if chars_contains_any(pre, &["柱径", "直径", "截面", "diameter", "dia"]) {
        return Some(DimRole::Diameter);
    }
    if chars_contains_any(pre, &["厚", "板厚", "墙厚", "thickness"]) {
        return Some(DimRole::Thickness);
    }
    if chars_contains_any(pre, &["偏左", "往左", "向左"]) {
        return Some(DimRole::OffsetLeft);
    }
    if chars_contains_any(pre, &["偏右", "往右", "向右"]) {
        return Some(DimRole::OffsetRight);
    }
    if chars_contains_any(pre, &["距左", "距起点", "离左", "from start"]) {
        return Some(DimRole::OffsetFromStart);
    }
    if chars_contains_any(pre, &["宽"]) || chars_contains_word_ci(pre, "width") {
        return Some(DimRole::Width);
    }
    if chars_contains_any(pre, &["进深", "深度", "深"]) || chars_contains_word_ci(pre, "depth")
    {
        return Some(DimRole::Depth);
    }
    if chars_contains_any(pre, &["矢高", "拱高", "起拱", "拱矢"])
        || chars_contains_word_ci(pre, "rise")
    {
        return Some(DimRole::Rise);
    }
    if chars_contains_any(pre, &["标高", "檐高"]) || chars_contains_word_ci(pre, "elevation") {
        return Some(DimRole::Elevation);
    }
    if chars_contains_any(pre, &["高", "层高", "上升"])
        || chars_contains_any_word_ci(pre, &["height", "rising"])
    {
        return Some(DimRole::Height);
    }
    if chars_contains_any(pre, &["长", "跨度"])
        || chars_contains_any_word_ci(pre, &["length", "run", "span"])
    {
        return Some(DimRole::Length);
    }
    None
}

/// Resolves prefix and suffix dimensional roles across all `spans` simultaneously so
/// unpunctuated sequences like `"生成跨度12米深8米矢高2米的双曲拱顶"` and
/// `"create a vault span 12m depth 8m rise 2m"` never steal the next number's prefix as a suffix.
fn classify_all_length_roles(chars: &[char], spans: &[ScannedSpan]) -> Vec<DimRole> {
    let n = spans.len();
    let mut roles = vec![DimRole::Unclassified; n];
    if n == 0 {
        return roles;
    }

    // Leading prefix before span 0
    let pre0 = bounded_prefix(chars, spans, 0, 14);
    if matches!(spans[0].value, SpanValue::LengthMm(_)) {
        if let Some(r) = match_trailing_prefix_role(pre0) {
            roles[0] = r;
        }
    }

    // Interior gaps `g` between `spans[g - 1]` and `spans[g]`
    for g in 1..n {
        let gap_start = spans[g - 1].end;
        let gap_end = spans[g].start;
        let raw_gap = &chars[gap_start..gap_end];

        // If separated by a clause break (comma/enumeration comma/semicolon), left and right are independent!
        if let Some(brk_rel) = raw_gap.iter().position(|&c| is_clause_break(c)) {
            let left_part = &raw_gap[..brk_rel];
            let right_full = &raw_gap[brk_rel + 1..];
            let right_part = &right_full[right_full.len().saturating_sub(14)..];
            if roles[g - 1] == DimRole::Unclassified
                && matches!(spans[g - 1].value, SpanValue::LengthMm(_))
            {
                if let Some((sr, _, _)) = match_leading_suffix_role(left_part) {
                    roles[g - 1] = sr;
                }
            }
            if matches!(spans[g].value, SpanValue::LengthMm(_)) {
                if let Some(pr) = match_trailing_prefix_role(right_part) {
                    roles[g] = pr;
                }
            }
            continue;
        }

        let left_is_len = matches!(spans[g - 1].value, SpanValue::LengthMm(_));
        let right_is_len = matches!(spans[g].value, SpanValue::LengthMm(_));
        let lead_suf = match_leading_suffix_role(raw_gap);

        if let Some((suf_role, consumed, forced_post)) = lead_suf {
            let rem = &raw_gap[consumed..];
            let rem_bounded = &rem[rem.len().saturating_sub(14)..];
            let second_pre = match_trailing_prefix_role(rem_bounded);

            if let Some(pre_role) = second_pre {
                // Two distinct keywords in the gap (e.g. "跨度深" or " long height "): assign both!
                if left_is_len && roles[g - 1] == DimRole::Unclassified {
                    roles[g - 1] = suf_role;
                }
                if right_is_len {
                    roles[g] = pre_role;
                }
            } else {
                // Single keyword in the unpunctuated gap: resolve left-suffix vs right-prefix!
                let explicit_eq = rem
                    .iter()
                    .find(|&&c| !c.is_whitespace())
                    .is_some_and(|&c| matches!(c, ':' | '=' | '：'));
                let attach_left = !explicit_eq
                    && left_is_len
                    && roles[g - 1] == DimRole::Unclassified
                    && (forced_post || !right_is_len || !matches!(suf_role, DimRole::Sill));

                if attach_left {
                    roles[g - 1] = suf_role;
                } else if right_is_len {
                    if let Some(pr) =
                        match_trailing_prefix_role(&raw_gap[raw_gap.len().saturating_sub(14)..])
                    {
                        roles[g] = pr;
                    } else {
                        roles[g] = suf_role;
                    }
                }
            }
        } else if right_is_len {
            let bounded = &raw_gap[raw_gap.len().saturating_sub(14)..];
            if let Some(pr) = match_trailing_prefix_role(bounded) {
                roles[g] = pr;
            }
        }
    }

    // Trailing suffix after the final span `n - 1`
    if roles[n - 1] == DimRole::Unclassified && matches!(spans[n - 1].value, SpanValue::LengthMm(_))
    {
        let suf_last = bounded_suffix(chars, spans, n - 1, 14);
        if let Some((sr, _, _)) = match_leading_suffix_role(suf_last) {
            roles[n - 1] = sr;
        }
    }

    roles
}

fn classify_length_role(chars: &[char], spans: &[ScannedSpan], idx: usize) -> DimRole {
    classify_all_length_roles(chars, spans)
        .get(idx)
        .copied()
        .unwrap_or(DimRole::Unclassified)
}

fn find_length_pair(chars: &[char], spans: &[ScannedSpan]) -> Option<(f64, f64, usize, usize)> {
    for idx in 0..spans.len().saturating_sub(1) {
        if let (SpanValue::LengthMm(a), SpanValue::LengthMm(b)) =
            (spans[idx].value, spans[idx + 1].value)
        {
            if is_multiply_bridge(&chars[spans[idx].end..spans[idx + 1].start]) {
                return Some((a, b, idx, idx + 1));
            }
        }
    }
    None
}

fn chars_contains_word_ci(haystack: &[char], word: &str) -> bool {
    let pat: Vec<char> = word.chars().map(|c| c.to_ascii_lowercase()).collect();
    if pat.is_empty() {
        return true;
    }
    if haystack.len() < pat.len() {
        return false;
    }
    for i in 0..=(haystack.len() - pat.len()) {
        let before_ok = i == 0 || !haystack[i - 1].is_ascii_alphanumeric();
        let after_ok =
            i + pat.len() == haystack.len() || !haystack[i + pat.len()].is_ascii_alphanumeric();
        if before_ok
            && after_ok
            && haystack[i..i + pat.len()]
                .iter()
                .zip(pat.iter())
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return true;
        }
    }
    false
}

fn chars_contains_any_word_ci(haystack: &[char], words: &[&str]) -> bool {
    words.iter().any(|w| chars_contains_word_ci(haystack, w))
}

fn find_raw_grid_pair(chars: &[char], spans: &[ScannedSpan]) -> Option<(f64, f64)> {
    for idx in 0..spans.len().saturating_sub(1) {
        if let (SpanValue::BareNumber(a), SpanValue::BareNumber(b)) =
            (spans[idx].value, spans[idx + 1].value)
        {
            if is_multiply_bridge(&chars[spans[idx].end..spans[idx + 1].start]) {
                return Some((a, b));
            }
        }
    }
    None
}

fn detect_material(chars: &[char], default_mat: &str) -> String {
    if chars_contains_any(chars, &["木", "timber", "wood"]) {
        "Timber".into()
    } else if chars_contains_any(chars, &["砖", "brick", "masonry"]) {
        "Brick".into()
    } else if chars_contains_any(chars, &["钢", "steel"]) {
        "Steel".into()
    } else if chars_contains_any(chars, &["石", "stone"]) {
        "Stone".into()
    } else if chars_contains_any(chars, &["玻璃", "glass"]) {
        "Glass".into()
    } else {
        default_mat.into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardinalDir {
    South,
    North,
    East,
    West,
}

impl CardinalDir {
    fn label_zh(self) -> &'static str {
        match self {
            CardinalDir::South => "南墙",
            CardinalDir::North => "北墙",
            CardinalDir::East => "东墙",
            CardinalDir::West => "西墙",
        }
    }
}

fn detect_all_cardinal_wall_refs(chars: &[char]) -> Vec<CardinalDir> {
    let mut dirs = Vec::new();
    let mut push_unique = |d: CardinalDir| {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    };

    if chars_contains_any(
        chars,
        &[
            "南墙",
            "南侧墙",
            "南面墙",
            "南外墙",
            "南北墙",
            "南、北墙",
            "south wall",
            "south facade",
        ],
    ) {
        push_unique(CardinalDir::South);
    }
    if chars_contains_any(
        chars,
        &[
            "北墙",
            "北侧墙",
            "北面墙",
            "北外墙",
            "南北墙",
            "南、北墙",
            "north wall",
            "north facade",
        ],
    ) {
        push_unique(CardinalDir::North);
    }
    if chars_contains_any(
        chars,
        &[
            "东墙",
            "东侧墙",
            "东面墙",
            "东外墙",
            "东西墙",
            "东、西墙",
            "east wall",
            "east facade",
        ],
    ) {
        push_unique(CardinalDir::East);
    }
    if chars_contains_any(
        chars,
        &[
            "西墙",
            "西侧墙",
            "西面墙",
            "西外墙",
            "东西墙",
            "东、西墙",
            "west wall",
            "west facade",
        ],
    ) {
        push_unique(CardinalDir::West);
    }
    dirs
}

fn has_deictic_wall_ref(chars: &[char]) -> bool {
    chars_contains_any(
        chars,
        &[
            "这面墙",
            "这道墙",
            "当前墙",
            "选中墙",
            "选中的墙",
            "该墙",
            "this wall",
            "selected wall",
            "current wall",
        ],
    )
}

fn resolve_cardinal_wall(
    all_walls: &[(ElementId, Vec2d, Vec2d)],
    dir: CardinalDir,
) -> Result<(ElementId, Vec2d, Vec2d), String> {
    let score = |mid: Vec2d| match dir {
        CardinalDir::South => -mid.y,
        CardinalDir::North => mid.y,
        CardinalDir::East => mid.x,
        CardinalDir::West => -mid.x,
    };

    let mut best_score = f64::NEG_INFINITY;
    for &(_, s, e) in all_walls {
        let sc = score((s + e) * 0.5);
        if sc > best_score {
            best_score = sc;
        }
    }

    let winners: Vec<(ElementId, Vec2d, Vec2d)> = all_walls
        .iter()
        .copied()
        .filter(|&(_, s, e)| (score((s + e) * 0.5) - best_score).abs() <= 1.0)
        .collect();

    if winners.len() == 1 {
        Ok(winners[0])
    } else {
        let ids: Vec<ElementId> = winners.iter().map(|w| w.0).collect();
        Err(format!(
            "检测到多面并列的{}候选 {ids:?}，请先选中目标墙体以消除歧义。",
            dir.label_zh()
        ))
    }
}

/// Resolves a target host wall by deictic selection and/or cardinal centroid extremes,
/// verifying that all explicit references in the utterance agree on one unique wall.
fn resolve_voice_target_wall(
    doc: &Document,
    chars: &[char],
) -> Result<(ElementId, Vec2d, Vec2d), String> {
    let all_walls: Vec<(ElementId, Vec2d, Vec2d)> = doc
        .elements
        .iter()
        .filter_map(|(&id, el)| match el {
            BimElement::Wall { start, end, .. } => Some((id, *start, *end)),
            _ => None,
        })
        .collect();

    if all_walls.is_empty() {
        return Err(
            "当前模型中没有任何墙体，请先创建墙体后再操作。 / No walls exist in the document yet."
                .into(),
        );
    }

    let selected_walls: Vec<(ElementId, Vec2d, Vec2d)> = doc
        .active_selection
        .iter()
        .filter_map(|id| match doc.elements.get(id) {
            Some(BimElement::Wall { start, end, .. }) => Some((*id, *start, *end)),
            _ => None,
        })
        .collect();

    let deictic = has_deictic_wall_ref(chars);
    let cardinals = detect_all_cardinal_wall_refs(chars);
    let mut resolved_refs: Vec<(&str, (ElementId, Vec2d, Vec2d))> = Vec::new();

    if deictic {
        match selected_walls.len() {
            1 => resolved_refs.push(("这面墙/selected", selected_walls[0])),
            0 => {
                return Err(
                    "未选中目标墙体（「这面墙 / this wall」无指向对象）：请先选中一面墙，或改用「南墙 / 北墙 / 东墙 / 西墙」指明方位。"
                        .into(),
                );
            }
            n => {
                let ids: Vec<ElementId> = selected_walls.iter().map(|w| w.0).collect();
                return Err(format!(
                    "当前同时选中了 {n} 面墙 {ids:?}，指向不唯一；请只选中一面墙或指明具体方位。"
                ));
            }
        }
    }

    for dir in cardinals {
        let w = resolve_cardinal_wall(&all_walls, dir)?;
        resolved_refs.push((dir.label_zh(), w));
    }

    if !resolved_refs.is_empty() {
        let first = resolved_refs[0].1;
        if resolved_refs.iter().all(|(_, w)| w.0 == first.0) {
            return Ok(first);
        }
        let desc: Vec<String> = resolved_refs
            .iter()
            .map(|(label, w)| format!("{label}(#{})", w.0))
            .collect();
        return Err(format!(
            "指令中包含多个或相互矛盾的墙体指向 [{}]，请只指定唯一目标墙体。",
            desc.join(", ")
        ));
    }

    // No explicit deictic or cardinal specifier:
    if selected_walls.len() == 1 {
        return Ok(selected_walls[0]);
    }

    let wall_ids: Vec<ElementId> = all_walls.iter().map(|w| w.0).collect();
    Err(format!(
        "目标墙体不明确（当前共有 {} 面墙 {wall_ids:?} 且未选中唯一墙体）：请先选中一面墙，或指明「南墙 / 北墙 / 东墙 / 西墙」及开洞尺寸。",
        all_walls.len()
    ))
}

fn chars_ends_with_ci(haystack: &[char], needle: &str) -> bool {
    let pat: Vec<char> = needle.chars().map(|c| c.to_ascii_lowercase()).collect();
    if haystack.len() < pat.len() {
        return false;
    }
    haystack[haystack.len() - pat.len()..]
        .iter()
        .zip(pat.iter())
        .all(|(a, b)| a.to_ascii_lowercase() == *b)
}

fn chars_starts_with_ci(haystack: &[char], needle: &str) -> bool {
    let pat: Vec<char> = needle.chars().map(|c| c.to_ascii_lowercase()).collect();
    if haystack.len() < pat.len() {
        return false;
    }
    haystack[..pat.len()]
        .iter()
        .zip(pat.iter())
        .all(|(a, b)| a.to_ascii_lowercase() == *b)
}

/// Checks if the utterance contains a bare number directly attached to a dimensional keyword
/// without any unit (e.g. `"墙高 3.3"`, `"跨度35"`) or a bare multiplication pair (`"12乘8"`,
/// `"12x8"`) on non-column-grid commands, returning a unit clarification question instead of guessing.
fn check_ambiguous_bare_dimension(chars: &[char], spans: &[ScannedSpan]) -> Option<String> {
    check_ambiguous_bare_dimension_opts(chars, spans, false)
}

fn check_ambiguous_bare_dimension_opts(
    chars: &[char],
    spans: &[ScannedSpan],
    allow_bare_grid_pair: bool,
) -> Option<String> {
    const CLASSIFIERS: &[char] = &[
        '道', '扇', '个', '部', '块', '面', '根', '座', '栋', '条', '间', '片', '圈', '对', '排',
        '组', '号', '层',
    ];

    if !allow_bare_grid_pair {
        for idx in 0..spans.len().saturating_sub(1) {
            if is_multiply_bridge(&chars[spans[idx].end..spans[idx + 1].start]) {
                match (spans[idx].value, spans[idx + 1].value) {
                    (SpanValue::BareNumber(a), SpanValue::BareNumber(b)) => {
                        return Some(format!(
                            "尺寸 {a}×{b} 未带单位：请问是指 {a}米×{b}米（{:.0}×{:.0} 毫米）还是毫米？",
                            a * 1000.0,
                            b * 1000.0
                        ));
                    }
                    (SpanValue::BareNumber(v), SpanValue::LengthMm(_))
                    | (SpanValue::LengthMm(_), SpanValue::BareNumber(v)) => {
                        return Some(format!(
                            "数值 {v} 未带单位：请问是指 {v} 米（{:.0} 毫米）还是 {v} 毫米？",
                            v * 1000.0
                        ));
                    }
                    _ => {}
                }
            }
        }
    }

    for (idx, sp) in spans.iter().enumerate() {
        if let SpanValue::BareNumber(v) = sp.value {
            let part_of_mult_pair = (idx + 1 < spans.len()
                && matches!(spans[idx + 1].value, SpanValue::BareNumber(_))
                && is_multiply_bridge(&chars[sp.end..spans[idx + 1].start]))
                || (idx > 0
                    && matches!(spans[idx - 1].value, SpanValue::BareNumber(_))
                    && is_multiply_bridge(&chars[spans[idx - 1].end..sp.start]));
            if allow_bare_grid_pair && part_of_mult_pair {
                continue;
            }

            if chars.get(sp.end).is_some_and(|c| CLASSIFIERS.contains(c)) {
                continue;
            }

            if v.abs() > 0.0 {
                let mut pe = sp.start;
                while pe > 0 && matches!(chars[pe - 1], ' ' | ':' | '=' | '：') {
                    pe -= 1;
                }
                let pre = &chars[pe.saturating_sub(12)..pe];

                if chars_contains_any(pre, &["坡度", "pitch", "slope"]) {
                    continue;
                }

                let mut ss = sp.end;
                while ss < chars.len() && chars[ss] == ' ' {
                    ss += 1;
                }
                let suf = &chars[ss..(ss + 12).min(chars.len())];

                let pre_dim = [
                    "长",
                    "宽",
                    "高",
                    "深",
                    "进深",
                    "厚",
                    "厚度",
                    "距",
                    "跨度",
                    "矢高",
                    "拱高",
                    "挑檐",
                    "出挑",
                    "length",
                    "width",
                    "height",
                    "depth",
                    "span",
                    "rise",
                    "thick",
                    "thickness",
                    "overhang",
                ]
                .iter()
                .any(|kw| chars_ends_with_ci(pre, kw));

                let suf_dim = [
                    "长", "宽", "高", "深", "进深", "厚", "跨度", "矢高", "挑檐", "出挑", "long",
                    "wide", "width", "high", "tall", "height", "deep", "depth", "span", "rise",
                    "thick", "overhang",
                ]
                .iter()
                .any(|kw| chars_starts_with_ci(suf, kw));

                if pre_dim || suf_dim {
                    return Some(format!(
                        "数值 {v} 未带单位：请问是指 {v} 米（{:.0} 毫米）还是 {v} 毫米？",
                        v * 1000.0
                    ));
                }
            }
        }
    }
    None
}

fn has_negated_intent(chars: &[char]) -> bool {
    if chars_contains_any(
        chars,
        &[
            "不要",
            "不用",
            "不必",
            "请勿",
            "切勿",
            "别删",
            "别移除",
            "别建",
            "别开",
            "别加",
            "别做",
            "别撤",
            "别动",
            "取消删除",
            "don't",
            "do not",
        ],
    ) {
        return true;
    }
    chars_contains_any_word_ci(chars, &["dont", "never"])
}

fn is_delete_utterance(chars: &[char]) -> bool {
    chars_contains_any(chars, &["删除", "删掉", "移除", "去掉"])
        || chars_contains_any_word_ci(chars, &["delete", "remove", "erase"])
}

/// Parses and executes a bilingual (ZH/EN) architectural voice command against `doc`.
///
/// Never mutates `doc` (or advances ID counters) when an utterance is negated, ambiguous, or invalid.
pub fn parse_and_execute_voice(doc: &mut Document, utterance: &str) -> VoiceExecutionResult {
    let prev_next_el = doc.next_element_id;
    let prev_next_story = doc.next_story_id;
    let result = parse_and_execute_voice_inner(doc, utterance);
    if !result.executed {
        doc.next_element_id = prev_next_el;
        doc.next_story_id = prev_next_story;
    }
    result
}

fn parse_and_execute_voice_inner(doc: &mut Document, utterance: &str) -> VoiceExecutionResult {
    let chars = normalize_chars(utterance);
    let has_non_ws = chars.iter().any(|c| !c.is_whitespace());
    if !has_non_ws {
        return VoiceExecutionResult::clarify(
            utterance,
            "empty_utterance",
            "未检测到语音内容，请说出建模指令（例如：「沿X轴建一道6米长、240厚、3.3米高的外墙」）。",
        );
    }

    if has_negated_intent(&chars) {
        return VoiceExecutionResult::clarify(
            utterance,
            "negated_command_noop",
            "检测到否定指令，未执行任何修改。如需操作请直接说出目标建模或删除指令。",
        );
    }

    // 1. Undo / Redo
    if chars_contains_any(&chars, &["撤销", "回退"]) || chars_contains_word_ci(&chars, "undo") {
        let before = doc.elements.clone();
        return match doc.undo() {
            Ok(rep) => {
                let mut net = diff_elements_report(&before, doc);
                net.summary = rep.summary;
                VoiceExecutionResult::executed(utterance, "Undo last transaction", net)
            }
            Err(e) => VoiceExecutionResult::rejected(utterance, "Undo", e.to_string()),
        };
    }
    if chars_contains_any(&chars, &["重做", "恢复上一步"]) || chars_contains_word_ci(&chars, "redo")
    {
        let before = doc.elements.clone();
        return match doc.redo() {
            Ok(rep) => {
                let mut net = diff_elements_report(&before, doc);
                net.summary = rep.summary;
                VoiceExecutionResult::executed(utterance, "Redo transaction", net)
            }
            Err(e) => VoiceExecutionResult::rejected(utterance, "Redo", e.to_string()),
        };
    }

    let spans = scan_spans(&chars);

    // 2. Section Cut (`剖切` / `section`)
    if chars_contains_any(
        &chars,
        &[
            "剖切",
            "剖面",
            "section cut",
            "plan cut",
            "关闭剖",
            "section off",
            "disable section",
        ],
    ) {
        return execute_voice_section(doc, utterance, &chars, &spans);
    }

    // 3. Delete element (`删除` / `删掉` / `delete` / `remove`)
    if is_delete_utterance(&chars) {
        return execute_voice_delete(doc, utterance, &chars);
    }

    // 4. Column Grid / Single Column (`柱网` / `column grid` / `柱`)
    if chars_contains_any(&chars, &["柱网", "column grid", "阵列柱"])
        || (chars_contains_any(&chars, &["柱", "column"])
            && !chars_contains_any(&chars, &["墙", "窗", "门", "楼板", "屋顶"]))
    {
        return execute_voice_columns(doc, utterance, &chars, &spans);
    }

    // 4b. Freeform NURBS Vault / Canopy (`双曲` / `拱形屋顶` / `雨棚` / `vault` / `canopy`)
    // Checked BEFORE standard pitched/flat roof because "双曲拱形屋顶" and "vaulted roof" contain roof keywords!
    if is_nurbs_vault_utterance(&chars) {
        return execute_voice_vault(doc, utterance, &chars, &spans);
    }

    // 5. Roof (`屋顶` / `屋面` / `双坡` / `单坡` / `roof` / `gable`)
    if chars_contains_any(
        &chars,
        &[
            "屋顶",
            "屋面",
            "坡屋顶",
            "双坡",
            "单坡",
            "平屋顶",
            "roof",
            "gable",
            "shed",
        ],
    ) {
        return execute_voice_roof(doc, utterance, &chars, &spans);
    }

    // 6. Slab (`楼板` / `底板` / `地坪` / `slab`)
    if chars_contains_any(
        &chars,
        &["楼板", "底板", "顶板", "地坪", "slab", "floor plate"],
    ) {
        return execute_voice_slab(doc, utterance, &chars, &spans);
    }

    // 7. Stair (`楼梯` / `踏步` / `stair`)
    if chars_contains_any(&chars, &["楼梯", "梯段", "stair"]) {
        return execute_voice_stair(doc, utterance, &chars, &spans);
    }

    // 8. Openings (`窗` / `落地窗` / `拱门` / `门洞` / `门` / `window` / `door` / `archway`)
    if chars_contains_any(
        &chars,
        &[
            "窗", "拱门", "门洞", "垭口", "门", "window", "door", "archway",
        ],
    ) {
        return execute_voice_opening(doc, utterance, &chars, &spans);
    }

    // 9. Enclosed Rectangular Walls vs Single Wall (`围合` / `庭院` / `墙` / `wall`)
    if chars_contains_any(
        &chars,
        &[
            "围合",
            "庭院",
            "四面墙",
            "一圈墙",
            "courtyard",
            "enclosed",
            "rect wall",
            "perimeter wall",
        ],
    ) || (chars_contains_any(&chars, &["矩形", "长方形", "rectangular"])
        && chars_contains_any(&chars, &["墙", "wall"]))
    {
        return execute_voice_rect_walls(doc, utterance, &chars, &spans);
    }

    if chars_contains_any(&chars, &["墙", "wall"]) {
        return execute_voice_wall(doc, utterance, &chars, &spans);
    }

    // 10. Room (`房间` / `客厅` / `主卧` / `茶室` / `书房` / `room`)
    if chars_contains_any(
        &chars,
        &[
            "房间", "空间", "客厅", "主卧", "卧室", "书房", "茶室", "展厅", "room",
        ],
    ) {
        return execute_voice_room(doc, utterance, &chars, &spans);
    }

    VoiceExecutionResult::clarify(
        utterance,
        "unrecognized_intent",
        "未能识别该语音建模意图：请说明要创建或修改的构件（如墙体、门窗、柱网、楼板、屋顶、楼梯或剖切）。",
    )
}

fn execute_voice_section(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if chars_contains_any(chars, &["关闭", "取消", "清除", "off", "disable", "clear"]) {
        let section = SectionPlane {
            enabled: false,
            ..doc.section_plane
        };
        return match doc.apply_op(Op::SetSectionPlane { section }) {
            Ok(rep) => VoiceExecutionResult::executed(utterance, "Disable section plane", rep),
            Err(e) => {
                VoiceExecutionResult::rejected(utterance, "Disable section plane", e.to_string())
            }
        };
    }

    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "section_cut_clarify", q);
    }

    let pos_mm = spans
        .iter()
        .find_map(|sp| match sp.value {
            SpanValue::LengthMm(mm) => Some(mm),
            _ => None,
        })
        .unwrap_or(1500.0);

    let vertical_y = chars_contains_any(chars, &["纵", "垂直", "立面剖", "vertical", "along y"]);
    let plane = if vertical_y {
        Plane3d::vertical_y_at(pos_mm)
    } else {
        Plane3d::horizontal_at(pos_mm)
    };

    let section = SectionPlane {
        enabled: true,
        origin: plane.origin,
        normal: plane.normal,
        poche_rgb: doc.section_plane.poche_rgb,
    };

    match doc.apply_op(Op::SetSectionPlane { section }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Set {} section plane at {:.0} mm",
                if vertical_y {
                    "vertical Y"
                } else {
                    "horizontal Z"
                },
                pos_mm
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Set section plane", e.to_string()),
    }
}

fn apply_voice_delete_ids(
    doc: &mut Document,
    utterance: &str,
    summary: impl Into<String>,
    ids: &[ElementId],
) -> VoiceExecutionResult {
    match build_cascade_safe_delete_op(doc, ids) {
        Ok(op) => match doc.apply_op(op) {
            Ok(rep) => VoiceExecutionResult::executed(utterance, summary, rep),
            Err(e) => VoiceExecutionResult::rejected(utterance, "Delete elements", e.to_string()),
        },
        Err(e) => VoiceExecutionResult::rejected(utterance, "Delete elements", e.to_string()),
    }
}

fn detect_delete_opening_kind(chars: &[char]) -> Option<Option<OpeningKind>> {
    if chars_contains_any(chars, &["拱门", "门洞", "垭口", "拱洞"])
        || chars_contains_any_word_ci(chars, &["archway", "archways"])
    {
        Some(Some(OpeningKind::Archway))
    } else if chars_contains_any(chars, &["窗"])
        || chars_contains_any_word_ci(chars, &["window", "windows"])
    {
        Some(Some(OpeningKind::Window))
    } else if chars_contains_any(chars, &["门"])
        || chars_contains_any_word_ci(chars, &["door", "doors"])
    {
        Some(Some(OpeningKind::Door))
    } else if chars_contains_any(chars, &["洞口"])
        || chars_contains_any_word_ci(chars, &["opening", "openings"])
    {
        Some(None)
    } else {
        None
    }
}

fn detect_delete_non_wall_category(chars: &[char]) -> Option<(ElementCategory, &'static str)> {
    if is_nurbs_vault_utterance(chars) {
        Some((ElementCategory::NurbsSurface, "曲面拱顶/NurbsSurface"))
    } else if chars_contains_any(chars, &["屋顶", "屋面"])
        || chars_contains_any_word_ci(chars, &["roof", "roofs"])
    {
        Some((ElementCategory::Roof, "屋顶/Roof"))
    } else if chars_contains_any(chars, &["楼板", "底板", "顶板", "地坪"])
        || chars_contains_any_word_ci(chars, &["slab", "slabs"])
    {
        Some((ElementCategory::Slab, "楼板/Slab"))
    } else if chars_contains_any(chars, &["柱网", "柱"])
        || chars_contains_any_word_ci(chars, &["column", "columns"])
    {
        Some((ElementCategory::Column, "柱/Column"))
    } else if chars_contains_any(chars, &["楼梯", "梯段"])
        || chars_contains_any_word_ci(chars, &["stair", "stairs"])
    {
        Some((ElementCategory::Stair, "楼梯/Stair"))
    } else if chars_contains_any(
        chars,
        &["房间", "客厅", "主卧", "卧室", "茶室", "书房", "展厅"],
    ) || chars_contains_any_word_ci(chars, &["room", "rooms"])
    {
        Some((ElementCategory::Room, "房间/Room"))
    } else {
        None
    }
}

fn execute_voice_delete(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
) -> VoiceExecutionResult {
    let delete_all = chars_contains_any(chars, &["所有", "全部", "柱网"])
        || chars_contains_word_ci(chars, "all");

    // Guard against ambiguous compound delete ("删除南墙和窗" / "delete wall and window")
    let mentions_wall =
        chars_contains_any(chars, &["墙"]) || chars_contains_any_word_ci(chars, &["wall", "walls"]);

    // 1. Hosted opening target (e.g., "删除南墙上的窗", "delete the window on the south wall")
    if let Some(opt_kind) = detect_delete_opening_kind(chars) {
        if mentions_wall
            && (chars_contains_any(chars, &["墙和", "墙与", "墙以及", "和墙", "与墙"])
                || chars_contains_ci(chars, "wall and")
                || chars_contains_ci(chars, "and wall")
                || chars_contains_ci(chars, "and the wall"))
        {
            return VoiceExecutionResult::clarify(
                utterance,
                "delete_compound_clarify",
                "检测到同时请求删除墙体与门窗：删除墙体会级联移除其上所有洞口，请明确只删除门窗还是删除整面墙。",
            );
        }

        let kind_label = match opt_kind {
            Some(OpeningKind::Window) => "window",
            Some(OpeningKind::Door) => "door",
            Some(OpeningKind::Archway) => "archway",
            None => "opening",
        };
        let has_wall_qualifier =
            has_deictic_wall_ref(chars) || !detect_all_cardinal_wall_refs(chars).is_empty();

        if has_wall_qualifier {
            let (wall_id, _, _) = match resolve_voice_target_wall(doc, chars) {
                Ok(t) => t,
                Err(q) => {
                    return VoiceExecutionResult::clarify(
                        utterance,
                        "delete_opening_wall_clarify",
                        q,
                    );
                }
            };

            let candidates: Vec<ElementId> = doc
                .elements
                .iter()
                .filter_map(|(&id, el)| match el {
                    BimElement::Opening {
                        host_wall_id,
                        opening_kind,
                        ..
                    } if *host_wall_id == wall_id
                        && opt_kind.is_none_or(|k| *opening_kind == k) =>
                    {
                        Some(id)
                    }
                    _ => None,
                })
                .collect();

            if candidates.is_empty() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_opening_not_found",
                    format!("墙体 #{wall_id} 上没有找到匹配的门窗洞口可删除。"),
                );
            }

            let target_ids = if delete_all || candidates.len() == 1 {
                candidates
            } else {
                let selected_cands: Vec<ElementId> = candidates
                    .iter()
                    .copied()
                    .filter(|id| doc.active_selection.contains(id))
                    .collect();
                if selected_cands.len() == 1 {
                    selected_cands
                } else {
                    return VoiceExecutionResult::clarify(
                        utterance,
                        "delete_opening_ambiguous",
                        format!(
                            "墙体 #{wall_id} 上共有 {} 个匹配的洞口 {candidates:?}，请先选中具体洞口或指明「删除全部」。",
                            candidates.len()
                        ),
                    );
                }
            };

            return apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete {kind_label} {target_ids:?} on wall #{wall_id}"),
                &target_ids,
            );
        }

        // Opening deletion without wall qualifier: check active selection or unique document match
        let all_cands: Vec<ElementId> = doc
            .elements
            .iter()
            .filter_map(|(&id, el)| match el {
                BimElement::Opening { opening_kind, .. }
                    if opt_kind.is_none_or(|k| *opening_kind == k) =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();

        if delete_all {
            if all_cands.is_empty() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_opening_not_found",
                    "当前模型中没有匹配的门窗洞口可删除。",
                );
            }
            return apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete all matching {kind_label}s {all_cands:?}"),
                &all_cands,
            );
        }

        if !doc.active_selection.is_empty() {
            let sel_cands: Vec<ElementId> = doc
                .active_selection
                .iter()
                .copied()
                .filter(|id| all_cands.contains(id))
                .collect();
            if sel_cands.is_empty() || sel_cands.len() != doc.active_selection.len() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_selection_mismatch",
                    "当前选中的构件类别与要删除的门窗洞口不符，请只选中目标门窗或指明所在墙体（如「删除南墙上的窗」）。",
                );
            }
            return apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete selected {kind_label} {sel_cands:?}"),
                &sel_cands,
            );
        }

        if chars_contains_any(chars, &["这扇", "这个", "当前", "选中"])
            || chars_contains_any_word_ci(chars, &["this", "selected", "current"])
        {
            return VoiceExecutionResult::clarify(
                utterance,
                "delete_opening_unselected",
                "未选中目标门窗洞口，请先选中或指明所在墙体（如「删除南墙上的窗」）。",
            );
        }

        return match all_cands.len() {
            1 => apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete {kind_label} #{}", all_cands[0]),
                &all_cands,
            ),
            0 => VoiceExecutionResult::clarify(
                utterance,
                "delete_opening_not_found",
                "当前模型中没有匹配的门窗洞口可删除。",
            ),
            n => VoiceExecutionResult::clarify(
                utterance,
                "delete_opening_ambiguous",
                format!(
                    "当前共有 {n} 个匹配的洞口 {all_cands:?}，请先选中具体洞口或指明所在墙体（如「删除南墙上的窗」）。"
                ),
            ),
        };
    }

    // 2. Specific non-wall BIM category (Roof, Slab, Column, Stair, Room)
    if let Some((cat, label)) = detect_delete_non_wall_category(chars) {
        let all_cands: Vec<ElementId> = doc
            .elements
            .iter()
            .filter_map(|(&id, el)| (el.category() == cat).then_some(id))
            .collect();

        if delete_all {
            if all_cands.is_empty() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_category_not_found",
                    format!("当前模型中没有找到可删除的 {label}。"),
                );
            }
            return apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete all {label} {all_cands:?}"),
                &all_cands,
            );
        }

        if !doc.active_selection.is_empty() {
            let sel_cands: Vec<ElementId> = doc
                .active_selection
                .iter()
                .copied()
                .filter(|id| all_cands.contains(id))
                .collect();
            if sel_cands.is_empty() || sel_cands.len() != doc.active_selection.len() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_selection_mismatch",
                    format!(
                        "当前选中的构件与请求删除的目标类别（{label}）不一致，已取消删除以保护选择集。"
                    ),
                );
            }
            return apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete selected {label} {sel_cands:?}"),
                &sel_cands,
            );
        }

        return match all_cands.len() {
            1 => apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete {label} #{}", all_cands[0]),
                &all_cands,
            ),
            0 => VoiceExecutionResult::clarify(
                utterance,
                "delete_category_not_found",
                format!("当前模型中没有找到可删除的 {label}。"),
            ),
            n => VoiceExecutionResult::clarify(
                utterance,
                "delete_category_ambiguous",
                format!(
                    "当前模型中共有 {n} 个 {label} {all_cands:?}，请先选中具体目标或指明「删除全部」。"
                ),
            ),
        };
    }

    // 3. Explicit Wall deletion (only when explicitly targeting wall(s), allowing hosted cascade)
    if mentions_wall {
        if delete_all
            && !has_deictic_wall_ref(chars)
            && detect_all_cardinal_wall_refs(chars).is_empty()
        {
            let wall_ids: Vec<ElementId> = doc
                .elements
                .iter()
                .filter_map(|(&id, el)| matches!(el, BimElement::Wall { .. }).then_some(id))
                .collect();
            if wall_ids.is_empty() {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_wall_clarify",
                    "当前模型中没有任何墙体可删除。",
                );
            }
            return apply_voice_delete_ids(doc, utterance, "Delete all walls", &wall_ids);
        }

        if !doc.active_selection.is_empty()
            && !has_deictic_wall_ref(chars)
            && detect_all_cardinal_wall_refs(chars).is_empty()
        {
            let non_wall_selected = doc
                .active_selection
                .iter()
                .any(|id| !matches!(doc.elements.get(id), Some(BimElement::Wall { .. })));
            if non_wall_selected {
                return VoiceExecutionResult::clarify(
                    utterance,
                    "delete_wall_clarify",
                    "当前选择集中包含非墙体构件且未指明墙体方位，请只选中目标墙体或指明如「删除南墙」。",
                );
            }
        }

        return match resolve_voice_target_wall(doc, chars) {
            Ok((wall_id, _, _)) => apply_voice_delete_ids(
                doc,
                utterance,
                format!("Delete wall #{wall_id}"),
                &[wall_id],
            ),
            Err(q) => VoiceExecutionResult::clarify(utterance, "delete_wall_clarify", q),
        };
    }

    // 4. Unqualified delete ("删除" / "删除选中" / "delete selected")
    if !doc.active_selection.is_empty() {
        let sel = doc.active_selection.clone();
        apply_voice_delete_ids(doc, utterance, "Delete selected elements", &sel)
    } else {
        VoiceExecutionResult::clarify(
            utterance,
            "delete_clarify",
            "未选中任何构件：请先选中要删除的对象，或指明如「删除南墙」「删除南墙上的窗」。",
        )
    }
}

fn execute_voice_rect_walls(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "rect_walls_clarify", q);
    }

    let mut width_mm = None;
    let mut depth_mm = None;
    let mut height_mm = 3300.0;
    let mut thickness_mm = 240.0;
    let mut pair_indices = None;

    if let Some((w, d, i0, i1)) = find_length_pair(chars, spans) {
        width_mm = Some(w);
        depth_mm = Some(d);
        pair_indices = Some((i0, i1));
    }

    let roles = classify_all_length_roles(chars, spans);
    for (idx, sp) in spans.iter().enumerate() {
        if pair_indices.is_some_and(|(i0, i1)| idx == i0 || idx == i1) {
            continue;
        }
        if let SpanValue::LengthMm(mm) = sp.value {
            match roles[idx] {
                DimRole::Height => height_mm = mm,
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Length | DimRole::Width => {
                    if width_mm.is_none() {
                        width_mm = Some(mm);
                    } else if depth_mm.is_none() {
                        depth_mm = Some(mm);
                    }
                }
                DimRole::Depth => {
                    if depth_mm.is_none() {
                        depth_mm = Some(mm);
                    } else if width_mm.is_none() {
                        width_mm = Some(mm);
                    }
                }
                _ => {}
            }
        }
    }

    let (Some(w), Some(d)) = (width_mm, depth_mm) else {
        return VoiceExecutionResult::clarify(
            utterance,
            "rect_walls_missing_dims",
            "请指明围合墙体的长宽尺寸（例如：「建一个12米乘8米的围合庭院墙体，高度3.6米」）。",
        );
    };

    let material = detect_material(chars, "Concrete");
    match build_rect_walls_batch(
        doc,
        RectWallsSpec {
            origin: Vec2d::ZERO,
            width_mm: w,
            depth_mm: d,
            thickness_mm,
            height_mm,
            story_id: 1,
            material: &material,
        },
    ) {
        Ok(op) => match doc.apply_op(op) {
            Ok(rep) => VoiceExecutionResult::executed(
                utterance,
                format!(
                    "Create enclosed {:.0}x{:.0} mm courtyard walls (h={:.0} mm, thick={:.0} mm)",
                    w, d, height_mm, thickness_mm
                ),
                rep,
            ),
            Err(e) => VoiceExecutionResult::rejected(utterance, "Create rect walls", e.to_string()),
        },
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create rect walls", e.to_string()),
    }
}

fn execute_voice_wall(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "wall_unit_clarify", q);
    }

    let mut length_mm = None;
    let mut thickness_mm = 240.0;
    let mut height_mm = 3300.0;

    for (idx, sp) in spans.iter().enumerate() {
        if let SpanValue::LengthMm(mm) = sp.value {
            match classify_length_role(chars, spans, idx) {
                DimRole::Length | DimRole::Width => length_mm = Some(mm),
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Height => height_mm = mm,
                DimRole::Unclassified if length_mm.is_none() => length_mm = Some(mm),
                _ => {}
            }
        }
    }

    let Some(len) = length_mm else {
        return VoiceExecutionResult::clarify(
            utterance,
            "wall_missing_length",
            "请补充墙体长度与方向（例如：「沿X轴建一道6米长、240厚、3.3米高的外墙」）。",
        );
    };
    if len <= 0.0 || thickness_mm <= 0.0 || height_mm <= 0.0 {
        return VoiceExecutionResult::rejected(
            utterance,
            "Create wall",
            "wall length, thickness, and height must all be > 0 mm",
        );
    }

    let dir = if chars_contains_any(chars, &["沿y", "y轴", "along y", "向北", "north"]) {
        Vec2d::new(0.0, 1.0)
    } else if chars_contains_any(chars, &["向南", "along -y"]) {
        Vec2d::new(0.0, -1.0)
    } else if chars_contains_any(chars, &["向西", "along -x"]) {
        Vec2d::new(-1.0, 0.0)
    } else {
        Vec2d::new(1.0, 0.0)
    };

    let is_interior = chars_contains_any(chars, &["内墙", "隔墙", "interior", "partition"]);
    let exterior_side_left = if is_interior { false } else { dir.x <= 0.0 };
    let material = detect_material(chars, "Concrete");
    let id = doc.alloc_element_id();
    let end = dir * len;

    match doc.apply_op(Op::AddElement {
        element: BimElement::Wall {
            id,
            name: format!("Wall {id}"),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::ZERO,
            end,
            thickness_mm,
            height_mm,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left,
            material,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Create wall #{id} ({:.0} mm long, {:.0} mm thick, {:.0} mm high)",
                len, thickness_mm, height_mm
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create wall", e.to_string()),
    }
}

fn execute_voice_opening(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "opening_unit_clarify", q);
    }

    let kind = if chars_contains_any(chars, &["拱门", "门洞", "垭口", "拱洞", "archway", "arch"])
    {
        OpeningKind::Archway
    } else if chars_contains_any(chars, &["窗", "window"]) {
        OpeningKind::Window
    } else {
        OpeningKind::Door
    };

    let (host_wall_id, start, end) = match resolve_voice_target_wall(doc, chars) {
        Ok(target) => target,
        Err(question) => {
            return VoiceExecutionResult::clarify(utterance, "opening_target_clarify", question);
        }
    };

    // If neither deictic nor cardinal nor explicit opening dimensions were supplied on an
    // under-specified utterance like "开一扇窗" with multiple walls, `resolve_voice_target_wall`
    // already returned a clarification.
    let is_floor_window =
        chars_contains_any(chars, &["落地窗", "floor-to-ceiling", "french window"]);
    let (default_w, default_h, default_sill) = match kind {
        OpeningKind::Window if is_floor_window => (2400.0, 2100.0, 0.0),
        OpeningKind::Window => (1800.0, 1500.0, 900.0),
        OpeningKind::Door => (1000.0, 2200.0, 0.0),
        OpeningKind::Archway => (1500.0, 2400.0, 0.0),
    };

    let mut width_mm = None;
    let mut height_mm = None;
    let mut sill_mm = None;
    let mut offset_left = None;
    let mut offset_right = None;
    let mut offset_from_start = None;
    let mut pair_indices = None;

    if let Some((w, h, i0, i1)) = find_length_pair(chars, spans) {
        width_mm = Some(w);
        height_mm = Some(h);
        pair_indices = Some((i0, i1));
    }

    for (idx, sp) in spans.iter().enumerate() {
        if pair_indices.is_some_and(|(i0, i1)| idx == i0 || idx == i1) {
            continue;
        }
        if let SpanValue::LengthMm(mm) = sp.value {
            match classify_length_role(chars, spans, idx) {
                DimRole::Sill => sill_mm = Some(mm),
                DimRole::Width => width_mm = Some(mm),
                DimRole::Height => height_mm = Some(mm),
                DimRole::OffsetLeft => offset_left = Some(mm),
                DimRole::OffsetRight => offset_right = Some(mm),
                DimRole::OffsetFromStart => offset_from_start = Some(mm),
                DimRole::Unclassified if width_mm.is_none() => width_mm = Some(mm),
                _ => {}
            }
        }
    }

    let w = width_mm.unwrap_or(default_w);
    let h = height_mm.unwrap_or(default_h);
    let sill = sill_mm.unwrap_or(default_sill);
    if w <= 0.0
        || h <= 0.0
        || sill < 0.0
        || offset_left.is_some_and(|v| v < 0.0)
        || offset_right.is_some_and(|v| v < 0.0)
        || offset_from_start.is_some_and(|v| v < 0.0)
    {
        return VoiceExecutionResult::rejected(
            utterance,
            "Place opening",
            "opening width/height must be > 0 and sill/offsets must be >= 0",
        );
    }

    let wall_vec = end - start;
    let wall_len = wall_vec.length();
    let mid = wall_len * 0.5;
    // Align "left/right" with plan left (-X / -Y) when wall runs in reverse direction
    let left_sign = if wall_vec.x.abs() >= wall_vec.y.abs() {
        if wall_vec.x >= 0.0 {
            -1.0
        } else {
            1.0
        }
    } else if wall_vec.y >= 0.0 {
        -1.0
    } else {
        1.0
    };

    let offset_along_mm = if let Some(d_start) = offset_from_start {
        if left_sign < 0.0 {
            d_start
        } else {
            (wall_len - d_start).max(w * 0.5)
        }
    } else if let Some(dl) = offset_left {
        let candidate = mid + left_sign * dl;
        if candidate >= w * 0.5 && candidate <= wall_len - w * 0.5 {
            candidate
        } else {
            dl.clamp(w * 0.5, (wall_len - w * 0.5).max(w * 0.5))
        }
    } else if let Some(dr) = offset_right {
        let candidate = mid - left_sign * dr;
        candidate.clamp(w * 0.5, (wall_len - w * 0.5).max(w * 0.5))
    } else {
        mid
    };

    let id = doc.alloc_element_id();
    let label = match kind {
        OpeningKind::Window => "Window",
        OpeningKind::Door => "Door",
        OpeningKind::Archway => "Archway",
    };

    match doc.apply_op(Op::AddElement {
        element: BimElement::Opening {
            id,
            name: format!("{label} {id}"),
            host_wall_id,
            opening_kind: kind,
            offset_along_mm,
            width_mm: w,
            height_mm: h,
            sill_height_mm: sill,
            swing_positive: true,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Place {label} #{id} on wall #{host_wall_id} ({w:.0}x{h:.0} mm, sill={sill:.0} mm, offset={offset_along_mm:.0} mm)"
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Place opening", e.to_string()),
    }
}

fn execute_voice_columns(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension_opts(chars, spans, true) {
        return VoiceExecutionResult::clarify(utterance, "column_unit_clarify", q);
    }

    let circular = chars_contains_any(chars, &["圆", "round", "circular"]);
    let material = detect_material(chars, "Concrete");
    let raw_grid_pair = find_raw_grid_pair(chars, spans);

    let mut spacing_x = None;
    let mut spacing_y = None;
    let mut diameter_mm = None;
    let mut height_mm = 3300.0;

    if let Some((sx, sy, _, _)) = find_length_pair(chars, spans) {
        spacing_x = Some(sx);
        spacing_y = Some(sy);
    }

    for (idx, sp) in spans.iter().enumerate() {
        if let SpanValue::LengthMm(mm) = sp.value {
            match classify_length_role(chars, spans, idx) {
                DimRole::Spacing => {
                    spacing_x = Some(mm);
                    spacing_y = Some(mm);
                }
                DimRole::Diameter | DimRole::Width | DimRole::Thickness => diameter_mm = Some(mm),
                DimRole::Height => height_mm = mm,
                _ => {}
            }
        }
    }

    if let Some((raw_nx, raw_ny)) = raw_grid_pair {
        if !raw_nx.is_finite()
            || !raw_ny.is_finite()
            || raw_nx < 1.0
            || raw_ny < 1.0
            || (raw_nx - raw_nx.round()).abs() > 1e-6
            || (raw_ny - raw_ny.round()).abs() > 1e-6
        {
            return VoiceExecutionResult::domain_error_with_clarify(
                utterance,
                "Create column grid",
                format!(
                    "柱网行列数必须为正整数（总柱数上限 {MAX_COLUMN_GRID_COUNT}），当前输入为 {raw_nx}×{raw_ny}。"
                ),
            );
        }
        let nx_r = raw_nx.round();
        let ny_r = raw_ny.round();
        if nx_r > MAX_COLUMN_GRID_COUNT as f64 || ny_r > MAX_COLUMN_GRID_COUNT as f64 {
            return VoiceExecutionResult::domain_error_with_clarify(
                utterance,
                "Create column grid",
                format!(
                    "柱网数量超出安全上限（最大 {MAX_COLUMN_GRID_COUNT} 根柱），请缩小行列数（当前 {nx_r:.0}×{ny_r:.0}）。"
                ),
            );
        }
        let nx = nx_r as usize;
        let ny = ny_r as usize;
        let total = match validate_column_grid_dims(nx, ny) {
            Ok(t) => t,
            Err(e) => {
                return VoiceExecutionResult::domain_error_with_clarify(
                    utterance,
                    "Create column grid",
                    format!("柱网数量超出安全上限（最大 {MAX_COLUMN_GRID_COUNT} 根柱）：{e}"),
                );
            }
        };

        let sx = spacing_x.unwrap_or(3600.0);
        let sy = spacing_y.unwrap_or(sx);
        let d = diameter_mm.unwrap_or(300.0);
        if (nx > 1 && sx <= 0.0) || (ny > 1 && sy <= 0.0) || d <= 0.0 || height_mm <= 0.0 {
            return VoiceExecutionResult::rejected(
                utterance,
                "Create column grid",
                "column grid spacing, diameter, and height must be > 0 mm",
            );
        }

        let mut ops = Vec::with_capacity(total);
        for iy in 0..ny {
            for ix in 0..nx {
                let id = doc.alloc_element_id();
                ops.push(Op::AddElement {
                    element: BimElement::Column {
                        id,
                        name: format!("Col ({}, {})", ix + 1, iy + 1),
                        story_id: 1,
                        layer: "Columns".into(),
                        center: Vec2d::new(ix as f64 * sx, iy as f64 * sy),
                        width_mm: d,
                        depth_mm: d,
                        height_mm,
                        circular,
                        material: material.clone(),
                    },
                });
            }
        }

        return match doc.apply_op(Op::Batch { ops }) {
            Ok(rep) => VoiceExecutionResult::executed(
                utterance,
                format!(
                    "Generate {nx}x{ny} {}column grid (spacing {:.0}x{:.0} mm, d={:.0} mm, h={:.0} mm)",
                    if circular { "circular " } else { "" },
                    sx,
                    sy,
                    d,
                    height_mm
                ),
                rep,
            ),
            Err(e) => VoiceExecutionResult::rejected(utterance, "Create column grid", e.to_string()),
        };
    }

    if chars_contains_any(chars, &["柱网", "column grid", "阵列柱"]) {
        return VoiceExecutionResult::clarify(
            utterance,
            "column_grid_clarify",
            "请指明柱网的行列数量与柱距（例如：「生成4乘3的圆形木柱网，柱距3.6米，柱径300毫米，高3.3米」）。",
        );
    }

    let d = diameter_mm.unwrap_or(400.0);
    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::Column {
            id,
            name: format!("Column {id}"),
            story_id: 1,
            layer: "Columns".into(),
            center: Vec2d::ZERO,
            width_mm: d,
            depth_mm: d,
            height_mm,
            circular,
            material,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!("Create column #{id} (d={d:.0} mm, h={height_mm:.0} mm)"),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create column", e.to_string()),
    }
}

fn execute_voice_slab(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "slab_unit_clarify", q);
    }

    let mut dims = find_length_pair(chars, spans).map(|(w, d, _, _)| (Vec2d::ZERO, w, d));
    let mut thickness_mm = 200.0;
    let mut offset_mm = 0.0;

    for (idx, sp) in spans.iter().enumerate() {
        if let SpanValue::LengthMm(mm) = sp.value {
            match classify_length_role(chars, spans, idx) {
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Height => offset_mm = mm,
                _ => {}
            }
        }
    }

    if dims.is_none() {
        if let Some(bb) = doc.estimate_scene_bbox() {
            let sz = bb.size();
            if sz.x > 1.0 && sz.y > 1.0 {
                dims = Some((Vec2d::new(bb.min.x, bb.min.y), sz.x, sz.y));
            }
        }
    }

    let Some((origin, w, d)) = dims else {
        return VoiceExecutionResult::clarify(
            utterance,
            "slab_missing_dims",
            "请指明楼板的长宽尺寸（例如：「建一块12米乘8米、厚200毫米的楼板」）。",
        );
    };
    if w <= 0.0 || d <= 0.0 || thickness_mm <= 0.0 {
        return VoiceExecutionResult::rejected(
            utterance,
            "Create slab",
            "slab width, depth, and thickness must all be > 0 mm",
        );
    }

    let material = detect_material(chars, "Concrete");
    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::Slab {
            id,
            name: format!("Slab {id}"),
            story_id: 1,
            layer: "Slabs".into(),
            outer_loop: Document::rect_loop(origin.x, origin.y, w, d),
            holes: Vec::new(),
            thickness_mm,
            offset_mm,
            material,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!("Create slab #{id} ({w:.0}x{d:.0} mm, thick={thickness_mm:.0} mm)"),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create slab", e.to_string()),
    }
}

fn execute_voice_roof(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "roof_unit_clarify", q);
    }

    let mut pitch_deg = None;
    let mut overhang_mm = 600.0;
    let mut thickness_mm = 220.0;
    let mut elev_override = None;

    for (idx, sp) in spans.iter().enumerate() {
        match sp.value {
            SpanValue::AngleDeg(deg) => pitch_deg = Some(deg),
            SpanValue::BareNumber(v) => {
                let pre = bounded_prefix(chars, spans, idx, 8);
                if chars_contains_any(pre, &["坡度", "pitch", "slope"]) {
                    pitch_deg = Some(v);
                }
            }
            SpanValue::LengthMm(mm) => match classify_length_role(chars, spans, idx) {
                DimRole::Overhang => overhang_mm = mm,
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Height => elev_override = Some(mm),
                _ => {}
            },
            SpanValue::StepCount(_) => {}
        }
    }

    let existing_bbox = doc.estimate_scene_bbox();
    let footprint_spec = if let Some((w, d, _, _)) = find_length_pair(chars, spans) {
        let z = elev_override
            .or_else(|| existing_bbox.map(|bb| bb.max.z).filter(|&z| z > 0.0))
            .unwrap_or(3300.0);
        Some((Vec2d::ZERO, w, d, z))
    } else if let Some(bb) = existing_bbox {
        let sz = bb.size();
        if sz.x > 1.0 && sz.y > 1.0 {
            let z = elev_override.unwrap_or(if bb.max.z > 0.0 { bb.max.z } else { 3300.0 });
            Some((Vec2d::new(bb.min.x, bb.min.y), sz.x, sz.y, z))
        } else {
            None
        }
    } else {
        None
    };

    let Some((origin, w, d, base_elevation_mm)) = footprint_spec else {
        return VoiceExecutionResult::clarify(
            utterance,
            "roof_missing_footprint",
            "请指明屋顶覆盖尺寸（如「12米乘8米」），或先创建下方墙体/柱网后再添加屋顶。",
        );
    };
    if w <= 0.0 || d <= 0.0 || thickness_mm <= 0.0 || overhang_mm < 0.0 {
        return VoiceExecutionResult::rejected(
            utterance,
            "Create roof",
            "roof width, depth, thickness must be > 0 mm and overhang >= 0 mm",
        );
    }

    let ridge_along_x = !chars_contains_any(chars, &["脊沿y", "ridge y", "ridge along y"]);
    let resolved_pitch = pitch_deg.unwrap_or(22.0);
    let roof_kind = if chars_contains_any(chars, &["平屋顶", "平顶", "flat roof", "flat"]) {
        RoofKind::Flat
    } else if chars_contains_any(chars, &["单坡", "shed", "mono"]) {
        RoofKind::Shed {
            pitch_deg: resolved_pitch,
            overhang_mm,
        }
    } else {
        RoofKind::Gable {
            pitch_deg: resolved_pitch,
            ridge_along_x,
            overhang_mm,
        }
    };

    let material = detect_material(chars, "Roof Tile");
    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::Roof {
            id,
            name: format!("Roof {id}"),
            story_id: 1,
            layer: "Roofs".into(),
            footprint: Document::rect_loop(origin.x, origin.y, w, d),
            thickness_mm,
            base_elevation_mm,
            roof_kind,
            material,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Create roof #{id} ({w:.0}x{d:.0} mm at z={base_elevation_mm:.0} mm, pitch={resolved_pitch:.1} deg, overhang={overhang_mm:.0} mm)"
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create roof", e.to_string()),
    }
}

fn execute_voice_stair(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "stair_unit_clarify", q);
    }

    let mut width_mm = 1200.0;
    let mut total_rise_mm = 3300.0;
    let mut run_mm = None;
    let mut riser_count = None;

    for (idx, sp) in spans.iter().enumerate() {
        match sp.value {
            SpanValue::StepCount(n) => riser_count = Some(n),
            SpanValue::LengthMm(mm) => match classify_length_role(chars, spans, idx) {
                DimRole::Width => width_mm = mm,
                DimRole::Height | DimRole::Rise => total_rise_mm = mm,
                DimRole::Length => run_mm = Some(mm),
                _ => {}
            },
            _ => {}
        }
    }

    if width_mm <= 0.0 || total_rise_mm <= 0.0 || run_mm.is_some_and(|r| r <= 0.0) {
        return VoiceExecutionResult::rejected(
            utterance,
            "Create stair",
            "stair width, total rise, and run must all be > 0 mm",
        );
    }
    let steps = riser_count.unwrap_or_else(|| (total_rise_mm / 165.0).round().max(2.0) as u32);
    let riser_h = total_rise_mm / f64::from(steps);
    let tread = (620.0 - 2.0 * riser_h).clamp(260.0, 320.0);
    let run = run_mm.unwrap_or(tread * f64::from(steps));

    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::Stair {
            id,
            name: format!("Stair {id}"),
            story_id: 1,
            layer: "Stairs".into(),
            start: Vec2d::ZERO,
            end: Vec2d::new(run, 0.0),
            width_mm,
            total_rise_mm,
            riser_count: steps,
            slab_thickness_mm: 180.0,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Create stair #{id} (run={run:.0} mm, width={width_mm:.0} mm, rise={total_rise_mm:.0} mm, steps={steps})"
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create stair", e.to_string()),
    }
}

fn is_nurbs_vault_utterance(chars: &[char]) -> bool {
    chars_contains_any(
        chars,
        &[
            "双曲",
            "筒拱",
            "拱形屋顶",
            "拱形雨棚",
            "拱顶",
            "拱壳",
            "穹顶",
            "薄壳",
            "壳体",
            "曲面屋顶",
            "曲面雨棚",
            "自由曲面",
            "雨棚",
            "double-curved",
            "doubly curved",
            "barrel vault",
            "shell roof",
        ],
    ) || chars_contains_any_word_ci(
        chars,
        &["vault", "vaulted", "canopy", "hypar", "hyperbolic", "nurbs"],
    )
}

fn execute_voice_vault(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "vault_unit_clarify", q);
    }

    let mut span_mm: Option<f64> = None;
    let mut depth_mm: Option<f64> = None;
    let mut rise_mm: Option<f64> = None;
    let mut height_fallback: Option<f64> = None;
    let mut elev_override: Option<f64> = None;
    let mut thickness_mm = 120.0;
    let mut pair_indices = None;

    if let Some((w, d, i0, i1)) = find_length_pair(chars, spans) {
        span_mm = Some(w);
        depth_mm = Some(d);
        pair_indices = Some((i0, i1));
    }

    let roles = classify_all_length_roles(chars, spans);
    for (idx, sp) in spans.iter().enumerate() {
        if pair_indices.is_some_and(|(i0, i1)| idx == i0 || idx == i1) {
            continue;
        }
        if let SpanValue::LengthMm(mm) = sp.value {
            match roles[idx] {
                DimRole::Rise => {
                    if let Some(prev) = rise_mm {
                        if (prev - mm).abs() > 1e-6 {
                            return VoiceExecutionResult::clarify(
                                utterance,
                                "vault_conflicting_rise",
                                "检测到多个相互冲突的矢高数值，请只指明唯一的矢高（rise）。",
                            );
                        }
                    }
                    rise_mm = Some(mm);
                }
                DimRole::Elevation => elev_override = Some(mm),
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Length | DimRole::Width => {
                    if span_mm.is_none() {
                        span_mm = Some(mm);
                    } else if depth_mm.is_none() {
                        depth_mm = Some(mm);
                    } else {
                        return VoiceExecutionResult::clarify(
                            utterance,
                            "vault_conflicting_dims",
                            "跨度与进深/宽度尺寸重复或冲突，请明确指明唯一一组跨度与进深。",
                        );
                    }
                }
                DimRole::Depth => {
                    if depth_mm.is_none() {
                        depth_mm = Some(mm);
                    } else if span_mm.is_none() {
                        span_mm = Some(mm);
                    } else {
                        return VoiceExecutionResult::clarify(
                            utterance,
                            "vault_conflicting_dims",
                            "检测到多个相互冲突的进深数值，请明确指明唯一的跨度与进深。",
                        );
                    }
                }
                DimRole::Height => height_fallback = Some(mm),
                DimRole::Unclassified => {
                    if span_mm.is_none() {
                        span_mm = Some(mm);
                    } else if depth_mm.is_none() {
                        depth_mm = Some(mm);
                    } else if rise_mm.is_none() {
                        rise_mm = Some(mm);
                    }
                }
                _ => {}
            }
        }
    }

    let existing_bbox = doc.estimate_scene_bbox();
    let mut origin_xy = Vec2d::ZERO;
    if span_mm.is_none() || depth_mm.is_none() {
        if let Some(bb) = existing_bbox {
            let sz = bb.size();
            if sz.x > 1.0 && sz.y > 1.0 {
                origin_xy = Vec2d::new(bb.min.x, bb.min.y);
                span_mm.get_or_insert(sz.x);
                depth_mm.get_or_insert(sz.y);
            }
        }
    }

    let (Some(span), Some(depth)) = (span_mm, depth_mm) else {
        return VoiceExecutionResult::clarify(
            utterance,
            "vault_missing_dims",
            "请指明双曲拱顶/雨棚的跨度与进深（例如：「生成跨度12米、深8米、矢高1.8米的双曲拱形屋顶」）。",
        );
    };

    let resolved_rise = rise_mm.or(height_fallback).unwrap_or(1800.0);
    let base_elevation_mm = elev_override
        .or_else(|| {
            if rise_mm.is_some() {
                height_fallback
            } else {
                None
            }
        })
        .or_else(|| existing_bbox.map(|bb| bb.max.z).filter(|&z| z > 0.0))
        .unwrap_or(3300.0);

    if span <= 0.0 || depth <= 0.0 || resolved_rise <= 0.0 || thickness_mm < 0.0 {
        return VoiceExecutionResult::rejected(
            utterance,
            "Create NURBS vault",
            "vault span, depth, and rise must be > 0 mm and thickness >= 0 mm",
        );
    }

    let eave_ratio = if chars_contains_any(chars, &["筒拱", "单曲", "barrel"]) {
        1.0
    } else if chars_contains_any(chars, &["马鞍", "双曲抛物", "hypar", "hyperbolic"]) {
        1.15
    } else {
        0.85
    };

    let surface = match build_nurbs_vault_surface(
        Vec3d::new(origin_xy.x, origin_xy.y, base_elevation_mm),
        span,
        depth,
        resolved_rise,
        eave_ratio,
        thickness_mm,
    ) {
        Ok(s) => s,
        Err(e) => {
            return VoiceExecutionResult::rejected(utterance, "Create NURBS vault", e.to_string());
        }
    };

    let material = detect_material(chars, "Timber");
    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::NurbsSurface {
            id,
            name: format!("NURBS Vault {id}"),
            story_id: 1,
            layer: "Roofs".into(),
            surface,
            material,
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!(
                "Create NURBS vault #{id} (span={span:.0} mm, depth={depth:.0} mm, rise={resolved_rise:.0} mm, z={base_elevation_mm:.0} mm)"
            ),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Create NURBS vault", e.to_string()),
    }
}

fn execute_voice_room(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
    spans: &[ScannedSpan],
) -> VoiceExecutionResult {
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "room_unit_clarify", q);
    }

    let room_name = if chars_contains_ci(chars, "客厅") {
        "客厅"
    } else if chars_contains_ci(chars, "主卧") {
        "主卧"
    } else if chars_contains_ci(chars, "卧室") {
        "卧室"
    } else if chars_contains_ci(chars, "茶室") {
        "茶室"
    } else if chars_contains_ci(chars, "书房") {
        "书房"
    } else if chars_contains_ci(chars, "展厅") {
        "展厅"
    } else if chars_contains_ci(chars, "living room") {
        "Living Room"
    } else {
        "Room"
    };

    let spec = if let Some((w, d, _, _)) = find_length_pair(chars, spans) {
        Some((Vec2d::ZERO, w, d))
    } else if let Some(bb) = doc.estimate_scene_bbox() {
        let sz = bb.size();
        (sz.x > 1.0 && sz.y > 1.0).then_some((Vec2d::new(bb.min.x, bb.min.y), sz.x, sz.y))
    } else {
        None
    };

    let Some((origin, w, d)) = spec else {
        return VoiceExecutionResult::clarify(
            utterance,
            "room_missing_dims",
            "请指明房间的长宽尺寸（例如：「定义一个6米乘4米的客厅」）。",
        );
    };
    if w <= 0.0 || d <= 0.0 {
        return VoiceExecutionResult::rejected(
            utterance,
            "Define room",
            "room width and depth must be > 0 mm",
        );
    }

    let id = doc.alloc_element_id();
    match doc.apply_op(Op::AddElement {
        element: BimElement::Room {
            id,
            name: room_name.to_string(),
            story_id: 1,
            category: "Interior".into(),
            boundary: Document::rect_loop(origin.x, origin.y, w, d),
        },
    }) {
        Ok(rep) => VoiceExecutionResult::executed(
            utterance,
            format!("Define room '{room_name}' #{id} ({w:.0}x{d:.0} mm)"),
            rep,
        ),
        Err(e) => VoiceExecutionResult::rejected(utterance, "Define room", e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mrarch_core::{BimElement, Document, Op, OpeningKind, RoofKind};

    #[test]
    fn mandarin_numerals_and_colloquial_lengths_parse_accurately() {
        assert!((parse_chinese_number("三点三").unwrap() - 3.3).abs() < 1e-9);
        assert!((parse_chinese_number("十二").unwrap() - 12.0).abs() < 1e-9);
        assert!((parse_chinese_number("两百四十").unwrap() - 240.0).abs() < 1e-9);
        assert!((parse_chinese_number("两百四").unwrap() - 240.0).abs() < 1e-9);
        assert!((parse_chinese_number("一百零五").unwrap() - 105.0).abs() < 1e-9);
        assert!((parse_chinese_number("零点三").unwrap() - 0.3).abs() < 1e-9);
        assert!((parse_chinese_number("２.４").unwrap() - 2.4).abs() < 1e-9);
        assert!(parse_chinese_number("不是数字").is_none());

        let cases = [
            ("2.4米", 2400.0),
            ("150毫米", 150.0),
            ("30cm", 300.0),
            ("3.6m", 3600.0),
            ("6000mm", 6000.0),
            ("２.４米", 2400.0),
            ("三点三米", 3300.0),
            ("十二米", 12000.0),
            ("两米四", 2400.0),
            ("两米零五", 2050.0),
            ("一米半", 1500.0),
            ("三米六", 3600.0),
            ("零点三米", 300.0),
            ("240厚", 240.0),
        ];
        for (input, expected) in cases {
            let got = extract_length_mm(input)
                .unwrap_or_else(|| panic!("failed to extract length from '{input}'"));
            assert!(
                (got - expected).abs() < 1e-6,
                "for '{input}': expected {expected}, got {got}"
            );
        }
    }

    #[test]
    fn bilingual_wall_voice_commands_zh_and_en() {
        let mut doc_zh = Document::new("ZHWall");
        let res_zh = parse_and_execute_voice(&mut doc_zh, "沿X轴建一道6米长、240厚、3.3米高的外墙");
        assert!(res_zh.executed, "{res_zh:?}");
        assert_eq!(doc_zh.elements.len(), 1);

        let mut doc_en = Document::new("ENWall");
        let res_en = parse_and_execute_voice(
            &mut doc_en,
            "Build a 6m long 240mm thick 3.3m high wall along X",
        );
        assert!(res_en.executed, "{res_en:?}");
        match (
            doc_zh.elements.get(&1).unwrap(),
            doc_en.elements.get(&1).unwrap(),
        ) {
            (
                BimElement::Wall {
                    end: e1,
                    thickness_mm: t1,
                    height_mm: h1,
                    ..
                },
                BimElement::Wall {
                    end: e2,
                    thickness_mm: t2,
                    height_mm: h2,
                    ..
                },
            ) => {
                assert_eq!(*e1, Vec2d::new(6000.0, 0.0));
                assert_eq!(*e1, *e2);
                assert_eq!(*t1, 240.0);
                assert_eq!(*t1, *t2);
                assert_eq!(*h1, 3300.0);
                assert_eq!(*h1, *h2);
            }
            _ => panic!("expected Walls"),
        }
    }

    #[test]
    fn courtyard_walls_deictic_and_cardinal_openings_workflow() {
        let mut doc = Document::new("CourtyardVoice");

        // 1. Create 12m x 8m enclosed courtyard walls (h = 3.6m)
        let r1 = parse_and_execute_voice(&mut doc, "建一个12米乘8米的围合庭院墙体，高度3.6米");
        assert!(r1.executed);
        assert_eq!(r1.delta_report.as_ref().unwrap().added_ids.len(), 4);

        // 2. Select East wall (#2) and place window via deictic "这面墙"
        doc.apply_op(Op::SetSelection { ids: vec![2] }).unwrap();
        let r2 = parse_and_execute_voice(
            &mut doc,
            "在这面墙正中开一扇2.4米宽、2.1米高的落地窗，窗台高150毫米",
        );
        assert!(r2.executed, "{r2:?}");
        match doc.elements.get(&5).unwrap() {
            BimElement::Opening {
                host_wall_id,
                opening_kind,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => {
                assert_eq!(*host_wall_id, 2);
                assert_eq!(*opening_kind, OpeningKind::Window);
                assert!((offset_along_mm - 4000.0).abs() < 1e-6);
                assert!((width_mm - 2400.0).abs() < 1e-6);
                assert!((height_mm - 2100.0).abs() < 1e-6);
                assert!((sill_height_mm - 150.0).abs() < 1e-6);
            }
            other => panic!("expected Opening, got {other:?}"),
        }

        // 3. Place door on cardinal South wall ("南墙") shifted 1.5m left of center
        let r3 = parse_and_execute_voice(&mut doc, "在南墙偏左1.5米处开一扇1.2米宽的门");
        assert!(r3.executed, "{r3:?}");
        match doc.elements.get(&6).unwrap() {
            BimElement::Opening {
                host_wall_id,
                opening_kind,
                offset_along_mm,
                width_mm,
                sill_height_mm,
                ..
            } => {
                assert_eq!(*host_wall_id, 1); // South wall has min centroid Y = 0
                assert_eq!(*opening_kind, OpeningKind::Door);
                assert!((offset_along_mm - 4500.0).abs() < 1e-6); // 6000 - 1500
                assert!((width_mm - 1200.0).abs() < 1e-6);
                assert_eq!(*sill_height_mm, 0.0);
            }
            other => panic!("expected Door, got {other:?}"),
        }

        // 4. English deictic window on North wall (#3)
        doc.apply_op(Op::SetSelection { ids: vec![3] }).unwrap();
        let r4 = parse_and_execute_voice(&mut doc, "Put a 2.4m wide window centered in this wall");
        assert!(r4.executed, "{r4:?}");
    }

    #[test]
    fn column_grid_slab_roof_stair_room_section_and_undo_voice_commands() {
        let mut doc = Document::new("FullBuildingVoice");

        let cg = parse_and_execute_voice(
            &mut doc,
            "生成4乘3的圆形木柱网，柱距3.6米，柱径300毫米，高3.3米",
        );
        assert!(cg.executed, "{cg:?}");
        assert_eq!(cg.delta_report.as_ref().unwrap().added_ids.len(), 12);

        let sl = parse_and_execute_voice(&mut doc, "建一块12米乘8米、厚200毫米的楼板");
        assert!(sl.executed, "{sl:?}");
        assert!((doc.gross_floor_area_m2() - 96.0).abs() < 1e-6);

        let rf = parse_and_execute_voice(&mut doc, "加上坡度22度的双坡屋顶，挑檐800毫米");
        assert!(rf.executed, "{rf:?}");
        let roof_el = doc.elements.values().last().unwrap();
        match roof_el {
            BimElement::Roof {
                roof_kind:
                    RoofKind::Gable {
                        pitch_deg,
                        overhang_mm,
                        ..
                    },
                ..
            } => {
                assert!((pitch_deg - 22.0).abs() < 1e-6);
                assert!((overhang_mm - 800.0).abs() < 1e-6);
            }
            other => panic!("expected Gable Roof, got {other:?}"),
        }

        let st = parse_and_execute_voice(&mut doc, "建一部宽1.2米、高3.3米的楼梯");
        assert!(st.executed, "{st:?}");

        let rm = parse_and_execute_voice(&mut doc, "定义一个6米乘4米的茶室");
        assert!(rm.executed, "{rm:?}");

        let sec_on = parse_and_execute_voice(&mut doc, "在1.5米高度做水平剖切");
        assert!(sec_on.executed);
        assert!(doc.section_plane.enabled);
        assert!((doc.section_plane.origin.z - 1500.0).abs() < 1e-6);

        let sec_off = parse_and_execute_voice(&mut doc, "关闭剖切");
        assert!(sec_off.executed);
        assert!(!doc.section_plane.enabled);

        let rev_before_undo = doc.revision;
        let undo_res = parse_and_execute_voice(&mut doc, "撤销上一步");
        assert!(undo_res.executed);
        assert_eq!(doc.revision, rev_before_undo + 1);
        assert!(doc.section_plane.enabled);

        let redo_res = parse_and_execute_voice(&mut doc, "redo");
        assert!(redo_res.executed);
        assert!(!doc.section_plane.enabled);
    }

    #[test]
    fn ambiguous_utterances_return_clarification_with_zero_document_mutation() {
        let mut doc = Document::new("AmbiguityGuard");
        parse_and_execute_voice(&mut doc, "建一个12米乘8米的围合庭院墙体，高度3.6米");
        doc.apply_op(Op::SetSelection { ids: vec![] }).unwrap();
        let rev_before = doc.revision;
        let count_before = doc.elements.len();

        // Multiple walls and empty selection -> must ask clarification and NOT guess
        let amb1 = parse_and_execute_voice(&mut doc, "开一扇窗");
        assert!(!amb1.executed);
        assert!(amb1.delta_report.is_none());
        assert!(amb1.clarification_question.is_some());
        assert_eq!(doc.revision, rev_before);
        assert_eq!(doc.elements.len(), count_before);

        // Deictic "这面墙" when 0 walls selected -> must ask clarification
        let amb2 = parse_and_execute_voice(&mut doc, "在这面墙正中开一扇2米宽的窗");
        assert!(!amb2.executed);
        assert!(amb2.clarification_question.is_some());
        assert_eq!(doc.revision, rev_before);

        // Bare small number without unit ("高 3.3") -> unit clarification
        let amb3 = parse_and_execute_voice(&mut doc, "沿X轴建一道6米长、高3.3的外墙");
        assert!(!amb3.executed);
        assert!(amb3.clarification_question.is_some());
        assert_eq!(doc.revision, rev_before);
    }

    #[test]
    fn utf8_multibyte_emoji_and_fullwidth_utterances_never_panic() {
        let mut doc = Document::new("UTF8Stress");
        let exotic_inputs = [
            "🏠✨ 沿X轴建一道６米长、２４０厚、三点三米高的外墙 🧱👨‍👩‍👧‍👦",
            "🪟🔥 在这面墙正中开一扇两米四宽、两米零五高的窗 🎌",
            "🌲🎋 生成４乘３的圆形木柱网，柱距三米六，柱径300毫米 🏯",
            "？！。、——……「」『』【】🇺🇸🇨🇳🏳️‍🌈\u{200D}\u{FE0F}",
            "   ",
            "",
        ];

        for utterance in exotic_inputs {
            let _ = parse_chinese_number(utterance);
            let _ = extract_length_mm(utterance);
            let _ = parse_and_execute_voice(&mut doc, utterance);
        }
        // First and third exotic utterances are valid modeling commands and succeeded!
        assert_eq!(doc.elements.len(), 13);
    }

    #[test]
    fn voice_transcript_whisper_config_and_injection_safe_mac_say_args() {
        let payload = r#"{"text":"关闭剖切","language":"zh","confidence":0.97,"is_final":true,"timestamp_ms":1234}"#;
        let vt = VoiceTranscript::from_json(payload).unwrap();
        assert_eq!(vt.text, "关闭剖切");
        assert_eq!(vt.language.as_deref(), Some("zh"));
        let round = VoiceTranscript::from_json(&vt.to_json().unwrap()).unwrap();
        assert_eq!(vt, round);

        // Verify shell metacharacters & leading `-o` option injection are neutralized via `--`
        let malicious = "-o /tmp/pwned.aiff; $(rm -rf /)\n`whoami`";
        let args_en = mac_say_args(malicious);
        assert_eq!(args_en[0], "-v");
        assert_eq!(args_en[1], "Samantha");
        assert_eq!(args_en[2], "--");
        assert!(!args_en[3].contains('\n'));

        let args_zh = mac_say_args("已创建南墙窗户");
        assert_eq!(args_zh[1], "Tingting");
        assert_eq!(args_zh[2], "--");

        let cfg = WhisperAdapterConfig::default();
        let cli_args = cfg.build_cli_args("/tmp/utterance.wav");
        assert!(cli_args.contains(&"-oj".to_string()));
        assert_eq!(
            cli_args.last().map(String::as_str),
            Some("/tmp/utterance.wav")
        );
    }

    #[test]
    fn cardinal_wall_extremes_resolve_all_four_directions_and_detect_ties() {
        let mut doc = Document::new("CardinalExtremes");
        parse_and_execute_voice(&mut doc, "建一个12米乘8米的围合庭院墙体");
        // Wall 1: South (y=0), Wall 2: East (x=12000), Wall 3: North (y=8000), Wall 4: West (x=0)

        let e_res = parse_and_execute_voice(&mut doc, "Put a 1.8m wide window in the east wall");
        assert!(e_res.executed);
        let n_res = parse_and_execute_voice(&mut doc, "在北墙正中开一扇1.5米宽的窗");
        assert!(n_res.executed);
        let w_res = parse_and_execute_voice(&mut doc, "在西墙正中开一扇1米宽的门");
        assert!(w_res.executed);

        // Add a second collinear South wall at y=0 to create a tie for min centroid Y
        doc.apply_op(Op::AddElement {
            element: BimElement::Wall {
                id: 100,
                name: "South Wing".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(14000.0, 0.0),
                end: Vec2d::new(18000.0, 0.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        })
        .unwrap();
        let rev = doc.revision;
        let tied = parse_and_execute_voice(&mut doc, "在南墙正中开一扇窗");
        assert!(!tied.executed);
        assert!(tied.clarification_question.is_some());
        assert_eq!(doc.revision, rev);
    }

    #[test]
    fn deictic_multi_wall_selection_refuses_to_guess() {
        let mut doc = Document::new("MultiSelectDeictic");
        parse_and_execute_voice(&mut doc, "建一个10米乘6米的围合庭院墙体");
        doc.apply_op(Op::SetSelection { ids: vec![1, 2] }).unwrap();
        let rev = doc.revision;

        let res =
            parse_and_execute_voice(&mut doc, "Put a 2m wide window centered in selected wall");
        assert!(!res.executed);
        assert!(res.clarification_question.is_some());
        assert_eq!(doc.revision, rev);
    }

    #[test]
    fn archway_voice_excludes_glazing_area_and_supports_delete_wall() {
        let mut doc = Document::new("ArchwayAndDelete");
        parse_and_execute_voice(&mut doc, "建一个10米乘8米的围合庭院墙体");
        let arch = parse_and_execute_voice(&mut doc, "在南墙正中开一个1.5米宽、2.4米高的拱门");
        assert!(arch.executed, "{arch:?}");
        assert_eq!(doc.glazing_area_m2(), 0.0);

        let del = parse_and_execute_voice(&mut doc, "删除南墙");
        assert!(del.executed, "{del:?}");
        // Deleting South wall cascades its hosted archway
        assert_eq!(del.delta_report.as_ref().unwrap().removed_ids.len(), 2);
    }

    #[test]
    fn empty_document_roof_and_slab_without_dimensions_ask_clarification() {
        let mut doc = Document::new("EmptyClarify");
        let rf = parse_and_execute_voice(&mut doc, "加上坡度22度的双坡屋顶，挑檐800毫米");
        assert!(!rf.executed);
        assert!(rf.clarification_question.is_some());

        let sl = parse_and_execute_voice(&mut doc, "建一块厚200毫米的楼板");
        assert!(!sl.executed);
        assert!(sl.clarification_question.is_some());
        assert_eq!(doc.revision, 0);
        assert!(doc.elements.is_empty());
    }

    #[test]
    fn regression_p0_c1_and_p1_6_5_delete_window_preserves_host_wall_negation_and_category_guard() {
        let mut doc = Document::new("SafeVoiceDelete");
        parse_and_execute_voice(&mut doc, "建一个12米乘8米的围合庭院墙体");
        // South wall is #1; place Window #5 and Door #6 on South wall
        let win1 = parse_and_execute_voice(&mut doc, "在南墙正中开一扇1.8米宽的窗");
        assert!(win1.executed);
        let door1 = parse_and_execute_voice(&mut doc, "在南墙偏左2.5米处开一扇1米宽的门");
        assert!(door1.executed);
        assert_eq!(doc.elements.len(), 6);

        // 1. Negated delete must NOT mutate revision, selection, elements, or next_element_id
        doc.apply_op(Op::SetSelection { ids: vec![1] }).unwrap();
        let rev_before_neg = doc.revision;
        let next_id_before_neg = doc.next_element_id;
        for negated in ["不要删除南墙", "别删这面墙", "Don't delete the south wall"] {
            let neg_res = parse_and_execute_voice(&mut doc, negated);
            assert!(!neg_res.executed, "{negated} should not execute");
            assert_eq!(doc.revision, rev_before_neg);
            assert_eq!(doc.active_selection, vec![1]);
            assert_eq!(doc.next_element_id, next_id_before_neg);
            assert_eq!(doc.elements.len(), 6);
        }

        // 2. Category mismatch against active selection ("删除屋顶" while Wall #1 is selected) must NOT delete selection
        let mismatch = parse_and_execute_voice(&mut doc, "删除屋顶");
        assert!(!mismatch.executed);
        assert!(mismatch.clarification_question.is_some());
        assert!(doc.elements.contains_key(&1));

        // 3. "删除南墙上的窗" must delete ONLY Window #5 — preserving South Wall #1 and Door #6!
        let del_zh = parse_and_execute_voice(&mut doc, "删除南墙上的窗");
        assert!(del_zh.executed, "{del_zh:?}");
        assert_eq!(del_zh.delta_report.as_ref().unwrap().removed_ids, vec![5]);
        assert!(doc.elements.contains_key(&1), "South wall #1 must remain");
        assert!(doc.elements.contains_key(&6), "Door #6 must remain");

        // 4. English "delete the window on the south wall" also deletes ONLY the window
        let win2 = parse_and_execute_voice(&mut doc, "Put a 1.5m wide window in the south wall");
        assert!(win2.executed);
        let win2_id = win2.delta_report.unwrap().added_ids[0];
        let del_en = parse_and_execute_voice(&mut doc, "delete the window on the south wall");
        assert!(del_en.executed, "{del_en:?}");
        assert_eq!(
            del_en.delta_report.as_ref().unwrap().removed_ids,
            vec![win2_id]
        );
        assert!(doc.elements.contains_key(&1));
        assert!(doc.elements.contains_key(&6));

        // 5. Selecting all elements (walls + hosted door) and saying "delete selected" cascades cleanly
        let all_ids: Vec<ElementId> = doc.elements.keys().copied().collect();
        doc.apply_op(Op::SetSelection { ids: all_ids }).unwrap();
        let del_all = parse_and_execute_voice(&mut doc, "delete selected");
        assert!(del_all.executed, "{del_all:?}");
        assert!(doc.elements.is_empty());
    }

    #[test]
    fn regression_p0_c2_voice_column_grid_2500_cap_and_bounds() {
        let mut doc = Document::new("VoiceColGridCap");
        for over in [
            "生成101乘100的柱网",
            "生成51乘50的柱网",
            "生成100000乘100000的柱网",
            "生成0乘4的柱网",
        ] {
            let res = parse_and_execute_voice(&mut doc, over);
            assert!(!res.executed, "{over} must be rejected");
            assert_eq!(doc.revision, 0);
            assert_eq!(doc.next_element_id, 1);
            assert!(doc.elements.is_empty());
        }

        let ok = parse_and_execute_voice(&mut doc, "生成50乘50的柱网");
        assert!(ok.executed, "{ok:?}");
        assert_eq!(
            ok.delta_report.unwrap().added_ids.len(),
            MAX_COLUMN_GRID_COUNT
        );
    }

    #[test]
    fn regression_p1_6_5_mandarin_compound_length_boundaries_and_roof_bare_unit_guard() {
        // "6米240毫米厚" must split into 6000 mm length + 240 mm thickness (NEVER 6240 mm!)
        let mut doc1 = Document::new("UnpunctuatedMm");
        let r1 = parse_and_execute_voice(&mut doc1, "建一道6米240毫米厚的外墙");
        assert!(r1.executed, "{r1:?}");
        match doc1.elements.get(&1).unwrap() {
            BimElement::Wall {
                end, thickness_mm, ..
            } => {
                assert_eq!(*end, Vec2d::new(6000.0, 0.0));
                assert!((thickness_mm - 240.0).abs() < 1e-9);
            }
            other => panic!("expected Wall, got {other:?}"),
        }

        // "6米240厚" must split into 6000 mm length + 240 mm thickness
        let mut doc2 = Document::new("UnpunctuatedShorthand");
        let r2 = parse_and_execute_voice(&mut doc2, "建一道6米240厚的外墙");
        assert!(r2.executed, "{r2:?}");
        match doc2.elements.get(&1).unwrap() {
            BimElement::Wall {
                end, thickness_mm, ..
            } => {
                assert_eq!(*end, Vec2d::new(6000.0, 0.0));
                assert!((thickness_mm - 240.0).abs() < 1e-9);
            }
            other => panic!("expected Wall, got {other:?}"),
        }

        // "2.4米30厘米厚" (decimal base) must split into 2400 mm length + 300 mm thickness
        let mut doc3 = Document::new("DecimalPlusCm");
        let r3 = parse_and_execute_voice(&mut doc3, "建一道2.4米30厘米厚的外墙");
        assert!(r3.executed, "{r3:?}");
        match doc3.elements.get(&1).unwrap() {
            BimElement::Wall {
                end, thickness_mm, ..
            } => {
                assert_eq!(*end, Vec2d::new(2400.0, 0.0));
                assert!((thickness_mm - 300.0).abs() < 1e-9);
            }
            other => panic!("expected Wall, got {other:?}"),
        }

        // Roof bare-number unit guard ("高3.3" / "厚20") asks clarification, while "坡度22" works
        let mut roof_doc = Document::new("RoofUnitGuard");
        parse_and_execute_voice(&mut roof_doc, "建一个12米乘8米的围合庭院墙体");
        let rev = roof_doc.revision;

        let bare_h = parse_and_execute_voice(&mut roof_doc, "加一个高3.3的双坡屋顶");
        assert!(!bare_h.executed);
        assert!(bare_h.clarification_question.is_some());
        assert_eq!(roof_doc.revision, rev);

        let bare_t = parse_and_execute_voice(&mut roof_doc, "加一个厚20的双坡屋顶");
        assert!(!bare_t.executed);
        assert!(bare_t.clarification_question.is_some());
        assert_eq!(roof_doc.revision, rev);

        let valid_pitch = parse_and_execute_voice(&mut roof_doc, "加上坡度22的双坡屋顶");
        assert!(valid_pitch.executed, "{valid_pitch:?}");
    }

    #[test]
    fn regression_p1_c6_multi_cardinal_and_contradictory_deictic_wall_refs_clarify() {
        let mut doc = Document::new("MultiWallRefs");
        parse_and_execute_voice(&mut doc, "建一个12米乘8米的围合庭院墙体");
        // Wall #1 = South, Wall #3 = North
        let rev = doc.revision;

        // Multiple cardinal directions ("南墙或北墙") must ask clarification
        let multi_dir = parse_and_execute_voice(&mut doc, "在南墙或北墙开一扇窗");
        assert!(!multi_dir.executed);
        assert!(multi_dir.clarification_question.is_some());
        assert_eq!(doc.revision, rev);

        // North wall (#3) selected, but utterance says "在这面墙也就是南墙开窗" -> conflict!
        doc.apply_op(Op::SetSelection { ids: vec![3] }).unwrap();
        let rev_sel = doc.revision;
        let conflict = parse_and_execute_voice(&mut doc, "在这面墙也就是南墙开窗");
        assert!(!conflict.executed);
        assert!(conflict.clarification_question.is_some());
        assert_eq!(doc.revision, rev_sel);

        // South wall (#1) selected and utterance says "在这面墙也就是南墙开窗" -> agrees on #1!
        doc.apply_op(Op::SetSelection { ids: vec![1] }).unwrap();
        let agreed = parse_and_execute_voice(&mut doc, "在这面墙也就是南墙开窗");
        assert!(agreed.executed, "{agreed:?}");
    }

    #[test]
    fn regression_p1_c7_c8_and_p2_6_7_6_9_negative_elevations_imperial_and_whisper_transcript() {
        let mut doc = Document::new("NegElevAndWhisper");

        // Negative Mandarin colloquial & English section elevations
        let neg_zh = parse_and_execute_voice(&mut doc, "剖切负一米半");
        assert!(neg_zh.executed, "{neg_zh:?}");
        assert!(doc.section_plane.enabled);
        assert!((doc.section_plane.origin.z - (-1500.0)).abs() < 1e-6);

        let neg_en = parse_and_execute_voice(&mut doc, "section cut at -2.5m");
        assert!(neg_en.executed, "{neg_en:?}");
        assert!((doc.section_plane.origin.z - (-2500.0)).abs() < 1e-6);

        // Zero or negative wall length fails domain check without consuming next_element_id
        assert_eq!(doc.next_element_id, 1);
        let zero_wall = parse_and_execute_voice(&mut doc, "建一道0米长的墙");
        assert!(!zero_wall.executed);
        assert_eq!(doc.next_element_id, 1);
        let neg_wall = parse_and_execute_voice(&mut doc, "建一道负6米长的墙");
        assert!(!neg_wall.executed);
        assert_eq!(doc.next_element_id, 1);

        // Imperial feet/inches parse accurately without hijacking English preposition "in"
        assert!((extract_length_mm("10 feet").unwrap() - 3048.0).abs() < 1e-6);
        assert!((extract_length_mm("12 inches").unwrap() - 304.8).abs() < 1e-6);
        assert!((extract_length_mm("12in").unwrap() - 304.8).abs() < 1e-6);

        // whisper.cpp `-oj` JSON schema + interim `is_final: false` guard
        let whisper_oj = r#"{
            "result": { "language": "zh" },
            "transcription": [
                { "text": " 关闭剖切 " }
            ]
        }"#;
        let mut vt = VoiceTranscript::from_whisper_json(whisper_oj).unwrap();
        assert_eq!(vt.text, "关闭剖切");
        assert_eq!(vt.language.as_deref(), Some("zh"));

        vt.is_final = false;
        let rev_before = doc.revision;
        let interim = execute_voice_transcript(&mut doc, &vt);
        assert!(!interim.executed);
        assert_eq!(doc.revision, rev_before);
        assert!(doc.section_plane.enabled);

        vt.is_final = true;
        let final_res = execute_voice_transcript(&mut doc, &vt);
        assert!(final_res.executed);
        assert!(!doc.section_plane.enabled);
    }

    #[test]
    fn bilingual_nurbs_vault_and_canopy_voice_modeling_zh_and_en() {
        use crate::nurbs_geom::eval_nurbs_surface;

        // 1. Exact Mandarin utterance from deliverable spec
        let mut doc_zh = Document::new("ZHVault");
        let res_zh =
            parse_and_execute_voice(&mut doc_zh, "生成跨度12米、深8米、矢高1.8米的双曲拱形屋顶");
        assert!(res_zh.executed, "{res_zh:?}");
        assert_eq!(doc_zh.elements.len(), 1);

        // 2. Exact English utterance from deliverable spec
        let mut doc_en = Document::new("ENVault");
        let res_en = parse_and_execute_voice(
            &mut doc_en,
            "Create a 12m span 8m deep 1.8m rise vaulted canopy",
        );
        assert!(res_en.executed, "{res_en:?}");
        assert_eq!(doc_en.elements.len(), 1);

        for d in [&doc_zh, &doc_en] {
            match d.elements.get(&1).unwrap() {
                BimElement::NurbsSurface { surface, .. } => {
                    assert!(surface.is_valid_shape());
                    let bb = surface.control_bbox().unwrap();
                    assert!((bb.size().x - 12_000.0).abs() < 1e-3);
                    assert!((bb.size().y - 8_000.0).abs() < 1e-3);
                    let apex = eval_nurbs_surface(surface, 0.5, 0.5);
                    assert!((apex.z - (3_300.0 + 1_800.0)).abs() < 1e-3);
                }
                other => panic!("expected BimElement::NurbsSurface, got {other:?}"),
            }
        }

        // 3. Mandarin numerals + contextual footprint inheritance over existing courtyard walls
        let mut courtyard = Document::new("VaultOverWalls");
        parse_and_execute_voice(&mut courtyard, "建一个10米乘6米的围合庭院墙体，高度3.6米");
        let vault_ctx =
            parse_and_execute_voice(&mut courtyard, "加上矢高一点五米的双曲木质拱形雨棚");
        assert!(vault_ctx.executed, "{vault_ctx:?}");
        match courtyard.elements.values().last().unwrap() {
            BimElement::NurbsSurface {
                surface, material, ..
            } => {
                assert_eq!(material, "Timber");
                let apex = eval_nurbs_surface(surface, 0.5, 0.5);
                assert!((apex.z - (3_600.0 + 1_500.0)).abs() < 1e-3);
            }
            other => panic!("expected NurbsSurface, got {other:?}"),
        }

        // 4. Bare unitless dimension on vault asks clarification without mutating doc
        let rev_before = courtyard.revision;
        let bare =
            parse_and_execute_voice(&mut courtyard, "生成跨度12、深8米、矢高1.8米的双曲拱顶");
        assert!(!bare.executed);
        assert!(bare.clarification_question.is_some());
        assert_eq!(courtyard.revision, rev_before);
    }

    #[test]
    fn cross_platform_tts_say_args_macos_windows_powershell_and_linux_spd_say_safety() {
        let hostile_en =
            "-o /tmp/pwn; $(Invoke-Expression 'calc') `whoami` 'quote' ’curly’\r\nline2";
        let hostile_zh = "已生成茶室双曲雨棚 — '岚·建筑设计' $(rm -rf /)";

        // 1. macOS `say`
        let (prog_mac, args_mac) = tts_say_args_for_os("macos", hostile_en);
        assert_eq!(prog_mac, "say");
        assert_eq!(args_mac, mac_say_args(hostile_en));
        assert_eq!(args_mac[0], "-v");
        assert_eq!(args_mac[1], "Samantha");
        assert_eq!(args_mac[2], "--");
        assert!(!args_mac[3].contains('\n') && !args_mac[3].contains('\r'));

        let (_, args_mac_zh) = tts_say_args_for_os("macos", hostile_zh);
        assert_eq!(args_mac_zh[1], "Tingting");

        // 2. Windows `powershell` System.Speech safe single-quoted literal
        let (prog_win, args_win) = tts_say_args_for_os("windows", hostile_en);
        assert_eq!(prog_win, "powershell");
        assert_eq!(args_win[0], "-NoProfile");
        assert_eq!(args_win[1], "-NonInteractive");
        assert_eq!(args_win[2], "-Command");
        let ps_cmd = &args_win[3];
        assert!(ps_cmd.contains("System.Speech"));
        assert!(ps_cmd.contains(".Speak('"));
        assert!(ps_cmd.ends_with("')"));
        assert!(!ps_cmd.contains('\n') && !ps_cmd.contains('\r'));
        // Both ASCII `'` and Unicode typographic `’` must be doubled so single-quoted string cannot break out!
        assert!(ps_cmd.contains("''quote''"), "got {ps_cmd}");
        assert!(ps_cmd.contains("’’curly’’"), "got {ps_cmd}");

        // 3. Linux `spd-say`
        let (prog_lin, args_lin) = tts_say_args_for_os("linux", hostile_en);
        assert_eq!(prog_lin, "spd-say");
        assert_eq!(args_lin[0], "-l");
        assert_eq!(args_lin[1], "en");
        assert_eq!(args_lin[2], "--");
        assert!(args_lin[3].starts_with("-o /tmp/pwn"));

        let (_, args_lin_zh) = tts_say_args_for_os("linux", hostile_zh);
        assert_eq!(args_lin_zh[1], "zh");

        // 4. Host `tts_say_args` matches current platform
        let (host_prog, host_args) = tts_say_args("Mist Architect NURBS vault ready");
        assert!(!host_prog.is_empty());
        assert!(!host_args.is_empty());
    }

    #[test]
    fn voice_deletes_nurbs_vault_and_mcp_executes_nurbs_commands() {
        use crate::mcp::{handle_jsonrpc_message, McpSession};

        let mut doc = Document::new("VoiceDeleteVault");
        let created =
            parse_and_execute_voice(&mut doc, "生成跨度12米、深8米、矢高1.8米的双曲拱形屋顶");
        assert!(created.executed);
        assert_eq!(doc.elements.len(), 1);

        let deleted = parse_and_execute_voice(&mut doc, "删除双曲拱顶");
        assert!(deleted.executed, "{deleted:?}");
        assert!(doc.elements.is_empty());

        // Also verify MCP session dispatches both Rhino VAULT and voice vaulted canopy cleanly
        let mut session = McpSession::new(Document::new("McpNurbs"));
        let _ = handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0.2.0"}}}"#,
        );
        let _ = handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        let resp = handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"rhino_command","arguments":{"command":"VAULT 0,0,3300 12m 8m rise=1.8m"}}}"#,
        )
        .unwrap();
        assert!(resp.contains(r#""isError":false"#), "got {resp}");
        assert_eq!(session.doc.elements.len(), 1);

        let resp_voice = handle_jsonrpc_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"voice_command","arguments":{"utterance":"Create a 12m span 8m deep 1.8m rise vaulted canopy"}}}"#,
        )
        .unwrap();
        assert!(
            resp_voice.contains(r#""isError":false"#),
            "got {resp_voice}"
        );
        assert_eq!(session.doc.elements.len(), 2);
    }

    #[test]
    fn c19_p1_7_unpunctuated_vault_roles_second_width_bare_pairs_ge30_and_barrel_vault() {
        use crate::nurbs_geom::eval_nurbs_surface;

        // 1. Unpunctuated ZH & EN prefix sequences + second Length/Width ("宽8米" / "8m wide")
        for utterance in [
            "生成跨度12米深8米矢高2米的双曲拱顶",
            "create a vault span 12m depth 8m rise 2m",
            "生成跨度12米、宽8米、矢高2米的双曲拱顶",
            "Create a 12m long 8m wide 2m rise vaulted canopy",
        ] {
            let mut doc = Document::new("C19Vault");
            let res = parse_and_execute_voice(&mut doc, utterance);
            assert!(res.executed, "failed on '{utterance}': {res:?}");
            match doc.elements.get(&1).unwrap() {
                BimElement::NurbsSurface { surface, .. } => {
                    let bb = surface.control_bbox().unwrap();
                    assert!(
                        (bb.size().x - 12_000.0).abs() < 1e-3,
                        "'{utterance}' span={}, expected 12000",
                        bb.size().x
                    );
                    assert!(
                        (bb.size().y - 8_000.0).abs() < 1e-3,
                        "'{utterance}' depth={}, expected 8000",
                        bb.size().y
                    );
                    let apex = eval_nurbs_surface(surface, 0.5, 0.5);
                    assert!(
                        (apex.z - (3_300.0 + 2_000.0)).abs() < 1e-3,
                        "'{utterance}' apex.z={}, expected 5300",
                        apex.z
                    );
                }
                other => panic!("expected NurbsSurface, got {other:?}"),
            }
        }

        // 2. Barrel vault keeps constant profile along depth (side eaves stay at 3300 mm, crown at 5300 mm)
        for barrel_cmd in [
            "create a barrel vault span 12m depth 8m rise 2m",
            "生成跨度12米深8米矢高2米的筒拱",
        ] {
            let mut bdoc = Document::new("BarrelVault");
            let bres = parse_and_execute_voice(&mut bdoc, barrel_cmd);
            assert!(bres.executed, "failed on '{barrel_cmd}': {bres:?}");
            if let BimElement::NurbsSurface { surface, .. } = bdoc.elements.get(&1).unwrap() {
                for &v in &[0.0, 0.25, 0.5, 0.75, 1.0] {
                    assert!(
                        (eval_nurbs_surface(surface, 0.0, v).z - 3300.0).abs() < 1e-4,
                        "side eave lifted at v={v}"
                    );
                    assert!(
                        (eval_nurbs_surface(surface, 0.5, v).z - 5300.0).abs() < 1e-4,
                        "crown sagged at v={v}"
                    );
                }
            } else {
                panic!("expected barrel NurbsSurface");
            }
        }

        // 3. Bare multiplication pairs ("12乘8", "12x8") and bare numbers >= 30 ("跨度35") on a non-empty doc
        // MUST ask for unit clarification instead of silently inheriting the existing scene's bbox!
        let mut non_empty = Document::new("NonEmptyGuard");
        assert!(parse_and_execute_voice(&mut non_empty, "建一个10米乘6米的围合庭院墙体").executed);
        let rev = non_empty.revision;

        for ambiguous in [
            "生成12乘8的双曲拱形屋顶",
            "Create a 12x8 vaulted canopy",
            "生成跨度35、深20米的双曲拱顶",
            "create a vault span 40 depth 20m rise 2m",
            "建一块12乘8的楼板",
        ] {
            let r = parse_and_execute_voice(&mut non_empty, ambiguous);
            assert!(
                !r.executed && r.clarification_question.is_some(),
                "expected unit clarification on '{ambiguous}', got {r:?}"
            );
            assert_eq!(non_empty.revision, rev);
        }
    }
}
