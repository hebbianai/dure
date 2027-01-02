//! Per-project redaction profiles (#5696).
//!
//! Pure domain contract, validation, and bounded token/path wildcard and
//! literal matching for project-level redaction profiles. Patterns are stored
//! readable per project (never for secrets or passwords; built-in secret rules
//! handle known keys and tokens).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ProjectIdV1;

pub const PROJECT_REDACTION_SCHEMA_VERSION_V1: u16 = 1;
/// Single capability covering project redaction profile read/update, text
/// redaction (`project_redaction.apply`), and cloud-task enforcement.
pub const PROJECT_REDACTION_CAPABILITY_V1: &str = "project_redaction.v1";
/// Retryable refusal when an existing per-project redaction profile file
/// cannot be read or fails ownership/permission/schema validation.
pub const PROJECT_REDACTION_UNREADABLE_CODE_V1: &str = "project_redaction_unreadable";

pub const MAX_PROJECT_REDACTION_PATTERNS_V1: usize = 128;
pub const MAX_PROJECT_REDACTION_NAME_BYTES_V1: usize = 64;
pub const MAX_PROJECT_REDACTION_PATTERN_BYTES_V1: usize = 256;
pub const MIN_PROJECT_REDACTION_LITERAL_BYTES_V1: usize = 3;
pub const MAX_PROJECT_REDACTION_REPLACEMENT_BYTES_V1: usize = 64;
/// Maximum raw text bytes per single `project_redaction.apply` backend request
/// (bounded within the 256 KiB backend request frame).
pub const MAX_PROJECT_REDACTION_INPUT_BYTES_V1: usize = 192 * 1024;

/// Built-in redaction marker labels emitted by Dure's redaction engine.
pub const BUILTIN_REDACTION_LABELS_V1: &[&str] = &["home-path", "email", "login", "host"];

/// How a custom project redaction pattern matches text.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRedactionPatternKindV1 {
    /// Exact substring match (case-sensitive by default).
    Literal,
    /// Bounded token/path glob with `*` (zero or more token chars) and `?`
    /// (one token char), case-insensitive by default.
    Wildcard,
}

/// Who added a pattern rule. Optional in the stored file for compatibility
/// with older profiles that did not record an author.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRedactionRuleAuthorV1 {
    Person,
    Agent,
}

/// One named pattern rule in a project redaction profile.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionPatternV1 {
    pub name: String,
    pub kind: ProjectRedactionPatternKindV1,
    pub pattern: String,
    pub case_sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<ProjectRedactionRuleAuthorV1>,
}

impl ProjectRedactionPatternV1 {
    /// Effective placeholder text inserted when this pattern matches.
    #[must_use]
    pub fn effective_replacement(&self) -> String {
        self.replacement
            .clone()
            .unwrap_or_else(|| default_replacement(&self.name))
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        validate_rule_name(&self.name)?;
        if self.pattern.is_empty()
            || self.pattern.len() > MAX_PROJECT_REDACTION_PATTERN_BYTES_V1
            || self.pattern.chars().any(is_disallowed_line_char)
        {
            return Err("invalid_pattern");
        }
        match self.kind {
            ProjectRedactionPatternKindV1::Literal => {
                if self.pattern.trim().len() < MIN_PROJECT_REDACTION_LITERAL_BYTES_V1 {
                    return Err("pattern_too_short");
                }
                if contains_redacted_marker(&self.pattern) {
                    return Err("invalid_pattern");
                }
            }
            ProjectRedactionPatternKindV1::Wildcard => {
                if self.pattern.chars().any(char::is_whitespace) {
                    return Err("wildcard_contains_whitespace");
                }
                if !self.pattern.contains(['*', '?']) {
                    return Err("wildcard_missing_operator");
                }
                if contains_redacted_marker(&self.pattern) {
                    return Err("invalid_pattern");
                }
                let literals = self
                    .pattern
                    .chars()
                    .filter(|ch| !matches!(ch, '*' | '?'))
                    .count();
                if literals < MIN_PROJECT_REDACTION_LITERAL_BYTES_V1 {
                    return Err("pattern_too_short");
                }
            }
        }
        // Reject a rule name or replacement that matches its own pattern, so
        // markers cannot echo redacted text and repeated redaction converges.
        if !find_pattern_spans(&self.name, self).is_empty() {
            return Err("rule_name_matches_pattern");
        }
        if let Some(custom) = &self.replacement {
            validate_replacement(custom)?;
            if !find_pattern_spans(custom, self).is_empty() {
                return Err("replacement_matches_pattern");
            }
        }
        Ok(())
    }
}

/// Safe read-only projection of a project's redaction profile.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionProfileSummaryV1 {
    pub schema_version: u16,
    pub project_id: ProjectIdV1,
    pub patterns: Vec<ProjectRedactionPatternV1>,
    pub updated_at_ms: i64,
}

