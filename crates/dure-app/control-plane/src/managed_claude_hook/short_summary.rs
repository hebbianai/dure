//! Claude can reuse a prepared summary only when PreCompact prints nothing.
//! Only override it after a long summary in this conversation.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, Instant},
};

use serde_json::Value;

pub(super) const INSTRUCTION: &str =
    include_str!("../../../resources/claude-compact-instruction.txt");
const PART: usize = 1024 * 1024;
const MAX_SUMMARY_LINE_BYTES: usize = 8 * 1024 * 1024;

/// A stalled filesystem must not hold up Claude. Only the caller can write.
pub(super) async fn needed(event: Value) -> bool {
    let deadline =
        Instant::now() + Duration::from_millis(dure_app::CLAUDE_PRE_COMPACT_SEARCH_MS_V1);
    let scan = tokio::task::spawn_blocking(move || check(&event, deadline));
    matches!(
        tokio::time::timeout_at(deadline.into(), scan).await,
        Ok(Ok(Some(true)))
    ) && Instant::now() < deadline
}

fn check(event: &Value, deadline: Instant) -> Option<bool> {
    if event.get("agent_id").is_some()
        || !matches!(event["trigger"].as_str(), Some("manual" | "auto"))
        || !matches!(event.get("custom_instructions")?, Value::Null)
            && event["custom_instructions"].as_str() != Some("")
    {
        return None;
    }
    let session = event["session_id"].as_str().filter(|s| !s.is_empty())?;
    let path = Path::new(event["transcript_path"].as_str()?);
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    last_summary_is_long(&mut File::open(path).ok()?, session, || {
        Instant::now() >= deadline
    })
}

// Search for the raw key before decoding any record. A quoted example has
// escaped quotes. Overlap consecutive parts just enough to catch a split key.
fn find_before(
    file: &mut (impl Read + Seek),
    mut end: u64,
    needle: &str,
    part: &mut [u8],
    expired: &impl Fn() -> bool,
) -> io::Result<Option<u64>> {
    while end > 0 {
        if expired() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let start = end.saturating_sub(part.len() as u64);
        file.seek(SeekFrom::Start(start))?;
        let bytes = &mut part[..(end - start) as usize];
        file.read_exact(bytes)?;
        // An invalid byte or a split UTF-8 character cannot be in either
        // ASCII needle. Keep the original byte offsets on both sides.
        let mut offset = start;
        let mut found = None;
        for chunk in bytes.utf8_chunks() {
            // Skip even very large tool output without a closing quote.
            let text = chunk.valid();
            let hit = if needle == "\n" {
                text.rfind('\n')
            } else {
                text.rfind('"').and_then(|last| text[..=last].rfind(needle))
            };
            if let Some(i) = hit {
                found = Some(offset + i as u64);
            }
            offset += (chunk.valid().len() + chunk.invalid().len()) as u64;
        }
        if found.is_some() || start == 0 {
            return Ok(found);
        }
        end = start + needle.len() as u64 - 1;
    }
    Ok(None)
}

// Reading just the flags skips a half-written object (invalid JSON). Once
// a complete main summary is identified, unreadable text such as a lone
// surrogate must stop the search rather than expose an older summary.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryFlags {
    is_compact_summary: bool,
    #[serde(default)]
    is_sidechain: bool,
}

fn last_summary_is_long(
    file: &mut (impl Read + Seek),
    session: &str,
    expired: impl Fn() -> bool,
) -> Option<bool> {
    let mut end = file.seek(SeekFrom::End(0)).ok()?;
    let mut part = vec![0; PART];
    loop {
        let key = find_before(file, end, r#""isCompactSummary""#, &mut part, &expired).ok()??;
        end = find_before(file, key, "\n", &mut part, &expired)
            .ok()?
            .map_or(0, |n| n + 1);
        if expired() {
            return None;
        }
        // Reuse the search buffer for just the candidate, even across parts.
        file.seek(SeekFrom::Start(end)).ok()?;
        part.clear();
        BufReader::new(&mut *file)
            .take((MAX_SUMMARY_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut part)
            .ok()?;
        let line = part.strip_suffix(b"\n").unwrap_or(&part);
        if line.len() > MAX_SUMMARY_LINE_BYTES {
            return None;
        }
        if serde_json::from_slice::<SummaryFlags>(line)
            .is_ok_and(|flags| flags.is_compact_summary && !flags.is_sidechain)
        {
            return summary(&serde_json::from_slice(line).ok()?, session);
        }
        // A damaged or half-written record does not hide an earlier summary.
        part.resize(PART, 0);
    }
}

fn summary(value: &Value, session: &str) -> Option<bool> {
    if value["type"] != "user" || value.get("sessionId").is_some_and(|id| id != session) {
        return None;
    }
    let length = match &value["message"]["content"] {
        Value::String(text) => text.chars().count(),
        Value::Array(blocks) => {
            let mut count = 0;
            for block in blocks {
                if block["type"] != "text" {
                    return None;
                }
                count += block["text"].as_str()?.chars().count();
            }
            count
        }
        _ => return None,
    };
    Some(length > 100_000)
}

#[test]
fn a_deadline_stops_the_search_after_one_part() {
    use std::{cell::Cell, io::Cursor};
    assert_eq!(PART, 1024 * 1024);
    let mut data =
        br#"{"type":"user","isCompactSummary":true,"message":{"content":"short"}}"#.to_vec();
    data.push(b'\n');
    data.resize(3 * PART, b'x');
    let mut record = Cursor::new(data);
    let checked = Cell::new(false);
    assert_eq!(
        last_summary_is_long(&mut record, "current", || checked.replace(true)),
        None
    );
    assert_eq!(record.position(), (3 * PART) as u64);
    assert_eq!(
        last_summary_is_long(&mut record, "current", || false),
        Some(false)
    );
}

#[cfg(test)]
mod large_records {
    use super::*;
    use std::io::Cursor;

    struct Record(Cursor<Vec<u8>>);

    impl Read for Record {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(buf.len() <= PART, "read requested {} bytes", buf.len());
            self.0.read(buf)
        }
    }

    impl Seek for Record {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    fn scan(data: Vec<u8>) -> Option<bool> {
        last_summary_is_long(&mut Record(Cursor::new(data)), "current", || false)
    }

    fn summary_line(bytes: usize) -> Vec<u8> {
        let mut line = br#"{"type":"user","isCompactSummary":true,"message":{"content":""#.to_vec();
        let suffix = br#""}}"#;
        line.resize(bytes - suffix.len(), b'x');
        line.extend_from_slice(suffix);
        line
    }

    #[test]
    fn searches_past_many_records_or_one_giant_line_in_parts() {
        let mut data = summary_line(110_000);
        data.push(b'\n');
        let first = data.len();
        let row = br#"{"type":"assistant","message":{"content":"no summary here"}}
"#;
        while data.len() - first <= 30 * PART {
            data.extend_from_slice(row);
        }
        assert_eq!(scan(data), Some(true));

        let mut data = summary_line(110_000);
        data.push(b'\n');
        data.resize(data.len() + 32 * PART, b'y');
        assert_eq!(scan(data), Some(true));
    }

    #[test]
    fn only_the_candidate_line_is_limited_to_eight_mib() {
        let mut exact = summary_line(8 * PART);
        exact.push(b'\n');
        assert_eq!(scan(exact), Some(true));
        assert_eq!(scan(summary_line(8 * PART + 1)), None);
    }
}
