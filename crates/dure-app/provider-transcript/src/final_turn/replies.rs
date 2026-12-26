//! Read back only as far as the completion before the oldest waiting
//! message. A message may have steered a turn that started much earlier.
use std::collections::VecDeque;

use super::{Collector, FinalTurn, ended, read_for_reply, timestamp};
use crate::{
    MAX_TRANSCRIPT_ENTRIES, MAX_TRANSCRIPT_OUTPUT_BYTES, MAX_TRANSCRIPT_SOURCE_BYTES,
    TranscriptFile, TranscriptRoots, conversation_path, provider_parsers,
};

const BLOCK: u64 = 64 * 1024;
/// Complete answers can survive a truncated read. Report the loss
/// separately so callers never discard a proven, more recent answer.
pub struct ReplyHistory {
    pub turns: Vec<FinalTurn>,
    pub limited: bool,
    /// The end that put the rest of a partial file before this search.
    pub preceding: Option<String>,
}

/// In conversation order. The caller compares provider timestamps with
/// the time the oldest outstanding input was kept. Only a provider end
/// marker, never a user record or a compaction, can end the search.
pub fn read_since(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
    initial: Option<u64>,
    earlier: impl Fn(&str) -> bool,
) -> Result<ReplyHistory, String> {
    if !matches!(provider, "claude" | "codex") {
        // Keep branch selection and provider-specific timeline semantics.
        return read_for_reply(roots, provider, conversation, initial).map(|turn| ReplyHistory {
            turns: turn.into_iter().collect(),
            limited: false,
            preceding: None,
        });
    }
    let path = conversation_path(roots, provider, conversation)?;
    let mut file = TranscriptFile::open(&path).map_err(|_| "reply_open")?;
    if !file.metadata().is_file() {
        return Err("reply_open".into());
    }
    let window = window(&mut file, provider, earlier)?;
    let mut history = collect(provider, initial, window.offset, &window.records)?;
    history.limited |= window.limited;
    history.preceding = window.preceding;
    Ok(history)
}

struct Window {
    offset: u64,
    records: Vec<u8>,
    limited: bool,
    preceding: Option<String>,
}

