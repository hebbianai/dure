//! Per-project redaction profiles (#5696).
//!
//! Pure domain contract, validation, and linear-time pattern/secret matching
//! for project-level redaction profiles. Secrets never appear in `Debug`
//! output or read-only summary DTOs, and wildcard matching runs in linear time
//! without a regex engine.

use std::collections::BTreeSet;
use std::fmt;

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
pub const MAX_PROJECT_REDACTION_SECRETS_V1: usize = 128;
pub const MAX_PROJECT_REDACTION_NAME_BYTES_V1: usize = 64;
pub const MAX_PROJECT_REDACTION_PATTERN_BYTES_V1: usize = 256;
pub const MAX_PROJECT_REDACTION_SECRET_BYTES_V1: usize = 4096;
pub const MIN_PROJECT_REDACTION_SECRET_BYTES_V1: usize = 4;
pub const MIN_PROJECT_REDACTION_LITERAL_BYTES_V1: usize = 3;
pub const MAX_PROJECT_REDACTION_REPLACEMENT_BYTES_V1: usize = 64;
/// Maximum raw text bytes per single `project_redaction.apply` backend request
/// (bounded within the 256 KiB backend request frame).
pub const MAX_PROJECT_REDACTION_INPUT_BYTES_V1: usize = 192 * 1024;

/// How a custom project redaction pattern matches text.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRedactionPatternKindV1 {
    /// Exact substring match (case-sensitive by default).
    Literal,
    /// Linear-time token/path glob with `*` (zero or more token chars) and `?`
    /// (one token char), case-insensitive by default.
    Wildcard,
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
        let replacement = self.effective_replacement();
        if let Some(custom) = &self.replacement {
            validate_replacement(custom)?;
        }
        // Reject a custom replacement that would re-match its own pattern, so
        // repeated redaction always converges.
        if !find_pattern_spans(&replacement, self).is_empty() {
            return Err("replacement_matches_pattern");
        }
        Ok(())
    }
}

/// One named secret stored privately in a project redaction profile.
///
/// The secret value is never shown in `Debug` output or read-only summaries.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionSecretV1 {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub updated_at_ms: i64,
}

impl fmt::Debug for ProjectRedactionSecretV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRedactionSecretV1")
            .field("name", &self.name)
            .field("value", &"[redacted]")
            .field("value_len", &self.value.len())
            .field("replacement", &self.replacement)
            .field("updated_at_ms", &self.updated_at_ms)
            .finish()
    }
}

impl ProjectRedactionSecretV1 {
    /// Effective placeholder text inserted when this secret matches.
    #[must_use]
    pub fn effective_replacement(&self) -> String {
        self.replacement
            .clone()
            .unwrap_or_else(|| default_replacement(&self.name))
    }

    /// Safe metadata view without the secret value.
    #[must_use]
    pub fn summary(&self) -> ProjectRedactionSecretSummaryV1 {
        ProjectRedactionSecretSummaryV1 {
            name: self.name.clone(),
            value_length: self.value.len(),
            replacement: self.replacement.clone(),
            updated_at_ms: self.updated_at_ms,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        validate_rule_name(&self.name)?;
        if self.value.len() < MIN_PROJECT_REDACTION_SECRET_BYTES_V1 {
            return Err("secret_too_short");
        }
        if self.value.len() > MAX_PROJECT_REDACTION_SECRET_BYTES_V1
            || self.value.trim().is_empty()
            || self.value.contains('\0')
            || contains_redacted_marker(&self.value)
        {
            return Err("invalid_secret_value");
        }
        if self.updated_at_ms < 0 {
            return Err("invalid_timestamp");
        }
        if let Some(custom) = &self.replacement {
            validate_replacement(custom)?;
        }
        let replacement = self.effective_replacement();
        if replacement.contains(&self.value) {
            return Err("replacement_contains_secret");
        }
        Ok(())
    }
}

/// Safe metadata summary for a stored named secret (never carries the value).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionSecretSummaryV1 {
    pub name: String,
    pub value_length: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub updated_at_ms: i64,
}

