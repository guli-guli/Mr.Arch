//! Bilingual (ZH/EN) "Point & Speak" Voice Interaction Engine.
//!
//! Strict UTF-8 safety guarantee: every scanner, tokenizer, and substring check in this
//! module operates exclusively on `.char_indices()`, `.chars()`, and `&[char]` buffers —
//! with **zero** raw `&str[a..b]` byte slicing anywhere.

use crate::rhino_cmd::{build_rect_walls_batch, RectWallsSpec};
use mrarch_core::{
    BimElement, DeltaReport, Document, ElementId, Op, OpeningKind, Plane3d, RoofKind, SectionPlane,
    Vec2d, WallJustification,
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

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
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

/// Builds a shell-injection-safe discrete argument vector for `/usr/bin/say`.
///
/// Never passes text through `sh -c`; strips control characters and inserts `"--"`
/// before the message operand so leading `-o` or `-f` flags in user text cannot trigger
/// file-write or file-read options in `say`.
pub fn mac_say_args(text: &str) -> Vec<String> {
    let mut sanitized = String::new();
    let mut has_cjk = false;

    for (_, ch) in text.char_indices() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            has_cjk = true;
        }
        if ch.is_control() {
            if matches!(ch, '\n' | '\r' | '\t') {
                sanitized.push(' ');
            }
        } else {
            sanitized.push(ch);
        }
    }

    let trimmed: String = sanitized.trim().chars().collect();
    let voice = if has_cjk { "Tingting" } else { "Samantha" };

    vec![
        "-v".to_string(),
        voice.to_string(),
        "--".to_string(),
        trimmed,
    ]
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