fn window(
    file: &mut TranscriptFile,
    provider: &str,
    earlier: impl Fn(&str) -> bool,
) -> Result<Window, String> {
    if file.seekable_len().is_none() {
        // Decode once, retaining only the same bounded suffix as a
        // plain transcript. A compressed prefix cannot be sought past.
        let tail = file
            .tail(None, 0, MAX_TRANSCRIPT_SOURCE_BYTES, u64::MAX)
            .map_err(|_| "reply_read")?
            .ok_or("reply_read")?;
        let (offset, records) = tail.whole_records();
        return Ok(Window {
            offset,
            records,
            limited: offset != 0,
            preceding: None,
        });
    }
    let mut newer = Vec::new();
    let mut before = file.seekable_len();
    let mut size = BLOCK;
    loop {
        let remaining = MAX_TRANSCRIPT_SOURCE_BYTES - newer.len() as u64;
        // The final block can still contain complete, newer turns.
        let tail = file
            .tail(before, 0, size.min(remaining), remaining + 1)
            .map_err(|_| "reply_read")?
            .ok_or("reply_read")?;
        if before.is_some_and(|expected| tail.end != expected) {
            return Err("reply_read".into());
        }
        let start = tail.start;
        let mut bytes = tail.bytes;
        let split = bytes.len();
        bytes.append(&mut newer);
        if start == 0 {
            return Ok(Window {
                offset: 0,
                records: bytes,
                limited: false,
                preceding: None,
            });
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
                    && let Some(time) = timestamp(&value)
                    && earlier(&time)
                {
                    boundary = Some((at, time));
                }
                at += line.len();
            }
            if let Some((at, time)) = boundary {
                // Keep the marker itself. The collector needs proof
                // that the next input begins a complete turn.
                bytes.drain(..at);
                return Ok(Window {
                    offset: start - 1 + at as u64,
                    records: bytes,
                    limited: false,
                    preceding: Some(time),
                });
            }
        }
        if bytes.len() as u64 > MAX_TRANSCRIPT_SOURCE_BYTES {
            let first = bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            bytes.drain(..first);
            return Ok(Window {
                offset: start - 1 + first as u64,
                records: bytes,
                limited: true,
                preceding: None,
            });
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
) -> Result<ReplyHistory, String> {
    let (parse, _) = provider_parsers(provider)?;
    let mut collector = Collector::new(offset == 0, initial);
    let mut turns: VecDeque<FinalTurn> = VecDeque::new();
    let mut limited = false;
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
        if turns.back().is_some_and(|last| last.key == turn.key) {
            output -= turns
                .pop_back()
                .and_then(|last| last.response)
                .map_or(0, |text| text.len());
        }
        output += turn.response.as_ref().map_or(0, String::len);
        turns.push_back(turn);
        while output > MAX_TRANSCRIPT_OUTPUT_BYTES || turns.len() > MAX_TRANSCRIPT_ENTRIES {
            limited = true;
            output -= turns
                .pop_front()
                .and_then(|old| old.response)
                .map_or(0, |text| text.len());
        }
    }
    Ok(ReplyHistory {
        turns: turns.into(),
        limited,
        preceding: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn a_compressed_archive_over_the_limit_keeps_the_newest_turn() {
        use ruzstd::encoding::{CompressionLevel, compress_to_vec};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("turns.jsonl.zst");
        let mut file = std::fs::File::create(&path).unwrap();
        let block = compress_to_vec(&vec![b' '; 1024 * 1024][..], CompressionLevel::Fastest);
        for _ in 0..=MAX_TRANSCRIPT_SOURCE_BYTES / (1024 * 1024) {
            file.write_all(&block).unwrap();
        }
        let tail = br#"
{"type":"event_msg","payload":{"type":"task_started","turn_id":"fresh"},"timestamp":"01"}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Answer"},"timestamp":"02"}
"#;
        file.write_all(&compress_to_vec(&tail[..], CompressionLevel::Fastest))
            .unwrap();
        let mut file = TranscriptFile::open(&path).unwrap();
        let Window {
            offset: start,
            records,
            limited,
            ..
        } = window(&mut file, "codex", |_| false).unwrap();
        assert!(limited);
        let turns = collect("codex", None, start, &records).unwrap().turns;
        assert_eq!(turns.last().unwrap().response.as_deref(), Some("Answer"));
    }

    #[test]
    fn a_plain_history_over_the_limit_keeps_the_newest_complete_turn() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("long.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_TRANSCRIPT_SOURCE_BYTES + 1).unwrap();
        std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0)).unwrap();
        file.write_all(
            br#"
{"type":"assistant","message":{"stop_reason":"end_turn","content":"Old"},"timestamp":"01"}
{"type":"user","uuid":"fresh","timestamp":"02","message":{"content":"Question"}}
{"type":"assistant","message":{"stop_reason":"end_turn","content":"Answer"},"timestamp":"03"}
"#,
        )
        .unwrap();
        let mut file = TranscriptFile::open(&path).unwrap();
        let Window {
            offset: start,
            records,
            limited,
            ..
        } = window(&mut file, "claude", |_| false).unwrap();
        assert!(limited);
        let turns = collect("claude", None, start, &records).unwrap().turns;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].response.as_deref(), Some("Answer"));
    }

    #[test]
    fn a_response_budget_overflow_keeps_the_newest_complete_turn() {
        let mut records = Vec::new();
        for (id, text) in [
            ("one", "x".repeat(MAX_TRANSCRIPT_OUTPUT_BYTES)),
            ("two", "Answer".to_owned()),
        ] {
            writeln!(
                records,
                "{}",
                json!({"type":"user","uuid":id,"timestamp":"02","message":{"content":"Question"}})
            )
            .unwrap();
            writeln!(records, "{}", json!({"type":"assistant","timestamp":"03","message":{"content":text,"stop_reason":"end_turn"}})).unwrap();
        }
        let history = collect("claude", None, 0, &records).unwrap();
        assert!(history.limited);
        let turns = history.turns;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].response.as_deref(), Some("Answer"));
    }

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
        let Window {
            offset: start,
            records,
            limited,
            ..
        } = window(&mut file, "claude", |ts| ts < "02").unwrap();
        assert!(!limited);
        assert_eq!(start, 4 * BLOCK + 1);
        let turns = collect("claude", None, start, &records).unwrap().turns;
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
            let Window {
                offset: start,
                records: bytes,
                limited,
                ..
            } = window(&mut file, "claude", |ts| ts < "02").unwrap();
            assert!(!limited);
            assert_eq!(total - start, bytes.len() as u64);
            assert!(bytes.len() as u64 <= BLOCK);
            let turns = collect("claude", None, start, &bytes).unwrap().turns;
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