/// Safe read-only projection of a project's redaction profile.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRedactionProfileSummaryV1 {
    pub schema_version: u16,
    pub project_id: ProjectIdV1,
    pub patterns: Vec<ProjectRedactionPatternV1>,
    pub secrets: Vec<ProjectRedactionSecretSummaryV1>,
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
    pub secrets: Vec<ProjectRedactionSecretV1>,
    pub updated_at_ms: i64,
}

impl ProjectRedactionProfileV1 {
    #[must_use]
    pub fn empty(project_id: ProjectIdV1, now_ms: i64) -> Self {
        Self {
            schema_version: PROJECT_REDACTION_SCHEMA_VERSION_V1,
            project_id,
            patterns: Vec::new(),
            secrets: Vec::new(),
            updated_at_ms: now_ms,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.secrets.is_empty()
    }

    #[must_use]
    pub fn summary(&self) -> ProjectRedactionProfileSummaryV1 {
        ProjectRedactionProfileSummaryV1 {
            schema_version: self.schema_version,
            project_id: self.project_id.clone(),
            patterns: self.patterns.clone(),
            secrets: self
                .secrets
                .iter()
                .map(ProjectRedactionSecretV1::summary)
                .collect(),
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
        if self.secrets.len() > MAX_PROJECT_REDACTION_SECRETS_V1 {
            return Err("too_many_secrets");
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
        for secret in &self.secrets {
            secret.validate()?;
            if !names.insert(secret.name.to_ascii_lowercase()) {
                return Err("duplicate_rule_name");
            }
        }
        // Reject cross-rule replacement cycles: no rule's effective replacement
        // may match any pattern or contain any secret in the same profile.
        for replacement in self
            .patterns
            .iter()
            .map(ProjectRedactionPatternV1::effective_replacement)
            .chain(
                self.secrets
                    .iter()
                    .map(ProjectRedactionSecretV1::effective_replacement),
            )
        {
            if !find_secret_spans(&replacement, self).is_empty() {
                return Err("replacement_contains_secret");
            }
            if !find_all_pattern_spans(&replacement, self).is_empty() {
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
        self.secrets.sort_by(|left, right| {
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
        if self
            .secrets
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&pattern.name))
        {
            return Err("rule_name_used_by_secret");
        }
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

    pub fn upsert_secret(
        &mut self,
        secret: ProjectRedactionSecretV1,
        now_ms: i64,
    ) -> Result<(), &'static str> {
        secret.validate()?;
        if self
            .patterns
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&secret.name))
        {
            return Err("rule_name_used_by_pattern");
        }
        if let Some(existing) = self
            .secrets
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(&secret.name))
        {
            *existing = secret;
        } else {
            if self.secrets.len() >= MAX_PROJECT_REDACTION_SECRETS_V1 {
                return Err("too_many_secrets");
            }
            self.secrets.push(secret);
        }
        self.updated_at_ms = now_ms;
        self.normalize();
        self.validate()
    }

    pub fn remove_rule(&mut self, name: &str, now_ms: i64) -> bool {
        let before = self.patterns.len() + self.secrets.len();
        self.patterns
            .retain(|pattern| !pattern.name.eq_ignore_ascii_case(name));
        self.secrets
            .retain(|secret| !secret.name.eq_ignore_ascii_case(name));
        let removed = self.patterns.len() + self.secrets.len() < before;
        if removed {
            self.updated_at_ms = now_ms;
        }
        removed
    }
}

/// Which kind of project profile entry matched a span of text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectRedactionMatchKindV1 {
    Pattern,
    Secret,
}

/// One matched byte range in input text from a project redaction profile.
/// Carries byte offsets and rule metadata only — never the matched raw text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectRedactionSpanV1 {
    pub start: usize,
    pub end: usize,
    pub kind: ProjectRedactionMatchKindV1,
    pub rule_name: String,
    pub replacement: String,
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

/// Built-in redaction marker labels emitted by Dure's redaction engine.
pub const BUILTIN_REDACTION_LABELS_V1: &[&str] = &["home-path", "email", "login", "host"];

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

/// Whether `text` is *exactly* one known Dure redaction marker (`[redacted]`,
/// a built-in `[redacted:home-path|email|login|host]`, or `[redacted:<rule>]`
/// for a rule present in `profile`).
#[must_use]
pub fn is_exact_known_marker(text: &str, profile: Option<&ProjectRedactionProfileV1>) -> bool {
    let labels = profile.map(profile_rule_labels).unwrap_or_default();
    redacted_marker_end_for(text, 0, &labels) == Some(text.len())
}

fn is_known_marker_label(label: &str, active_labels: &[&str]) -> bool {
    BUILTIN_REDACTION_LABELS_V1
        .iter()
        .any(|known| label.eq_ignore_ascii_case(known))
        || active_labels
            .iter()
            .any(|known| label.eq_ignore_ascii_case(known))
}

/// If a known Dure redaction marker (`[redacted]`, a built-in `[redacted:<kind>]`,
/// or `[redacted:<rule>]` for one of `active_labels`) begins at byte index `at`
/// in `text`, returns its exclusive end byte index.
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
    profile
        .patterns
        .iter()
        .map(|p| p.name.as_str())
        .chain(profile.secrets.iter().map(|s| s.name.as_str()))
        .collect()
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

/// Finds all matches of `profile`'s named secrets in `text`, preferring longer
/// secret values first when secrets share a prefix.
#[must_use]
pub fn find_secret_spans(
    text: &str,
    profile: &ProjectRedactionProfileV1,
) -> Vec<ProjectRedactionSpanV1> {
    if profile.secrets.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let mut secrets: Vec<&ProjectRedactionSecretV1> = profile.secrets.iter().collect();
    secrets.sort_by(|left, right| {
        right
            .value
            .len()
            .cmp(&left.value.len())
            .then_with(|| left.name.cmp(&right.name))
    });
    let mut spans = Vec::new();
    for (seg_offset, segment) in unmasked_segments(text, Some(profile)) {
        for secret in &secrets {
            if secret.value.is_empty() {
                continue;
            }
            let replacement = secret.effective_replacement();
            let mut from = 0;
            while let Some(rel) = segment[from..].find(&secret.value) {
                let start = seg_offset + from + rel;
                let end = start + secret.value.len();
                spans.push(ProjectRedactionSpanV1 {
                    start,
                    end,
                    kind: ProjectRedactionMatchKindV1::Secret,
                    rule_name: secret.name.clone(),
                    replacement: replacement.clone(),
                });
                from += rel + secret.value.len();
            }
        }
    }
    spans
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
                            kind: ProjectRedactionMatchKindV1::Pattern,
                            rule_name: pattern.name.clone(),
                            replacement: replacement.clone(),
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
                            kind: ProjectRedactionMatchKindV1::Pattern,
                            rule_name: pattern.name.clone(),
                            replacement: replacement.clone(),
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

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn find_wildcard_in_segment(
    segment: &str,
    pattern: &str,
    case_sensitive: bool,
    mut on_match: impl FnMut(usize, usize),
) {
    let pat_chars: Vec<char> = pattern.chars().collect();
    let allow_hangul = pat_chars.iter().copied().any(is_hangul);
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
    let is_token_char = |c: char| -> bool {
        (c.is_alphanumeric() && (allow_hangul || !is_hangul(c)))
            || matches!(c, '-' | '_' | '.')
            || extra_chars.contains(&c)
    };
    let trim_leading_dot = !pattern.starts_with('.');
    let trim_trailing_dot = !pattern.ends_with('.');
    let first_pat_char = pat_chars
        .first()
        .copied()
        .filter(|c| !matches!(c, '*' | '?'));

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
        if glob_matches(&pat_chars, token, case_sensitive) {
            on_match(tok_start, tok_end);
        } else if let Some(lead_ch) = first_pat_char {
            // Handle prefixed paths/ARNs/URLs where a separator like `:` or `/`
            // is part of the pattern's extra token characters, e.g.:
            // `file:C:\corp\secret`, `role:arn:aws:iam::123:role/bot`,
            // `http://host/srv/tenant/alpha`, `file:///srv/tenant/beta`.
            let matches_lead = |c: char| {
                if case_sensitive {
                    c == lead_ch
                } else {
                    chars_eq_ignore_case(c, lead_ch)
                }
            };
            let mut prev_sep = false;
            for (rel, ch) in token.char_indices() {
                if rel > 0 && ((lead_ch == '/' && ch == '/') || (prev_sep && matches_lead(ch))) {
                    let candidate = &token[rel..];
                    if glob_matches(&pat_chars, candidate, case_sensitive) {
                        on_match(tok_start + rel, tok_end);
                        break;
                    }
                }
                prev_sep = matches!(ch, ':' | '/' | '\\');
            }
        }
    }
}

/// Linear-time two-pointer glob matching: `*` matches 0+ chars, `?` matches 1.
fn glob_matches(pattern: &[char], text: &str, case_sensitive: bool) -> bool {
    let text: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < text.len() {
        if pi < pattern.len()
            && (pattern[pi] == '?'
                || (pattern[pi] != '*'
                    && if case_sensitive {
                        pattern[pi] == text[ti]
                    } else {
                        chars_eq_ignore_case(pattern[pi], text[ti])
                    }))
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
        }
    }