/// Private per-project redaction profile stored in Dure home under
/// `project-redaction/<sha256(project_id)>.json`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionProfileV1 {
    pub schema_version: u16,
    pub project_id: ProjectIdV1,
    pub patterns: Vec<ProjectRedactionPatternV1>,
    pub updated_at_ms: i64,
}

impl ProjectRedactionProfileV1 {
    #[must_use]
    pub fn empty(project_id: ProjectIdV1, now_ms: i64) -> Self {
        Self {
            schema_version: PROJECT_REDACTION_SCHEMA_VERSION_V1,
            project_id,
            patterns: Vec::new(),
            updated_at_ms: now_ms,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    #[must_use]
    pub fn has_pattern(&self, name: &str) -> bool {
        self.patterns
            .iter()
            .any(|pattern| pattern.name.eq_ignore_ascii_case(name))
    }

    #[must_use]
    pub fn summary(&self) -> ProjectRedactionProfileSummaryV1 {
        ProjectRedactionProfileSummaryV1 {
            schema_version: self.schema_version,
            project_id: self.project_id.clone(),
            patterns: self.patterns.clone(),
            updated_at_ms: self.updated_at_ms,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != PROJECT_REDACTION_SCHEMA_VERSION_V1 {
            return Err("unsupported_schema_version");
        }
        if self.patterns.len() > MAX_PROJECT_REDACTION_PATTERNS_V1 {
            return Err("too_many_patterns");
        }
        if self.updated_at_ms < 0 {
            return Err("invalid_timestamp");
        }
        let mut names = BTreeSet::new();
        for pattern in &self.patterns {
            pattern.validate()?;
            if !names.insert(pattern.name.to_ascii_lowercase()) {
                return Err("duplicate_rule_name");
            }
        }
        // Reject cross-rule leaks and replacement cycles: neither a rule's bare
        // name (shown in `[redacted:<name>]`) nor its custom replacement may
        // match any pattern in the same profile.
        for pattern in &self.patterns {
            if !find_all_pattern_spans(&pattern.name, self).is_empty() {
                return Err("rule_name_matches_pattern");
            }
            if let Some(custom) = pattern.replacement.as_deref()
                && !find_all_pattern_spans(custom, self).is_empty()
            {
                return Err("replacement_matches_pattern");
            }
        }
        Ok(())
    }

    pub fn normalize(&mut self) {
        self.patterns.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.name.cmp(&right.name))
        });
    }

    pub fn upsert_pattern(
        &mut self,
        pattern: ProjectRedactionPatternV1,
        now_ms: i64,
    ) -> Result<(), &'static str> {
        pattern.validate()?;
        if let Some(existing) = self
            .patterns
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&pattern.name))
        {
            *existing = pattern;
        } else {
            if self.patterns.len() >= MAX_PROJECT_REDACTION_PATTERNS_V1 {
                return Err("too_many_patterns");
            }
            self.patterns.push(pattern);
        }
        self.updated_at_ms = now_ms;
        self.normalize();
        self.validate()
    }

    pub fn remove_rule(&mut self, name: &str, now_ms: i64) -> bool {
        let before = self.patterns.len();
        self.patterns
            .retain(|pattern| !pattern.name.eq_ignore_ascii_case(name));
        let removed = self.patterns.len() < before;
        if removed {
            self.updated_at_ms = now_ms;
        }
        removed
    }
}

/// One matched byte range in input text from a project redaction profile.
/// Carries byte offsets and rule metadata only — never the matched raw text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectRedactionSpanV1 {
    pub start: usize,
    pub end: usize,
    pub rule_name: String,
    pub replacement: String,
    pub added_by: Option<ProjectRedactionRuleAuthorV1>,
}

#[must_use]
pub fn default_replacement(name: &str) -> String {
    format!("[redacted:{name}]")
}

pub fn validate_rule_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > MAX_PROJECT_REDACTION_NAME_BYTES_V1 {
        return Err("invalid_rule_name");
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("invalid_rule_name");
    }
    Ok(())
}

pub fn validate_replacement(replacement: &str) -> Result<(), &'static str> {
    if replacement.is_empty()
        || replacement.len() > MAX_PROJECT_REDACTION_REPLACEMENT_BYTES_V1
        || replacement.trim() != replacement
        || replacement.chars().any(is_disallowed_line_char)
    {
        return Err("invalid_replacement");
    }
    Ok(())
}

fn is_disallowed_line_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// Whether `text` is shaped like a Dure redaction marker (`[redacted]` or
/// `[redacted:<rule-name>]`).
#[must_use]
pub fn is_redacted_marker(text: &str) -> bool {
    if text == "[redacted]" {
        return true;
    }
    text.strip_prefix("[redacted:")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|label| validate_rule_name(label).is_ok())
}

