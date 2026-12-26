//! Read back only as far as the completion before the oldest waiting
//! message. A message may have steered a turn that started much earlier.
use super::{Collector, FinalTurn, ended, read_for_reply, timestamp};
use crate::{
    MAX_TRANSCRIPT_ENTRIES, MAX_TRANSCRIPT_OUTPUT_BYTES, MAX_TRANSCRIPT_SOURCE_BYTES,
    TranscriptFile, TranscriptRoots, conversation_path, provider_parsers,
};

const BLOCK: u64 = 64 * 1024;
pub const REPLY_LIMIT: &str = "reply_history_limit";

/// In conversation order. The caller compares provider timestamps with
/// the time the oldest outstanding input was kept. Only a provider end
/// marker, never a user record or a compaction, can end the search.
pub fn read_since(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
    initial: Option<u64>,
    earlier: impl Fn(&str) -> bool,
) -> Result<Vec<FinalTurn>, String> {
    if !matches!(provider, "claude" | "codex") {
        // Keep branch selection and provider-specific timeline semantics.
        return read_for_reply(roots, provider, conversation, initial)
            .map(|turn| turn.into_iter().collect());
    }
    let path = conversation_path(roots, provider, conversation)?;
    let mut file = TranscriptFile::open(&path).map_err(|_| "reply_open")?;
    if !file.metadata().is_file() {
        return Err("reply_open".into());
    }
    let (offset, records) = window(&mut file, provider, earlier)?;
    collect(provider, initial, offset, &records)
}

fn window(
    file: &mut TranscriptFile,
    provider: &str,
    earlier: impl Fn(&str) -> bool,
) -> Result<(u64, Vec<u8>), String> {
    if file.seekable_len().is_none() {
        // Compressed archives have no seekable offsets. Decode once.
        let tail = file
            .tail(
                None,
                0,
                MAX_TRANSCRIPT_SOURCE_BYTES,
                MAX_TRANSCRIPT_SOURCE_BYTES,
            )
            .map_err(|_| "reply_read")?
            .ok_or(REPLY_LIMIT)?;
        return Ok((0, tail.bytes));
    }
    let mut newer = Vec::new();
    let mut before = file.seekable_len();
    let mut size = BLOCK;
    loop {
        let remaining = MAX_TRANSCRIPT_SOURCE_BYTES - newer.len() as u64;
        if remaining == 0 {
            return Err(REPLY_LIMIT.into());
        }
        let tail = file
            .tail(before, 0, size.min(remaining), remaining + 1)
            .map_err(|_| "reply_read")?
            .ok_or(REPLY_LIMIT)?;
        if before.is_some_and(|expected| tail.end != expected) {
            return Err("reply_read".into());
        }
        let start = tail.start;
        let mut bytes = tail.bytes;
        let split = bytes.len();
        bytes.append(&mut newer);
        if start == 0 {
            return Ok((0, bytes));
        }
        // The byte before start is included. Join a record spanning
        // two blocks before looking for the preceding turn boundary.
        if let Some(first) = bytes.iter().position(|b| *b == b'\n') {
            let mut at = first + 1;
            let mut boundary = None;
            for line in bytes[at..].split_inclusive(|b| *b == b'\n') {
                if at >= split {
                    break;
                }
                if let Ok(value) = serde_json::from_slice(line)
                    && ended(provider, &value)
                    && timestamp(&value).is_some_and(|time| earlier(&time))
                {
                    boundary = Some(at);
                }
                at += line.len();
            }
            if let Some(at) = boundary {
                // Keep the marker itself. The collector needs proof
                // that the next input begins a complete turn.
                bytes.drain(..at);
                return Ok((start - 1 + at as u64, bytes));
            }
        }
        bytes.remove(0);
        newer = bytes;
        before = Some(start);
        size *= 2;
    }
}