    fn secret(name: &str, value: &str) -> ProjectRedactionSecretV1 {
        ProjectRedactionSecretV1 {
            name: name.into(),
            value: value.into(),
            replacement: None,
            updated_at_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn debug_and_summary_never_expose_secret_values() {
        let s = secret("webhook", "super-secret-token-9999");
        let debug = format!("{s:?}");
        assert!(!debug.contains("super-secret-token-9999"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");

        let mut profile = ProjectRedactionProfileV1::empty(project(), 100);
        profile.upsert_secret(s, 200).unwrap();
        let summary_json = serde_json::to_string(&profile.summary()).unwrap();
        assert!(
            !summary_json.contains("super-secret-token-9999"),
            "{summary_json}"
        );
        assert!(
            summary_json.contains("\"valueLength\":23"),
            "{summary_json}"
        );
    }

    #[test]
    fn validation_rejects_short_wildcards_collisions_and_self_matching_replacements() {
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
        assert_eq!(secret("tiny", "abc").validate(), Err("secret_too_short"));

        let mut bad_replacement =
            pattern("host", ProjectRedactionPatternKindV1::Literal, "acme", true);
        bad_replacement.replacement = Some("[acme-redacted]".into());
        assert_eq!(
            bad_replacement.validate(),
            Err("replacement_matches_pattern")
        );

        let mut profile = ProjectRedactionProfileV1::empty(project(), 10);
        profile
            .upsert_pattern(
                pattern(
                    "corp-host",
                    ProjectRedactionPatternKindV1::Wildcard,
                    "*.corp.internal",
                    false,
                ),
                20,
            )
            .unwrap();
        assert_eq!(
            profile.upsert_secret(secret("CORP-HOST", "secret-val-1"), 30),
            Err("rule_name_used_by_pattern")
        );
    }

    #[test]
    fn wildcard_matches_hosts_ids_paths_and_arns_without_overmatching() {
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

        let path_pat = pattern(
            "tenant-path",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenant/*",
            true,
        );
        let path_text = "DIR=/srv/tenant/alpha/data and file:///srv/tenant/beta/out.log.";
        let path_spans = find_pattern_spans(path_text, &path_pat);
        let path_matched: Vec<&str> = path_spans
            .iter()
            .map(|s| &path_text[s.start..s.end])
            .collect();
        assert_eq!(
            path_matched,
            vec!["/srv/tenant/alpha/data", "/srv/tenant/beta/out.log"]
        );

        let arn_pat = pattern(
            "aws-role",
            ProjectRedactionPatternKindV1::Wildcard,
            "arn:aws:iam::*:role/*",
            true,
        );
        let arn_text = "assumed arn:aws:iam::123456789012:role/deploy-bot ok";
        let arn_spans = find_pattern_spans(arn_text, &arn_pat);
        assert_eq!(
            arn_spans
                .iter()
                .map(|s| &arn_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["arn:aws:iam::123456789012:role/deploy-bot"]
        );
    }

    #[test]
    fn existing_redacted_markers_are_skipped_and_pathological_globs_stay_fast() {
        let pat = pattern(
            "acct",
            ProjectRedactionPatternKindV1::Literal,
            "acct",
            false,
        );
        // Include multibyte UTF-8 text crossing the 65-byte marker scan window.
        let text = format!(
            "keep [redacted:acct] {} mask acct-99 and spoof [redacted:acct-secret]",
            "가".repeat(30)
        );
        let spans = find_pattern_spans(&text, &pat);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(&text[spans[0].start..spans[0].end], "acct");
        assert!(spans[0].start > text.find("mask").unwrap());
        // Unknown marker label `[redacted:acct-secret]` is NOT skipped.
        assert!(spans[1].start > text.find("spoof").unwrap());

        // Pathological backtracking input that explodes naive recursive globs.
        let evil_pat: Vec<char> = "*a*a*a*a*a*a*a*b".chars().collect();
        let evil_text = format!("{}c", "a".repeat(200));
        assert!(!glob_matches(&evil_pat, &evil_text, true));
    }

    #[test]
    fn rejects_cross_rule_cycles_embedded_markers_and_matches_prefixed_paths_and_unicode_folds() {
        // Embedded redaction marker inside pattern/secret is rejected.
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
        assert_eq!(
            secret("emb-sec", "tok[redacted:x]val").validate(),
            Err("invalid_secret_value")
        );

        // Cross-rule replacement cycle is rejected by profile validation.
        let mut profile = ProjectRedactionProfileV1::empty(project(), 10);
        let mut s1 = secret("s1", "aaaa");
        s1.replacement = Some("bbbb".into());
        profile.upsert_secret(s1, 20).unwrap();
        let mut p1 = pattern("p1", ProjectRedactionPatternKindV1::Literal, "bbbb", true);
        p1.replacement = Some("cccc".into());
        assert_eq!(
            profile.upsert_pattern(p1, 30),
            Err("replacement_matches_pattern")
        );

        // Prefixed Windows paths, ARNs, and HTTP URL paths match cleanly.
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
            "arn",
            ProjectRedactionPatternKindV1::Wildcard,
            "arn:aws:iam::*:role/*",
            true,
        );
        let arn_text = "role:arn:aws:iam::123456789012:role/bot ok";
        let arn_spans = find_pattern_spans(arn_text, &arn_pat);
        assert_eq!(
            arn_spans
                .iter()
                .map(|s| &arn_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["arn:aws:iam::123456789012:role/bot"]
        );

        let url_pat = pattern(
            "tenant",
            ProjectRedactionPatternKindV1::Wildcard,
            "/srv/tenant/*",
            true,
        );
        let url_text = "GET http://host/srv/tenant/alpha/data ok";
        let url_spans = find_pattern_spans(url_text, &url_pat);
        assert_eq!(
            url_spans
                .iter()
                .map(|s| &url_text[s.start..s.end])
                .collect::<Vec<_>>(),
            vec!["/srv/tenant/alpha/data"]
        );

        // Non-ASCII case-insensitive match when UTF-8 byte lengths differ (Ⱥ = 2B, ⱥ = 3B).
        let uni_pat = pattern("uni", ProjectRedactionPatternKindV1::Literal, "ⱥⱥⱥ", false);
        let uni_text = "ȺȺȺ";
        let uni_spans = find_pattern_spans(uni_text, &uni_pat);
        assert_eq!(uni_spans.len(), 1);
        assert_eq!(&uni_text[uni_spans[0].start..uni_spans[0].end], "ȺȺȺ");
    }
}