/// Whether `text` contains any Dure redaction marker (`[redacted]` or
/// `[redacted:<rule-name>]`). Used to reject rules whose raw value embeds a
/// marker that `unmasked_segments` would split across.
#[must_use]
pub fn contains_redacted_marker(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'[' {
            let rest = &text[at..];
            if rest.starts_with("[redacted]") {
                return true;
            }
            if let Some(after) = rest.strip_prefix("[redacted:")
                && let Some(close) = after
                    .as_bytes()
                    .iter()
                    .take(MAX_PROJECT_REDACTION_NAME_BYTES_V1 + 1)
                    .position(|&b| b == b']')
                && validate_rule_name(&after[..close]).is_ok()
            {
                return true;
            }
        }
        at += text[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn is_known_marker_label(label: &str, active_labels: &[&str]) -> bool {
    BUILTIN_REDACTION_LABELS_V1
        .iter()
        .any(|known| label.eq_ignore_ascii_case(known))
        || active_labels
            .iter()
            .any(|known| label.eq_ignore_ascii_case(known))
}

fn redacted_marker_end_for(text: &str, at: usize, active_labels: &[&str]) -> Option<usize> {
    let rest = text.get(at..)?;
    if rest.starts_with("[redacted]") {
        return Some(at + "[redacted]".len());
    }
    let after = rest.strip_prefix("[redacted:")?;
    let close = after
        .as_bytes()
        .iter()
        .take(MAX_PROJECT_REDACTION_NAME_BYTES_V1 + 1)
        .position(|&b| b == b']')?;
    let label = &after[..close];
    (validate_rule_name(label).is_ok() && is_known_marker_label(label, active_labels))
        .then_some(at + "[redacted:".len() + close + 1)
}

fn unmasked_segments_with_labels<'a>(
    text: &'a str,
    active_labels: &[&str],
) -> Vec<(usize, &'a str)> {
    let mut segments = Vec::new();
    let mut seg_start = 0;
    let mut at = 0;
    let bytes = text.as_bytes();
    while at < bytes.len() {
        if bytes[at] == b'['
            && let Some(end) = redacted_marker_end_for(text, at, active_labels)
        {
            if at > seg_start {
                segments.push((seg_start, &text[seg_start..at]));
            }
            at = end;
            seg_start = end;
            continue;
        }
        let step = text[at..].chars().next().map_or(1, char::len_utf8);
        at += step;
    }
    if seg_start < bytes.len() {
        segments.push((seg_start, &text[seg_start..]));
    }
    segments
}

fn profile_rule_labels(profile: &ProjectRedactionProfileV1) -> Vec<&str> {
    profile.patterns.iter().map(|p| p.name.as_str()).collect()
}

/// Whether `text` is *exactly* one known Dure redaction marker (`[redacted]`,
/// a built-in `[redacted:home-path|email|login|host]`, or `[redacted:<rule>]`
/// for a rule present in `profile`).
#[must_use]
pub fn is_exact_known_marker(text: &str, profile: Option<&ProjectRedactionProfileV1>) -> bool {
    let labels = profile.map(profile_rule_labels).unwrap_or_default();
    redacted_marker_end_for(text, 0, &labels) == Some(text.len())
}

/// Splits `text` into `(start_byte, segment)` slices excluding known Dure
/// redaction markers (`[redacted]`, built-in `[redacted:home-path|email|login|host]`,
/// and `[redacted:<rule>]` for rules present in `profile`).
///
/// Unknown `[redacted:...]` text is NOT skipped so secrets cannot bypass
/// scanning by mimicking a redaction placeholder.
#[must_use]
pub fn unmasked_segments<'a>(
    text: &'a str,
    profile: Option<&ProjectRedactionProfileV1>,
) -> Vec<(usize, &'a str)> {
    let labels = profile.map(profile_rule_labels).unwrap_or_default();
    unmasked_segments_with_labels(text, &labels)
}

/// Finds all matches of `profile`'s custom patterns in `text`.
#[must_use]
pub fn find_all_pattern_spans(
    text: &str,
    profile: &ProjectRedactionProfileV1,
) -> Vec<ProjectRedactionSpanV1> {
    if profile.patterns.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let segments = unmasked_segments(text, Some(profile));
    let mut spans = Vec::new();
    for pattern in &profile.patterns {
        find_pattern_spans_in_segments(&segments, pattern, &mut spans);
    }
    spans
}

/// Finds all matches of one `pattern` in `text`, skipping built-in markers and
/// this pattern's own marker.
#[must_use]
pub fn find_pattern_spans(
    text: &str,
    pattern: &ProjectRedactionPatternV1,
) -> Vec<ProjectRedactionSpanV1> {
    let segments = unmasked_segments_with_labels(text, &[pattern.name.as_str()]);
    let mut spans = Vec::new();
    find_pattern_spans_in_segments(&segments, pattern, &mut spans);
    spans
}