fn collect(
    provider: &str,
    initial: Option<u64>,
    mut offset: u64,
    records: &[u8],
) -> Result<Vec<FinalTurn>, String> {
    let (parse, _) = provider_parsers(provider)?;
    let mut collector = Collector::new(offset == 0, initial);
    let mut turns: Vec<FinalTurn> = Vec::new();
    let mut output = 0;
    for line in records.split_inclusive(|b| *b == b'\n') {
        let at = offset;
        offset += line.len() as u64;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(record) = serde_json::from_slice(line) else {
            collector.unread_record();
            continue;
        };
        collector.record(provider, &record, at, parse);
        if !ended(provider, &record) {
            continue;
        }
        let Some(turn) = collector.last_finished.take() else {
            continue;
        };
        // A Codex final_answer and task_complete can describe one turn.
        if turns.last().is_some_and(|last| last.key == turn.key) {
            output -= turns
                .pop()
                .and_then(|last| last.response)
                .map_or(0, |text| text.len());
        }
        output += turn.response.as_ref().map_or(0, String::len);
        if output > MAX_TRANSCRIPT_OUTPUT_BYTES || turns.len() >= MAX_TRANSCRIPT_ENTRIES {
            return Err(REPLY_LIMIT.into());
        }
        turns.push(turn);
    }
    Ok(turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn a_boundary_split_across_blocks_never_drops_the_prompt() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("turns.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        file.set_len(4 * BLOCK).unwrap();
        use std::io::Seek;
        file.seek(std::io::SeekFrom::End(0)).unwrap();
        writeln!(file).unwrap();
        for row in [
            json!({"type":"assistant","timestamp":"01","message":{
                "content":"x".repeat(BLOCK as usize),"stop_reason":"end_turn"}}),
            json!({"type":"user","uuid":"one","timestamp":"02","message":{"content":"Question"}}),
            json!({"type":"assistant","timestamp":"03","message":{"content":"Answer","stop_reason":"end_turn"}}),
        ] {
            writeln!(file, "{row}").unwrap();
        }
        let mut file = TranscriptFile::open(&path).unwrap();
        let (start, records) = window(&mut file, "claude", |ts| ts < "02").unwrap();
        assert_eq!(start, 4 * BLOCK + 1);
        let turns = collect("claude", None, start, &records).unwrap();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].inputs_complete);
        assert_eq!(turns[0].response.as_deref(), Some("Answer"));
    }

    #[test]
    fn a_long_transcript_reads_back_to_the_previous_end() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let path = project.join("long.jsonl");
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let row = json!({"type":"system", "text":"x".repeat(8192)}).to_string();
        for _ in 0..5120 {
            writeln!(file, "{row}").unwrap();
        }
        let end = |at: &str, reply: &str| {
            json!({"type":"assistant","timestamp":at,
            "message":{"content":reply, "stop_reason":"end_turn"}})
        };
        let ask = |at: &str| {
            json!({"type":"user","uuid":at, "timestamp":at,
            "message":{"role":"user","content":"Question"}})
        };
        for record in [
            end("01", "Older"),
            ask("02"),
            end("03", "First"),
            json!({"type":"system","subtype":"compact_boundary"}),
            ask("04"),
            end("05", "Second"),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
        let mut file = TranscriptFile::open(&path).unwrap();
        let total = file.metadata().len();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            let (start, bytes) = window(&mut file, "claude", |ts| ts < "02").unwrap();
            assert_eq!(total - start, bytes.len() as u64);
            assert!(bytes.len() as u64 <= BLOCK);
            let turns = collect("claude", None, start, &bytes).unwrap();
            assert_eq!(turns.len(), 2);
            assert_eq!(turns[0].response.as_deref(), Some("First"));
            assert_eq!(turns[1].response.as_deref(), Some("Second"));
            assert!(
                turns
                    .iter()
                    .all(|turn| turn.inputs_complete && turn.initial_prompt.is_none())
            );
        }
        eprintln!(
            "{total} source bytes, {} bytes read per pass, 20 passes in {:?}",
            BLOCK + 1,
            started.elapsed()
        );
    }
}
