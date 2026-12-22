use serde::{Deserialize, Serialize};

use crate::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionSessionIdV1, AgentTimelineEpochV1,
    AgentTimelineItemIdV1, AgentTimelineMessageRoleV1, DomainStoreErrorV1, ProviderIdV1,
};

/// Longest retained-message search query, in UTF-8 bytes.
pub const MAX_AGENT_TIMELINE_SEARCH_QUERY_BYTES_V1: usize = 256;
/// Maximum number of conversations one search request may authorize.
pub const MAX_AGENT_TIMELINE_SEARCH_SESSIONS_V1: usize = 1_000;
/// Maximum number of matching messages one search request may return.
pub const MAX_AGENT_TIMELINE_SEARCH_LIMIT_V1: usize = 100;
/// Maximum excerpt length returned per hit, in Unicode scalar values.
pub const MAX_AGENT_TIMELINE_SEARCH_EXCERPT_CHARS_V1: usize = 320;
/// Default page limit when a caller omits `limit`.
pub const DEFAULT_AGENT_TIMELINE_SEARCH_LIMIT_V1: usize = 50;

fn default_limit() -> usize {
    DEFAULT_AGENT_TIMELINE_SEARCH_LIMIT_V1
}

/// One authorized conversation to search: both session and agent IDs must
/// match the backend's durable binding.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineSearchTargetV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub agent_id: AgentIdV1,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineSearchRequestV1 {
    pub schema_version: u16,
    pub query: String,
    pub targets: Vec<AgentTimelineSearchTargetV1>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

impl AgentTimelineSearchRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_TIMELINE_SCHEMA_VERSION_V1 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "schemaVersion",
                reason: "unsupported Agent timeline schema".into(),
            });
        }
        let trimmed = self.query.trim();
        if trimmed.is_empty()
            || self.query.len() > MAX_AGENT_TIMELINE_SEARCH_QUERY_BYTES_V1
            || self.query.contains('\0')
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "query",
                reason: "query must be non-empty, bounded, and free of NUL bytes".into(),
            });
        }
        if self.targets.len() > MAX_AGENT_TIMELINE_SEARCH_SESSIONS_V1 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "targets",
                reason: "exceeds the bounded search target limit".into(),
            });
        }
        if self.limit == 0 || self.limit > MAX_AGENT_TIMELINE_SEARCH_LIMIT_V1 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "limit",
                reason: "must be between 1 and the bounded search hit limit".into(),
            });
        }
        Ok(())
    }

    pub fn trimmed_query(&self) -> &str {
        self.query.trim()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTimelineSearchHitV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    pub timeline_epoch: AgentTimelineEpochV1,
    pub sequence: i64,
    pub item_id: AgentTimelineItemIdV1,
    pub role: AgentTimelineMessageRoleV1,
    pub excerpt: String,
    pub exact_phrase: bool,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTimelineSearchResultV1 {
    pub schema_version: u16,
    pub hits: Vec<AgentTimelineSearchHitV1>,
    pub truncated: bool,
    pub incomplete_session_ids: Vec<AgentInteractionSessionIdV1>,
    pub unsearched_session_ids: Vec<AgentInteractionSessionIdV1>,
}

/// Outcome of matching a retained message's markdown against a query.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelineMessageMatch {
    pub excerpt: String,
    pub exact_phrase: bool,
}

/// Strips internal `dure send` framing and attached-image footer lines so
/// matching and excerpts operate on the person-visible message text.
fn visible_message_text(markdown: &str) -> String {
    let without_send = if let Some(rest) = markdown.strip_prefix("[dure send ") {
        rest.find(']')
            .map(|end| rest[end + 1..].trim_start())
            .unwrap_or(markdown)
    } else {
        markdown
    };
    let mut lines = Vec::new();
    for line in without_send.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Read the attached image ") && trimmed.contains(" before starting: ")
        {
            continue;
        }
        lines.push(line);
    }
    // Collapse whitespace runs into single spaces for a clean passage view.
    lines
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Matches `markdown` against `query` case-insensitively (Unicode-aware).
/// Every whitespace-separated token in `query` must appear in the message;
/// contiguous phrase matches are flagged with `exact_phrase = true` and
/// centered in the returned excerpt.
#[must_use]
pub fn match_timeline_message(markdown: &str, query: &str) -> Option<TimelineMessageMatch> {
    let normalized_query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized_query.is_empty() {
        return None;
    }
    let visible = visible_message_text(markdown);
    if visible.is_empty() {
        return None;
    }
    let chars: Vec<char> = visible.chars().collect();
    // Map each lowercased char back to its index in `chars` so slicing never
    // splits multi-byte characters or breaks when case-folding expands length
    // (such as Turkish İ or German ß).
    let mut lowered = String::with_capacity(visible.len());
    let mut char_index_by_byte: Vec<usize> = Vec::with_capacity(visible.len());
    for (idx, ch) in chars.iter().enumerate() {
        for lc in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            let encoded = lc.encode_utf8(&mut buf);
            lowered.push_str(encoded);
            for _ in 0..encoded.len() {
                char_index_by_byte.push(idx);
            }
        }
    }

    let lowered_phrase = normalized_query.to_lowercase();
    let tokens: Vec<String> = lowered_phrase
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if tokens.is_empty() {
        return None;
    }

    let exact_pos = lowered.find(&lowered_phrase);
    let anchor_byte = if let Some(pos) = exact_pos {
        pos
    } else {
        let mut earliest: Option<usize> = None;
        for token in &tokens {
            let pos = lowered.find(token.as_str())?;
            earliest = Some(match earliest {
                Some(current) => current.min(pos),
                None => pos,
            });
        }
        earliest?
    };

    let anchor_char = char_index_by_byte.get(anchor_byte).copied().unwrap_or(0);
    let excerpt = slice_excerpt(
        &chars,
        anchor_char,
        MAX_AGENT_TIMELINE_SEARCH_EXCERPT_CHARS_V1,
    );
    Some(TimelineMessageMatch {
        excerpt,
        exact_phrase: exact_pos.is_some(),
    })
}