fn find_pattern_spans_in_segments(
    segments: &[(usize, &str)],
    pattern: &ProjectRedactionPatternV1,
    spans: &mut Vec<ProjectRedactionSpanV1>,
) {
    let replacement = pattern.effective_replacement();
    for &(seg_offset, segment) in segments {
        match pattern.kind {
            ProjectRedactionPatternKindV1::Literal => {
                find_literal_in_segment(
                    segment,
                    &pattern.pattern,
                    pattern.case_sensitive,
                    |start, end| {
                        spans.push(ProjectRedactionSpanV1 {
                            start: seg_offset + start,
                            end: seg_offset + end,
                            rule_name: pattern.name.clone(),
                            replacement: replacement.clone(),
                            added_by: pattern.added_by,
                        });
                    },
                );
            }
            ProjectRedactionPatternKindV1::Wildcard => {
                find_wildcard_in_segment(
                    segment,
                    &pattern.pattern,
                    pattern.case_sensitive,
                    |start, end| {
                        spans.push(ProjectRedactionSpanV1 {
                            start: seg_offset + start,
                            end: seg_offset + end,
                            rule_name: pattern.name.clone(),
                            replacement: replacement.clone(),
                            added_by: pattern.added_by,
                        });
                    },
                );
            }
        }
    }
}