fn match_unit_at(chars: &[char], pos: usize) -> Option<(UnitMatch, usize)> {
    let rem = &chars[pos..];

    let cjk_patterns: &[(&[char], UnitMatch)] = &[
        (&['毫', '米'], UnitMatch::LengthMm(1.0)),
        (&['公', '厘'], UnitMatch::LengthMm(1.0)),
        (&['厘', '米'], UnitMatch::LengthMm(10.0)),
        (&['公', '分'], UnitMatch::LengthMm(10.0)),
        (&['分', '米'], UnitMatch::LengthMm(100.0)),
        (&['公', '尺'], UnitMatch::LengthMm(1000.0)),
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
        ("risers", UnitMatch::Steps),
        ("riser", UnitMatch::Steps),
        ("steps", UnitMatch::Steps),
        ("step", UnitMatch::Steps),
        ("deg", UnitMatch::AngleDeg),
        ("mm", UnitMatch::LengthMm(1.0)),
        ("cm", UnitMatch::LengthMm(10.0)),
        ("dm", UnitMatch::LengthMm(100.0)),
        ("ft", UnitMatch::LengthMm(304.8)),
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

/// Scans `chars` into ordered numeric/dimensional spans using zero byte slicing.
fn scan_spans(chars: &[char]) -> Vec<ScannedSpan> {
    let mut spans = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        // Don't start a number on a bare '.' unless followed by an ASCII digit
        let starts_num = if ch == '.' {
            chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())
        } else {
            is_number_char(ch)
        };

        if !starts_num {
            i += 1;
            continue;
        }

        let num_start = i;
        let mut num_end = i;
        while num_end < chars.len() && is_number_char(chars[num_end]) {
            // Stop before '半' if we haven't consumed a digit yet? ('半米' is valid: num_start == num_end)
            num_end += 1;
        }

        let Some(base_num) = parse_number_chars(&chars[num_start..num_end]) else {
            i += 1;
            continue;
        };

        let mut cur = num_end;
        while cur < chars.len() && chars[cur] == ' ' {
            cur += 1;
        }

        if let Some((unit, ulen)) = match_unit_at(chars, cur) {
            let after_unit = cur + ulen;
            match unit {
                UnitMatch::LengthMm(factor) => {
                    let mut total_mm = base_num * factor;
                    let mut final_end = after_unit;

                    // Colloquial Mandarin post-unit suffix: "一米半" (1500), "两米四" (2400),
                    // "两米零五" (2050), or compound "两米四十厘米" (2400).
                    if factor >= 100.0 && after_unit < chars.len() {
                        if chars[after_unit] == '半' {
                            total_mm += 0.5 * factor;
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
                            // Check if this trailing number carries its OWN unit (e.g. "四十厘米")
                            if let Some((UnitMatch::LengthMm(sub_factor), sub_ulen)) =
                                match_unit_at(chars, sub_end)
                            {
                                if sub_factor < factor {
                                    if let Some(sub_val) = parse_number_chars(sub_slice) {
                                        total_mm += sub_val * sub_factor;
                                        final_end = sub_end + sub_ulen;
                                    }
                                }
                            } else if match_unit_at(chars, sub_end).is_none() {
                                // Implicit decimal places after 米:
                                // "两米四" -> +0.4m, "两米零五" -> +0.05m, "两米四十" -> +0.40m
                                if sub_slice.contains(&'十') {
                                    if let Some(cm_val) = parse_mandarin_integer_chars(sub_slice) {
                                        total_mm += (cm_val / 100.0) * factor;
                                        final_end = sub_end;
                                    }
                                } else {
                                    let mut frac = 0.0;
                                    let mut scale = 0.1;
                                    let mut ok = true;
                                    for &sc in sub_slice {
                                        if let Some(d) = any_single_digit(sc) {
                                            frac += d * scale;
                                            scale *= 0.1;
                                        } else {
                                            ok = false;
                                            break;
                                        }
                                    }
                                    if ok {
                                        total_mm += frac * factor;
                                        final_end = sub_end;
                                    }
                                }
                            }
                        }
                    }

                    spans.push(ScannedSpan {
                        start: num_start,
                        end: final_end,
                        value: SpanValue::LengthMm(total_mm),
                    });
                    i = final_end;
                    continue;
                }
                UnitMatch::AngleDeg => {
                    spans.push(ScannedSpan {
                        start: num_start,
                        end: after_unit,
                        value: SpanValue::AngleDeg(base_num),
                    });
                    i = after_unit;
                    continue;
                }
                UnitMatch::Steps => {
                    if base_num >= 1.0 {
                        spans.push(ScannedSpan {
                            start: num_start,
                            end: after_unit,
                            value: SpanValue::StepCount(base_num.round() as u32),
                        });
                        i = after_unit;
                        continue;
                    }
                }
            }
        }

        // Architectural millimeter shorthand like "240厚"
        if base_num >= 50.0 && chars.get(cur) == Some(&'厚') {
            spans.push(ScannedSpan {
                start: num_start,
                end: cur,
                value: SpanValue::LengthMm(base_num),
            });
            i = cur;
            continue;
        }

        spans.push(ScannedSpan {
            start: num_start,
            end: num_end,
            value: SpanValue::BareNumber(base_num),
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

fn classify_length_role(chars: &[char], spans: &[ScannedSpan], idx: usize) -> DimRole {
    let pre = bounded_prefix(chars, spans, idx, 10);
    let suf = bounded_suffix(chars, spans, idx, 10);
    let suf_trimmed = trim_leading_ws(suf);

    // 1. Sill check BEFORE general height so "窗台高150毫米" never overwrites opening height
    if chars_contains_any(pre, &["窗台", "底标高", "离地", "sill"])
        || chars_starts_with_ci(suf_trimmed, "sill")
        || chars_starts_with_ci(suf, "窗台")
    {
        return DimRole::Sill;
    }

    // 2. Immediate post-modifier attached right after this number
    //    (e.g., "6m long", "240mm thick", "3.3m high", "2.4米宽", "240厚")
    if chars_starts_with_ci(suf, "挑檐")
        || chars_starts_with_ci(suf, "出挑")
        || chars_starts_with_ci(suf_trimmed, "overhang")
    {
        return DimRole::Overhang;
    }
    if chars_starts_with_ci(suf, "厚") || chars_starts_with_ci(suf_trimmed, "thick") {
        return DimRole::Thickness;
    }
    if chars_starts_with_ci(suf, "宽")
        || chars_starts_with_ci(suf_trimmed, "wide")
        || chars_starts_with_ci(suf_trimmed, "width")
    {
        return DimRole::Width;
    }
    if chars_starts_with_ci(suf, "深")
        || chars_starts_with_ci(suf, "进深")
        || chars_starts_with_ci(suf_trimmed, "deep")
        || chars_starts_with_ci(suf_trimmed, "depth")
    {
        return DimRole::Depth;
    }
    if chars_starts_with_ci(suf, "高")
        || chars_starts_with_ci(suf_trimmed, "high")
        || chars_starts_with_ci(suf_trimmed, "tall")
        || chars_starts_with_ci(suf_trimmed, "height")
    {
        return DimRole::Height;
    }
    if chars_starts_with_ci(suf, "长")
        || chars_starts_with_ci(suf_trimmed, "long")
        || chars_starts_with_ci(suf_trimmed, "length")
    {
        return DimRole::Length;
    }
    if chars_starts_with_ci(suf_trimmed, "left") {
        return DimRole::OffsetLeft;
    }
    if chars_starts_with_ci(suf_trimmed, "right") {
        return DimRole::OffsetRight;
    }

    // 3. Pre-modifier between previous span and this span
    //    (e.g., "挑檐800毫米", "柱距3.6米", "柱径300毫米", "偏左1.5米", "厚200毫米", "宽1.2米")
    if chars_contains_any(pre, &["挑檐", "出挑", "悬挑", "檐", "overhang"]) {
        return DimRole::Overhang;
    }
    if chars_contains_any(pre, &["柱距", "间距", "开间", "spacing", "bay"]) {
        return DimRole::Spacing;
    }
    if chars_contains_any(pre, &["柱径", "直径", "截面", "diameter", "dia"]) {
        return DimRole::Diameter;
    }
    if chars_contains_any(pre, &["厚", "板厚", "墙厚", "thickness"]) {
        return DimRole::Thickness;
    }
    if chars_contains_any(pre, &["偏左", "往左", "向左"]) {
        return DimRole::OffsetLeft;
    }
    if chars_contains_any(pre, &["偏右", "往右", "向右"]) {
        return DimRole::OffsetRight;
    }
    if chars_contains_any(pre, &["距左", "距起点", "离左", "from start"]) {
        return DimRole::OffsetFromStart;
    }
    if chars_contains_any(pre, &["宽", "width"]) {
        return DimRole::Width;
    }
    if chars_contains_any(pre, &["进深", "深度", "depth"]) {
        return DimRole::Depth;
    }
    if chars_contains_any(pre, &["高", "层高", "上升", "height", "rise", "rising"]) {
        return DimRole::Height;
    }
    if chars_contains_any(pre, &["长", "跨度", "length", "run"]) {
        return DimRole::Length;
    }

    DimRole::Unclassified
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

fn find_grid_count_pair(chars: &[char], spans: &[ScannedSpan]) -> Option<(usize, usize)> {
    for idx in 0..spans.len().saturating_sub(1) {
        if let (SpanValue::BareNumber(a), SpanValue::BareNumber(b)) =
            (spans[idx].value, spans[idx + 1].value)
        {
            if a >= 1.0
                && b >= 1.0
                && (a - a.round()).abs() < 1e-6
                && (b - b.round()).abs() < 1e-6
                && is_multiply_bridge(&chars[spans[idx].end..spans[idx + 1].start])
            {
                return Some((a.round() as usize, b.round() as usize));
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

fn detect_cardinal_wall_ref(chars: &[char]) -> Option<CardinalDir> {
    if chars_contains_any(
        chars,
        &[
            "南墙",
            "南侧墙",
            "南面墙",
            "南外墙",
            "south wall",
            "south facade",
        ],
    ) {
        Some(CardinalDir::South)
    } else if chars_contains_any(
        chars,
        &[
            "北墙",
            "北侧墙",
            "北面墙",
            "北外墙",
            "north wall",
            "north facade",
        ],
    ) {
        Some(CardinalDir::North)
    } else if chars_contains_any(
        chars,
        &[
            "东墙",
            "东侧墙",
            "东面墙",
            "东外墙",
            "east wall",
            "east facade",
        ],
    ) {
        Some(CardinalDir::East)
    } else if chars_contains_any(
        chars,
        &[
            "西墙",
            "西侧墙",
            "西面墙",
            "西外墙",
            "west wall",
            "west facade",
        ],
    ) {
        Some(CardinalDir::West)
    } else {
        None
    }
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

/// Resolves a target host wall by deictic selection or cardinal centroid extremes,
/// returning `Err(clarification_question)` whenever ambiguous.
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
            "当前模型中没有任何墙体，请先创建墙体后再布置门窗洞口。 / No walls exist in the document yet."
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

    if has_deictic_wall_ref(chars) {
        return match selected_walls.len() {
            1 => Ok(selected_walls[0]),
            0 => Err(
                "未选中目标墙体（「这面墙 / this wall」无指向对象）：请先选中一面墙，或改用「南墙 / 北墙 / 东墙 / 西墙」指明方位。"
                    .into(),
            ),
            n => {
                let ids: Vec<ElementId> = selected_walls.iter().map(|w| w.0).collect();
                Err(format!(
                    "当前同时选中了 {n} 面墙 {ids:?}，指向不唯一；请只选中一面墙或指明具体方位。"
                ))
            }
        };
    }

    if let Some(dir) = detect_cardinal_wall_ref(chars) {
        let score = |mid: Vec2d| match dir {
            CardinalDir::South => -mid.y, // min y -> max -y
            CardinalDir::North => mid.y,  // max y
            CardinalDir::East => mid.x,   // max x
            CardinalDir::West => -mid.x,  // min x -> max -x
        };

        let mut best_score = f64::NEG_INFINITY;
        for &(_, s, e) in &all_walls {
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
            return Ok(winners[0]);
        }
        let ids: Vec<ElementId> = winners.iter().map(|w| w.0).collect();
        return Err(format!(
            "检测到多面并列的{}候选 {ids:?}，请先选中目标墙体以消除歧义。",
            dir.label_zh()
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

/// Checks if the utterance contains a suspiciously bare small number `(0, 30)` directly
/// attached to a dimensional keyword without any unit (`"墙高 3.3"`), returning a unit
/// clarification question instead of guessing.
fn check_ambiguous_bare_dimension(chars: &[char], spans: &[ScannedSpan]) -> Option<String> {
    const CLASSIFIERS: &[char] = &[
        '道', '扇', '个', '部', '块', '面', '根', '座', '栋', '条', '间', '片', '圈', '对', '排',
        '组', '号', '层',
    ];

    for (idx, sp) in spans.iter().enumerate() {
        if let SpanValue::BareNumber(v) = sp.value {
            let part_of_mult_pair = (idx + 1 < spans.len()
                && matches!(spans[idx + 1].value, SpanValue::BareNumber(_))
                && is_multiply_bridge(&chars[sp.end..spans[idx + 1].start]))
                || (idx > 0
                    && matches!(spans[idx - 1].value, SpanValue::BareNumber(_))
                    && is_multiply_bridge(&chars[spans[idx - 1].end..sp.start]));
            if part_of_mult_pair {
                continue;
            }

            if chars.get(sp.end).is_some_and(|c| CLASSIFIERS.contains(c)) {
                continue;
            }

            if v > 0.0 && v < 30.0 {
                let mut pe = sp.start;
                while pe > 0 && matches!(chars[pe - 1], ' ' | ':' | '=') {
                    pe -= 1;
                }
                let pre = &chars[pe.saturating_sub(8)..pe];

                let mut ss = sp.end;
                while ss < chars.len() && chars[ss] == ' ' {
                    ss += 1;
                }
                let suf = &chars[ss..(ss + 8).min(chars.len())];

                let pre_dim = [
                    "长", "宽", "高", "深", "厚", "距", "length", "width", "height", "thick",
                ]
                .iter()
                .any(|kw| chars_ends_with_ci(pre, kw));

                let suf_dim = [
                    "长", "宽", "高", "深", "long", "wide", "high", "tall", "thick",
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

/// Parses and executes a bilingual (ZH/EN) architectural voice command against `doc`.
///
/// Never mutates `doc` when an utterance is ambiguous or invalid.
pub fn parse_and_execute_voice(doc: &mut Document, utterance: &str) -> VoiceExecutionResult {
    let chars = normalize_chars(utterance);
    let has_non_ws = chars.iter().any(|c| !c.is_whitespace());
    if !has_non_ws {
        return VoiceExecutionResult::clarify(
            utterance,
            "empty_utterance",
            "未检测到语音内容，请说出建模指令（例如：「沿X轴建一道6米长、240厚、3.3米高的外墙」）。",
        );
    }

    // 1. Undo / Redo
    if chars_contains_any(&chars, &["撤销", "回退", "undo"]) {
        return match doc.undo() {
            Ok(rep) => VoiceExecutionResult::executed(utterance, "Undo last transaction", rep),
            Err(e) => VoiceExecutionResult::rejected(utterance, "Undo", e.to_string()),
        };
    }
    if chars_contains_any(&chars, &["重做", "恢复上一步", "redo"]) {
        return match doc.redo() {
            Ok(rep) => VoiceExecutionResult::executed(utterance, "Redo transaction", rep),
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

    // 3. Delete element (`删除` / `删掉` / `delete`)
    if chars_contains_any(&chars, &["删除", "删掉", "移除", "delete ", "remove "]) {
        return execute_voice_delete(doc, utterance, &chars);
    }

    // 4. Column Grid / Single Column (`柱网` / `column grid` / `柱`)
    if chars_contains_any(&chars, &["柱网", "column grid", "阵列柱"])
        || (chars_contains_any(&chars, &["柱", "column"])
            && !chars_contains_any(&chars, &["墙", "窗", "门", "楼板", "屋顶"]))
    {
        return execute_voice_columns(doc, utterance, &chars, &spans);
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

fn execute_voice_delete(
    doc: &mut Document,
    utterance: &str,
    chars: &[char],
) -> VoiceExecutionResult {
    if chars_contains_any(chars, &["墙", "wall"]) {
        match resolve_voice_target_wall(doc, chars) {
            Ok((wall_id, _, _)) => match doc.apply_op(Op::RemoveElement { id: wall_id }) {
                Ok(rep) => VoiceExecutionResult::executed(
                    utterance,
                    format!("Delete wall #{wall_id}"),
                    rep,
                ),
                Err(e) => VoiceExecutionResult::rejected(utterance, "Delete wall", e.to_string()),
            },
            Err(q) => VoiceExecutionResult::clarify(utterance, "delete_wall_clarify", q),
        }
    } else if !doc.active_selection.is_empty() {
        let ops: Vec<Op> = doc
            .active_selection
            .iter()
            .map(|&id| Op::RemoveElement { id })
            .collect();
        match doc.apply_op(Op::Batch { ops }) {
            Ok(rep) => VoiceExecutionResult::executed(utterance, "Delete selected elements", rep),
            Err(e) => VoiceExecutionResult::rejected(utterance, "Delete selected", e.to_string()),
        }
    } else {
        VoiceExecutionResult::clarify(
            utterance,
            "delete_clarify",
            "未选中任何构件：请先选中要删除的对象，或指明如「删除南墙」。",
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

    for (idx, sp) in spans.iter().enumerate() {
        if pair_indices.is_some_and(|(i0, i1)| idx == i0 || idx == i1) {
            continue;
        }
        if let SpanValue::LengthMm(mm) = sp.value {
            match classify_length_role(chars, spans, idx) {
                DimRole::Height => height_mm = mm,
                DimRole::Thickness => thickness_mm = mm,
                DimRole::Length | DimRole::Width if width_mm.is_none() => width_mm = Some(mm),
                DimRole::Depth if depth_mm.is_none() => depth_mm = Some(mm),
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
    if let Some(q) = check_ambiguous_bare_dimension(chars, spans) {
        return VoiceExecutionResult::clarify(utterance, "column_unit_clarify", q);
    }

    let circular = chars_contains_any(chars, &["圆", "round", "circular"]);
    let material = detect_material(chars, "Concrete");
    let grid_counts = find_grid_count_pair(chars, spans);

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

    if let Some((nx, ny)) = grid_counts {
        let sx = spacing_x.unwrap_or(3600.0);
        let sy = spacing_y.unwrap_or(sx);
        let d = diameter_mm.unwrap_or(300.0);

        let mut ops = Vec::with_capacity(nx * ny);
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
                DimRole::Height => total_rise_mm = mm,
                DimRole::Length => run_mm = Some(mm),
                _ => {}
            },
            _ => {}
        }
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
}