fn slice_excerpt(chars: &[char], anchor: usize, max_chars: usize) -> String {
    if chars.len() <= max_chars {
        return chars.iter().collect();
    }
    let lead = max_chars / 3;
    let mut start = anchor.saturating_sub(lead);
    let mut end = (start + max_chars).min(chars.len());
    if end == chars.len() {
        start = chars.len().saturating_sub(max_chars);
    }
    // Snap to nearby word boundaries when possible without losing the anchor.
    if start > 0 {
        let limit = (start + 16).min(anchor);
        if let Some(offset) = chars[start..limit].iter().position(|c| *c == ' ') {
            start += offset + 1;
        }
    }
    if end < chars.len() {
        let floor = end.saturating_sub(16).max(anchor + 1);
        if let Some(offset) = chars[floor..end].iter().rposition(|c| *c == ' ') {
            end = floor + offset;
        }
    }
    let mut out = String::with_capacity((end - start) + 6);
    if start > 0 {
        out.push('…');
    }
    for ch in &chars[start..end] {
        out.push(*ch);
    }
    if end < chars.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_phrase_and_multi_token_case_insensitively_across_unicode() {
        let hit = match_timeline_message(
            "Yesterday the worker hit ECONNREFUSED on port 5432 during migration.",
            "econnrefused on port",
        )
        .expect("phrase matches");
        assert!(hit.exact_phrase);
        assert!(hit.excerpt.contains("ECONNREFUSED on port 5432"));

        let multi = match_timeline_message(
            "Migration failed first, then the pool timed out after 30s.",
            "migration timed",
        )
        .expect("all tokens match");
        assert!(!multi.exact_phrase);

        let korean =
            match_timeline_message("어제 데이터베이스 연결 오류가 발생했습니다.", "연결 오류")
                .expect("unicode phrase matches");
        assert!(korean.exact_phrase);

        assert!(match_timeline_message("only migration here", "migration deadlock").is_none());
    }

    #[test]
    fn centers_long_passages_around_the_match_and_strips_internal_framing() {
        let prefix = "word ".repeat(80);
        let suffix = "tail ".repeat(80);
        let text = format!(
            "[dure send · from Lead] {prefix}SQLITE_BUSY lock failure {suffix}\n\nRead the attached image 1 before starting: /tmp/shot.png"
        );
        let hit = match_timeline_message(&text, "SQLITE_BUSY").expect("match");
        assert!(hit.exact_phrase);
        assert!(hit.excerpt.contains("SQLITE_BUSY lock failure"));
        assert!(!hit.excerpt.contains("[dure send"));
        assert!(!hit.excerpt.contains("Read the attached image"));
        assert!(hit.excerpt.starts_with('…'));
        assert!(hit.excerpt.ends_with('…'));
        assert!(hit.excerpt.chars().count() <= MAX_AGENT_TIMELINE_SEARCH_EXCERPT_CHARS_V1 + 2);
    }

    #[test]
    fn validates_request_bounds() {
        let session = AgentInteractionSessionIdV1::new("session-1").unwrap();
        let agent = AgentIdV1::new("agent-1").unwrap();
        let valid = AgentTimelineSearchRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            query: "timeout".into(),
            targets: vec![AgentTimelineSearchTargetV1 {
                interaction_session_id: session,
                agent_id: agent,
            }],
            limit: 20,
        };
        assert!(valid.validate().is_ok());

        let mut blank = valid.clone();
        blank.query = "   ".into();
        assert!(blank.validate().is_err());

        let mut zero_limit = valid.clone();
        zero_limit.limit = 0;
        assert!(zero_limit.validate().is_err());

        let mut huge_limit = valid;
        huge_limit.limit = MAX_AGENT_TIMELINE_SEARCH_LIMIT_V1 + 1;
        assert!(huge_limit.validate().is_err());
    }
}