fn find_literal_in_segment(
    segment: &str,
    needle: &str,
    case_sensitive: bool,
    mut on_match: impl FnMut(usize, usize),
) {
    if needle.is_empty() || ((case_sensitive || needle.is_ascii()) && segment.len() < needle.len())
    {
        return;
    }
    if case_sensitive {
        let mut from = 0;
        while let Some(rel) = segment[from..].find(needle) {
            let start = from + rel;
            let end = start + needle.len();
            on_match(start, end);
            from = end;
        }
        return;
    }
    if needle.is_ascii() {
        let hay = segment.as_bytes();
        let need = needle.as_bytes();
        let mut at = 0;
        while at + need.len() <= hay.len() {
            if segment.is_char_boundary(at)
                && segment.is_char_boundary(at + need.len())
                && hay[at..at + need.len()].eq_ignore_ascii_case(need)
            {
                on_match(at, at + need.len());
                at += need.len();
            } else {
                at += segment[at..].chars().next().map_or(1, char::len_utf8);
            }
        }
        return;
    }
    let needle_chars: Vec<char> = needle.chars().collect();
    let mut at = 0;
    while at < segment.len() {
        if let Some(end) = match_chars_case_insensitive(segment, at, &needle_chars) {
            on_match(at, end);
            at = end;
        } else {
            at += segment[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
}

fn match_chars_case_insensitive(text: &str, start: usize, needle: &[char]) -> Option<usize> {
    let mut iter = text[start..].char_indices();
    let mut last_end = start;
    for &n in needle {
        let (rel, ch) = iter.next()?;
        if !chars_eq_ignore_case(ch, n) {
            return None;
        }
        last_end = start + rel + ch.len_utf8();
    }
    Some(last_end)
}

fn is_hangul(c: char) -> bool {
    matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ')
}

fn chars_eq(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        chars_eq_ignore_case(a, b)
    }
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn slice_eq(a: &[char], b: &[char], case_sensitive: bool) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(&x, &y)| chars_eq(x, y, case_sensitive))
}

fn is_boundary_sep(c: char) -> bool {
    matches!(c, ':' | '/' | '\\')
}

fn is_path_subspan_boundary(c: char, has_path_sep: bool) -> bool {
    is_boundary_sep(c) || (has_path_sep && matches!(c, '%' | '+' | '@' | '~'))
}

fn is_hangul_edge(left: char, right: char) -> bool {
    is_hangul(left) != is_hangul(right)
}

/// Finds bounded wildcard matches inside `segment`.
///
/// Each token is collected into `Vec<char>` once (never re-allocated per
/// separator). Bare patterns (without `/` or `\`) scan identifier/host tokens;
/// path/URL patterns (containing `/` or `\`) also include `%`, `+`, `@`, `~`,
/// and Hangul inside tokens while treating those characters, separators, and
/// Hangul/non-Hangul transitions as valid sub-span start and end boundaries
/// within a strictly linear per-token step budget.
fn find_wildcard_in_segment(
    segment: &str,
    pattern: &str,
    case_sensitive: bool,
    mut on_match: impl FnMut(usize, usize),
) {
    let pat_chars: Vec<char> = pattern.chars().collect();
    let extra_chars: Vec<char> = pat_chars
        .iter()
        .copied()
        .filter(|c| {
            !matches!(c, '*' | '?')
                && !c.is_alphanumeric()
                && !matches!(c, '-' | '_' | '.')
                && !c.is_whitespace()
        })
        .collect();
    let has_path_sep = extra_chars.iter().any(|&c| matches!(c, '/' | '\\'));
    let allow_hangul = has_path_sep || pat_chars.iter().copied().any(is_hangul);
    let is_token_char = |c: char| -> bool {
        (c.is_alphanumeric() && (allow_hangul || !is_hangul(c)))
            || matches!(c, '-' | '_' | '.')
            || (has_path_sep && matches!(c, '%' | '+' | '@' | '~'))
            || extra_chars.contains(&c)
    };
    let trim_leading_dot = !pattern.starts_with('.');
    let trim_trailing_dot = !pattern.ends_with('.');

    let has_star = pat_chars.contains(&'*');
    let ends_with_star = pat_chars.last() == Some(&'*');
    let lead_len = pat_chars
        .iter()
        .take_while(|&&c| !matches!(c, '*' | '?'))
        .count();
    let lead_lit = &pat_chars[..lead_len];
    let trailing_q = pat_chars.iter().rev().take_while(|&&c| c == '?').count();
    let tail_before_q = &pat_chars[..pat_chars.len() - trailing_q];
    let tail_len = tail_before_q
        .iter()
        .rev()
        .take_while(|&&c| !matches!(c, '*' | '?'))
        .count();
    let tail_lit = &tail_before_q[tail_before_q.len() - tail_len..];
    let has_q_before_star = pat_chars
        .iter()
        .take_while(|&&c| c != '*')
        .any(|&c| c == '?');
    let lead_starts_with_slash = lead_lit.first() == Some(&'/');

    let mut iter = segment.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        if !is_token_char(ch) {
            continue;
        }
        let mut end = start + ch.len_utf8();
        while let Some(&(next_idx, next_ch)) = iter.peek() {
            if !is_token_char(next_ch) {
                break;
            }
            end = next_idx + next_ch.len_utf8();
            iter.next();
        }
        let mut tok_start = start;
        let mut tok_end = end;
        if trim_leading_dot {
            while tok_start < tok_end && segment.as_bytes()[tok_start] == b'.' {
                tok_start += 1;
            }
        }
        if trim_trailing_dot {
            while tok_end > tok_start && segment.as_bytes()[tok_end - 1] == b'.' {
                tok_end -= 1;
            }
        }
        if tok_start >= tok_end {
            continue;
        }

        let token = &segment[tok_start..tok_end];
        let mut token_chars = Vec::new();
        let mut offsets = Vec::new();
        for (rel, c) in token.char_indices() {
            offsets.push(tok_start + rel);
            token_chars.push(c);
        }
        offsets.push(tok_end);
        let tlen = token_chars.len();

        // Fast path: whole token matches as-is.
        if glob_matches_slice(&pat_chars, &token_chars, case_sensitive) {
            on_match(tok_start, tok_end);
            continue;
        }

        // Only consider separator-bounded sub-spans when the pattern itself
        // contains separators that could have glued adjacent URI/path parts
        // onto this token.
        if !extra_chars.iter().copied().any(is_boundary_sep) {
            continue;
        }

        let is_start_boundary = |i: usize| -> bool {
            i == 0
                || (lead_starts_with_slash && token_chars[i] == '/')
                || is_path_subspan_boundary(token_chars[i - 1], has_path_sep)
                || (has_path_sep && is_hangul_edge(token_chars[i - 1], token_chars[i]))
        };
        let is_end_boundary = |j: usize| -> bool {
            j == tlen
                || is_path_subspan_boundary(token_chars[j], has_path_sep)
                || (has_path_sep && j > 0 && is_hangul_edge(token_chars[j - 1], token_chars[j]))
        };

        // Fixed-length `?`-only patterns (no `*`): every match has exact length
        // `pat_chars.len()` bounded by token start/end, separators, or Hangul
        // transitions (e.g. `/srv/tenant?` in `/srv/tenant1/file` or `/srv/tenant1에`).
        if !has_star {
            let plen = pat_chars.len();
            if tlen < plen {
                continue;
            }
            let mut i = 0;
            while i + plen <= tlen {
                if is_start_boundary(i)
                    && is_end_boundary(i + plen)
                    && (lead_lit.is_empty()
                        || slice_eq(
                            &token_chars[i..i + lead_lit.len()],
                            lead_lit,
                            case_sensitive,
                        ))
                    && glob_matches_slice(&pat_chars, &token_chars[i..i + plen], case_sensitive)
                {
                    on_match(offsets[i], offsets[i + plen]);
                    i += plen;
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Locate candidate start(s) anchored by `lead_lit` at 0 or a boundary,
        // and the rightmost candidate end anchored by `tail_lit` (+ any
        // trailing `?`s) at `tlen` or before a boundary.
        let mut budget = tlen.saturating_mul(4).max(256);

        let end_idx = if ends_with_star {
            tlen
        } else if tail_lit.is_empty() {
            // Pattern ends with `*` followed by `trailing_q` `?` characters.
            let mut found_end = None;
            let mut j = tlen;
            while j >= trailing_q {
                if is_end_boundary(j) {
                    found_end = Some(j);
                    break;
                }
                j -= 1;
            }
            let Some(found) = found_end else {
                continue;
            };
            found
        } else {
            let need = tail_lit.len() + trailing_q;
            let mut found_end = None;
            let mut j = tlen;
            while j >= need {
                if is_end_boundary(j)
                    && slice_eq(
                        &token_chars[j - need..j - trailing_q],
                        tail_lit,
                        case_sensitive,
                    )
                {
                    found_end = Some(j);
                    break;
                }
                j -= 1;
            }
            let Some(found) = found_end else {
                continue;
            };
            found
        };

        if lead_lit.is_empty() {
            if glob_matches_slice(&pat_chars, &token_chars[..end_idx], case_sensitive) {
                on_match(offsets[0], offsets[end_idx]);
            }
            continue;
        }

        if end_idx < lead_lit.len() {
            continue;
        }
        let max_start = end_idx - lead_lit.len();
        for i in 0..=max_start {
            if !is_start_boundary(i) {
                continue;
            }
            if !slice_eq(
                &token_chars[i..i + lead_lit.len()],
                lead_lit,
                case_sensitive,
            ) {
                continue;
            }
            let candidate = &token_chars[i..end_idx];
            if candidate.len() > budget {
                break;
            }
            budget = budget.saturating_sub(candidate.len().max(1));
            if glob_matches_slice(&pat_chars, candidate, case_sensitive) {
                on_match(offsets[i], offsets[end_idx]);
                break;
            }
            // Without `?` before `*`, if the first valid `lead_lit` start
            // failed to match through `end_idx`, no later start can match
            // unless `pattern` has no `*` at all (handled above).
            if !has_q_before_star {
                break;
            }
        }
    }
}

/// Two-pointer glob matching over pre-decoded `&[char]` slices: `*` matches 0+
/// chars, `?` matches 1. Runs in O(|pattern| + |text|) with zero allocations.
fn glob_matches_slice(pattern: &[char], text: &[char], case_sensitive: bool) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < text.len() {
        if pi < pattern.len()
            && (pattern[pi] == '?'
                || (pattern[pi] != '*' && chars_eq(pattern[pi], text[ti], case_sensitive)))
        {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> ProjectIdV1 {
        ProjectIdV1::new("proj-alpha").unwrap()
    }

    fn pattern(
        name: &str,
        kind: ProjectRedactionPatternKindV1,
        pat: &str,
        case_sensitive: bool,
    ) -> ProjectRedactionPatternV1 {
        ProjectRedactionPatternV1 {
            name: name.into(),
            kind,
            pattern: pat.into(),
            case_sensitive,
            replacement: None,
            added_by: Some(ProjectRedactionRuleAuthorV1::Person),
        }
    }

    #[test]
    fn older_profile_without_added_by_deserializes_cleanly() {
        let json = r#"{
            "schemaVersion": 1,
            "projectId": "proj-alpha",
            "patterns": [
                {
                    "name": "corp",
                    "kind": "wildcard",
                    "pattern": "*.corp.internal",
                    "caseSensitive": false
                }
            ],
            "updatedAtMs": 100
        }"#;
        let parsed: ProjectRedactionProfileV1 = serde_json::from_str(json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(parsed.patterns[0].added_by, None);
    }

    #[test]
    fn validation_rejects_short_wildcards_cycles_embedded_markers_and_self_matches() {
        assert_eq!(
            pattern("wide", ProjectRedactionPatternKindV1::Wildcard, "*", false).validate(),
            Err("pattern_too_short")
        );
        assert_eq!(
            pattern(
                "space",
                ProjectRedactionPatternKindV1::Wildcard,
                "a * b",
                false
            )
            .validate(),
            Err("wildcard_contains_whitespace")
        );
        assert_eq!(
            pattern(
                "no-op",
                ProjectRedactionPatternKindV1::Wildcard,
                "corp.internal",
                false
            )
            .validate(),
            Err("wildcard_missing_operator")
        );
        assert_eq!(
            pattern("short", ProjectRedactionPatternKindV1::Literal, "ab", true).validate(),
            Err("pattern_too_short")
        );
        assert_eq!(
            pattern(
                "emb",
                ProjectRedactionPatternKindV1::Literal,
                "foo[redacted]bar",
                true
            )
            .validate(),
            Err("invalid_pattern")
        );

        let mut bad_replacement =
            pattern("host", ProjectRedactionPatternKindV1::Literal, "acme", true);
        bad_replacement.replacement = Some("[acme-redacted]".into());
        assert_eq!(
            bad_replacement.validate(),
            Err("replacement_matches_pattern")
        );

        // Rule name matching its own or another profile pattern is rejected.
        let self_named = pattern(
            "acme-corp",
            ProjectRedactionPatternKindV1::Literal,
            "acme-corp",
            true,
        );
        assert_eq!(self_named.validate(), Err("rule_name_matches_pattern"));

        let mut profile_name_clash = ProjectRedactionProfileV1::empty(project(), 10);
        profile_name_clash
            .upsert_pattern(
                pattern(
                    "customer",
                    ProjectRedactionPatternKindV1::Literal,
                    "acme-corp",
                    false,
                ),
                20,
            )
            .unwrap();
        assert_eq!(
            profile_name_clash.upsert_pattern(
                pattern(
                    "acme-corp-v2",
                    ProjectRedactionPatternKindV1::Literal,
                    "other-value",
                    true,
                ),
                30,
            ),
            Err("rule_name_matches_pattern")
        );

        // Cross-rule replacement cycle is rejected by profile validation.
        let mut profile = ProjectRedactionProfileV1::empty(project(), 10);
        let mut p1 = pattern("p1", ProjectRedactionPatternKindV1::Literal, "aaaa", true);
        p1.replacement = Some("bbbb".into());
        profile.upsert_pattern(p1, 20).unwrap();
        let mut p2 = pattern("p2", ProjectRedactionPatternKindV1::Literal, "bbbb", true);
        p2.replacement = Some("cccc".into());
        assert_eq!(
            profile.upsert_pattern(p2, 30),
            Err("replacement_matches_pattern")
        );
    }

    #[test]
    fn wildcard_matches_hosts_urls_paths_and_arns_without_missing_suffixes() {
        let host_pat = pattern(
            "corp-host",
            ProjectRedactionPatternKindV1::Wildcard,
            "*.corp.internal",
            false,
        );
        let text = "Connect https://db-01.corp.internal:5432/v1 and ssh admin@box-02.corp.internal or prod.corp.internal에서.";
        let spans = find_pattern_spans(text, &host_pat);
        let matched: Vec<&str> = spans.iter().map(|s| &text[s.start..s.end]).collect();
        assert_eq!(
            matched,
            vec![
                "db-01.corp.internal",
                "box-02.corp.internal",
                "prod.corp.internal"
            ]
        );

        // URL wildcard matches paths, userinfo, Korean particles, +, and @ boundaries.
        let url_host_pat = pattern(
            "corp-url",
            ProjectRedactionPatternKindV1::Wildcard,
            "https://*.corp.example",
            false,
        );
        let url_text = concat!(
            "Open https://db.corp.example/login, https://bob@db.corp.example/x, ",
            "https://db.corp.example에 접속, 주소는https://db.corp.example, ",
            "git+https://db.corp.example/repo, pkg@https://db.corp.example/x ",
            "and https://api.corp.example"
        );
        let url_spans = find_pattern_spans(url_text, &url_host_pat);
        assert_eq!(
            url_spans
                .iter()
                .map(|s| &url_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec![
                "https://db.corp.example",
                "https://bob@db.corp.example",
                "https://db.corp.example",
                "https://db.corp.example",
                "https://db.corp.example",
                "https://db.corp.example",
                "https://api.corp.example",
            ]
        );

        // Bare patterns without `/` or `\` still match inside %XX and `+`-joined query values.
        let bare_host_pat = pattern(
            "bare-host",
            ProjectRedactionPatternKindV1::Wildcard,
            "*.corp.example",
            false,
        );
        let encoded_url = "next=https%3A%2F%2Fdb.corp.example%2Flogin";
        let encoded_spans = find_pattern_spans(encoded_url, &bare_host_pat);
        assert_eq!(encoded_spans.len(), 1);
        assert!(
            encoded_url[encoded_spans[0].start..encoded_spans[0].end].ends_with("db.corp.example")
        );

        let acme_pat = pattern(
            "acme",
            ProjectRedactionPatternKindV1::Wildcard,
            "acme-*",
            false,
        );
        let query_text = "q=foo+acme-corp";
        let query_spans = find_pattern_spans(query_text, &acme_pat);
        assert_eq!(
            query_spans
                .iter()
                .map(|s| &query_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["acme-corp"]
        );

        // Path wildcards consume percent-encoded, +, @, and Hangul path segments completely.
        let tenants_pat = pattern(
            "tenants",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenants/*",
            true,
        );
        let tenants_text = "Check /srv/tenants/acme%20corp/plan /srv/tenants/홍길동/plan.md /srv/tenants/team+a@b/doc";
        let tenants_spans = find_pattern_spans(tenants_text, &tenants_pat);
        assert_eq!(
            tenants_spans
                .iter()
                .map(|s| &tenants_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec![
                "/srv/tenants/acme%20corp/plan",
                "/srv/tenants/홍길동/plan.md",
                "/srv/tenants/team+a@b/doc",
            ]
        );

        // Fixed-length `?` path wildcard matches parent segments of deeper paths and before Korean particles.
        let q_pat = pattern(
            "tenant-q",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenant?",
            true,
        );
        let q_text = "Open /srv/tenant1/file, /srv/tenant1에, and http://host/srv/tenant2/out";
        let q_spans = find_pattern_spans(q_text, &q_pat);
        assert_eq!(
            q_spans
                .iter()
                .map(|s| &q_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["/srv/tenant1", "/srv/tenant1", "/srv/tenant2"]
        );

        // Suffix-anchored path wildcard matches parent segments of deeper paths.
        let dir_pat = pattern(
            "secret-dir",
            ProjectRedactionPatternKindV1::Wildcard,
            "*/secret-project",
            true,
        );
        let dir_text = "Read /srv/secret-project/file.txt now";
        let dir_spans = find_pattern_spans(dir_text, &dir_pat);
        assert_eq!(
            dir_spans
                .iter()
                .map(|s| &dir_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["/srv/secret-project"]
        );

        // Prefix-anchored path wildcard matches prefixed URLs and files.
        let path_pat = pattern(
            "tenant-path",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenant/*",
            true,
        );
        let path_text = "DIR=/srv/tenant/alpha/data file:///srv/tenant/beta/out.log http://host/srv/tenant/gamma";
        let path_spans = find_pattern_spans(path_text, &path_pat);
        assert_eq!(
            path_spans
                .iter()
                .map(|s| &path_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec![
                "/srv/tenant/alpha/data",
                "/srv/tenant/beta/out.log",
                "/srv/tenant/gamma"
            ]
        );

        // Prefixed Windows paths and ARNs match cleanly.
        let win_pat = pattern(
            "win-dir",
            ProjectRedactionPatternKindV1::Wildcard,
            r"C:\corp\*",
            false,
        );
        let win_text = r"file:C:\corp\secret.txt ok";
        let win_spans = find_pattern_spans(win_text, &win_pat);
        assert_eq!(
            win_spans
                .iter()
                .map(|s| &win_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec![r"C:\corp\secret.txt"]
        );

        let arn_pat = pattern(
            "aws-role",
            ProjectRedactionPatternKindV1::Wildcard,
            "arn:aws:iam::*:role/*",
            true,
        );
        let arn_text = "role:arn:aws:iam::123456789012:role/deploy-bot ok";
        let arn_spans = find_pattern_spans(arn_text, &arn_pat);
        assert_eq!(
            arn_spans
                .iter()
                .map(|s| &arn_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["arn:aws:iam::123456789012:role/deploy-bot"]
        );

        // Non-ASCII case-insensitive match when UTF-8 byte lengths differ (Ⱥ = 2B, ⱥ = 3B).
        let uni_pat = pattern("uni", ProjectRedactionPatternKindV1::Literal, "ⱥⱥⱥ", false);
        let uni_text = "ȺȺȺ";
        let uni_spans = find_pattern_spans(uni_text, &uni_pat);
        assert_eq!(uni_spans.len(), 1);
        assert_eq!(&uni_text[uni_spans[0].start..uni_spans[0].end], "ȺȺȺ");
    }

    #[test]
    fn existing_redacted_markers_are_skipped_and_adversarial_slash_inputs_stay_bounded() {
        let pat = pattern(
            "acct",
            ProjectRedactionPatternKindV1::Literal,
            "acct",
            false,
        );
        let text = format!(
            "keep [redacted:acct] {} mask acct-99 and spoof [redacted:acct-secret]",
            "가".repeat(30)
        );
        let spans = find_pattern_spans(&text, &pat);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert!(spans[0].start > text.find("mask").unwrap());
        assert!(spans[1].start > text.find("spoof").unwrap());

        // Pathological backtracking input.
        let evil_pat: Vec<char> = "*a*a*a*a*a*a*a*b".chars().collect();
        let evil_text: Vec<char> = format!("{}c", "a".repeat(200)).chars().collect();
        assert!(!glob_matches_slice(&evil_pat, &evil_text, true));

        // Adversarial many-slash inputs must finish well under a second (no O(n^2)).
        let slash_pat = pattern(
            "slash-path",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenant/*",
            true,
        );
        let many_slashes = format!("{}x", "/".repeat(50_000));
        let start = std::time::Instant::now();
        assert!(find_pattern_spans(&many_slashes, &slash_pat).is_empty());

        let repeat_pat = pattern(
            "repeat-q",
            ProjectRedactionPatternKindV1::Wildcard,
            "/a?b*zzz",
            true,
        );
        let many_repeats = "/a".repeat(25_000);
        assert!(find_pattern_spans(&many_repeats, &repeat_pat).is_empty());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "adversarial slash scan took {:?}",
            start.elapsed()
        );
    }
}
