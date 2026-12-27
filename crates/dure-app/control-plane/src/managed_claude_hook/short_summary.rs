//! Claude can reuse a prepared summary only when PreCompact prints nothing.
//! Require a complete, unambiguous recent summary before spending that reuse.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, Instant},
};

use serde_json::Value;

pub(super) const INSTRUCTION: &str =
    include_str!("../../../resources/claude-compact-instruction.txt");
const WINDOW: usize = 4 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

pub(super) fn needed(event: &Value) -> Option<bool> {
    if event.get("agent_id").is_some()
        || !matches!(event["trigger"].as_str(), Some("manual" | "auto"))
        || !matches!(event.get("custom_instructions")?, Value::Null)
            && event["custom_instructions"].as_str() != Some("")
    {
        return None;
    }
    let session = event["session_id"].as_str().filter(|s| !s.is_empty())?;
    let path = Path::new(event["transcript_path"].as_str()?);
    let deadline = Instant::now() + Duration::from_millis(125);
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let limit = len.min(WINDOW as u64) as usize;
    let mut bytes = vec![0; limit];
    let mut cursor = limit;
    let mut end = limit;
    while cursor > 0 && Instant::now() < deadline {
        let start = cursor.saturating_sub(CHUNK);
        file.seek(SeekFrom::Start(len - (limit - start) as u64))
            .ok()?;
        file.read_exact(&mut bytes[start..cursor]).ok()?;
        for i in (start..cursor).rev() {
            if bytes[i] == b'\n' {
                if Instant::now() >= deadline {
                    return None;
                }
                if let Some(result) = summary(&bytes[i + 1..end], session)? {
                    return (Instant::now() < deadline).then_some(result);
                }
                end = i;
            }
        }
        cursor = start;
    }
    // The window may start in the middle of a record.
    if cursor != 0 || len > limit as u64 {
        return None;
    }
    let result = summary(&bytes[..end], session)??;
    (Instant::now() < deadline).then_some(result)
}

// An invalid newer record stops the search. Never fall back to an older summary.
fn summary(line: &[u8], session: &str) -> Option<Option<bool>> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Some(None);
    }
    let value: Value = serde_json::from_slice(line).ok()?;
    let row = value.as_object()?;
    match row.get("isCompactSummary") {
        None | Some(Value::Bool(false)) => return Some(None),
        Some(Value::Bool(true)) => {}
        _ => return None,
    }
    if value["type"] != "user" || row.get("sessionId").is_some_and(|id| id != session) {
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
    Some(Some(length > 100_000))
}
